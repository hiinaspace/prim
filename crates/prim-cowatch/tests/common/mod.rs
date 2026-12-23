//! Test harness: N daemons on the real `room_core::sim::Sim` (real signed state, real
//! coordinator selection, real message acks). Each daemon hosts an [`Arbiter`] (what `prim
//! session` runs) and, once started, a follower [`Cowatch`] with a simulated player. Both share
//! the node's skewed clock, as two processes on one host share CLOCK_MONOTONIC. Only the media
//! player and the clocks are models.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use prim_cowatch::arbiter::{datagram_channel, ArbConfig, ArbEvent, ArbFaults, Arbiter};
use prim_cowatch::wire::*;
use prim_cowatch::*;
use room_core::api::{
    CoordinatorEvent, ErrorCode, LocalCommand, LocalEvent, MemberEvent, MessageStatus, Reply, To,
    Update,
};
use room_core::frame::AckStatus;
use room_core::ids::Key as RKey;
use room_core::sim::{NetConfig, Sim};
use room_core::staterec::{Class, Lifetime, Scope};

pub const STEP_MS: u64 = 50;

// --------------------------------------------------------------------------------
// Simulated player (the model: position is truth, reports are what mpv would say)
// --------------------------------------------------------------------------------

pub struct Player {
    pub token: u32,
    pub state: PlayerState,
    pub pos: f64,
    pub paused: bool,
    pub speed: f64,
    pub duration: f64,
    pub media_ppm: f64,
    pub load_ms: u64,
    pub seek_ms: u64,
    load_done: Option<u64>,
    seek_done: Option<(u64, f64)>,
    last_us: u64,
    pub has_src: bool,
    /// What the last `Load` asked for.
    pub src: Vec<u8>,
    /// Drop the stream (early end of file) when the position first reaches this.
    pub drop_at: Option<f64>,
    /// Fail the next N loads immediately (server refusing).
    pub fail_loads: u32,
    pub loads: u32,
    pub seeks: u32,
    pub swallow_seeks: bool,
    /// Every source this player was told to load, in order.
    pub load_log: Vec<Vec<u8>>,
    /// Every seek it was given: (source at the time, target).
    pub seek_log: Vec<(Vec<u8>, f64)>,
    /// After a load finishes, report `Ended` at the previous film's end for this long before the
    /// real state (what mpv's observed properties can still say for a moment).
    pub stale_end_ms: u64,
    stale_until: Option<u64>,
}

impl Player {
    pub fn new(duration: f64, media_ppm: f64) -> Self {
        Self {
            token: 0,
            state: PlayerState::Loading,
            pos: 0.0,
            paused: true,
            speed: 1.0,
            duration,
            media_ppm,
            load_ms: 400,
            seek_ms: 150,
            load_done: None,
            seek_done: None,
            last_us: 0,
            has_src: false,
            src: Vec::new(),
            drop_at: None,
            fail_loads: 0,
            loads: 0,
            seeks: 0,
            swallow_seeks: false,
            load_log: Vec::new(),
            seek_log: Vec::new(),
            stale_end_ms: 0,
            stale_until: None,
        }
    }

    pub fn advance(&mut self, now_us: u64) {
        let dt = now_us.saturating_sub(self.last_us) as f64 / 1e6;
        self.last_us = now_us;
        if let Some(t) = self.load_done {
            if now_us >= t {
                self.load_done = None;
                self.pos = 0.0;
                self.paused = true;
                if self.stale_end_ms > 0 {
                    self.state = PlayerState::Ended;
                    self.pos = self.duration;
                    self.stale_until = Some(now_us + self.stale_end_ms * 1000);
                } else {
                    self.state = PlayerState::Ready;
                }
            }
        }
        if let Some(t) = self.stale_until {
            if now_us >= t {
                self.stale_until = None;
                self.state = PlayerState::Ready;
                self.pos = 0.0;
            }
        }
        if let Some((t, to)) = self.seek_done {
            if now_us >= t {
                self.seek_done = None;
                self.pos = to;
                self.state = PlayerState::Ready;
            }
        }
        if self.state == PlayerState::Ready && !self.paused {
            self.pos += dt * self.speed * (1.0 + self.media_ppm * 1e-6);
            if let Some(d) = self.drop_at {
                if self.pos >= d {
                    self.pos = d;
                    self.drop_at = None;
                    self.state = PlayerState::Ended;
                }
            }
            if self.pos >= self.duration {
                self.pos = self.duration;
                self.state = PlayerState::Ended;
            }
        }
    }

    pub fn apply(&mut self, now_us: u64, c: &PlayerCmd) {
        match c {
            PlayerCmd::Load { token, source, .. } => {
                self.token = *token;
                self.src = source.clone();
                self.loads += 1;
                self.load_log.push(source.clone());
                self.stale_until = None;
                self.has_src = true;
                self.seek_done = None;
                self.speed = 1.0;
                if self.fail_loads > 0 {
                    self.fail_loads -= 1;
                    self.state = PlayerState::Error;
                    self.load_done = None;
                } else {
                    self.state = PlayerState::Loading;
                    self.load_done = Some(now_us + self.load_ms * 1000);
                }
            }
            PlayerCmd::Seek(to) => {
                self.seeks += 1;
                self.seek_log.push((self.src.clone(), *to));
                if self.swallow_seeks || self.state == PlayerState::Loading {
                    return;
                }
                let to = to.clamp(0.0, self.duration);
                self.state = PlayerState::Seeking;
                self.seek_done = Some((now_us + self.seek_ms * 1000, to));
            }
            PlayerCmd::SetPaused(p) => self.paused = *p,
            PlayerCmd::SetSpeed(s) => self.speed = *s,
            PlayerCmd::Stop => {
                self.has_src = false;
                self.state = PlayerState::Loading;
            }
        }
    }

    pub fn report(&self) -> PlayerReport {
        PlayerReport {
            token: self.token,
            state: self.state,
            position_s: self.pos,
            duration_s: if self.state == PlayerState::Loading {
                0.0
            } else {
                self.duration
            },
            paused: self.paused,
            sample_us: None,
        }
    }

    pub fn playing_ready(&self) -> bool {
        self.has_src && self.state == PlayerState::Ready
    }
}

// --------------------------------------------------------------------------------
// One participant
// --------------------------------------------------------------------------------

/// Subscription ids: the follower's and the arbiter's (each its own snapshot, as two clients).
const F_SUBS: [(u32, &str); 3] = [(1, "room/playback"), (2, "room/queue"), (3, "member/*/cowseen")];
const A_SUBS: [(u32, &str); 3] = [(11, "room/playback"), (12, "room/queue"), (13, "member/*/cowseen")];

pub struct Node {
    pub m: Cowatch,
    pub p: Player,
    pub alive: bool,
    ev_i: usize,
    msg_tokens: BTreeMap<u64, u64>,
    pub notices: Vec<(u64, Notice)>,
    pub send_log: Vec<(u64, SendOutcome)>,
    /// Sim time (µs) at which the player first reported Ready, per start.
    pub first_ready_us: Option<u64>,
    pub started_us: u64,
}

/// The arbiter `prim session` runs beside the daemon.
pub struct Arb {
    pub a: Arbiter,
    ev_i: usize,
}

pub struct World {
    /// Nodes whose arbiter's `playback` writes vanish on the way (a crash between two writes), though it is told they were taken.
    pub lose_playback: BTreeSet<usize>,
    /// Machines are started with the shared queue on (the default) or off.
    pub shared_queue: bool,
    /// What every follower and arbiter asked its host to do: `write:<scope>:<name>`, `send:<control kind>`,
    /// `awrite:<name>` and `asend:<control kind>`.
    pub action_log: Vec<String>,
    /// Nodes whose arbiter's queue writes the daemon refuses, while set.
    pub refuse_queue: BTreeSet<usize>,
    /// Nodes whose arbiter's messages (its replies) are lost on the way, while set.
    pub drop_arb_sends: BTreeSet<usize>,
    /// Nodes whose player's requests are lost on the way (reported Lost), while set.
    pub drop_sends: BTreeSet<usize>,
    pub sim: Sim,
    pub nodes: Vec<Option<Node>>,
    pub arbs: Vec<Option<Arb>>,
    /// Daemons that run no arbiter (a bare `prim room`, no session) until `start_arbiter`.
    pub no_arbiter: BTreeSet<usize>,
    /// Per-node clock: rate error (ppm) and offset. Shared by the node's arbiter and player.
    pub clocks: Vec<(f64, i64)>,
    up_i: Vec<BTreeMap<u32, usize>>,
    pub faults: Faults,
    pub arb_faults: ArbFaults,
    /// Issued by the next `start`, after the machine is up but before it has seen any
    /// subscription snapshot: a host that feeds `Load` straight after construction.
    pub early_cmd: Option<UserCommand>,
}

pub fn net(loss_pct: u64, jitter_ms: u64) -> NetConfig {
    NetConfig {
        dgram_loss_pct: loss_pct,
        jitter_ms,
        ..NetConfig::default()
    }
}

fn ver(v: room_core::staterec::Version) -> Ver {
    Ver { generation: v.generation, term: v.term, seq: v.seq }
}

/// One subscription update in the shape both machines take: (kind 0 playback / 1 queue / 2 seen).
enum Rec {
    Reset(u8),
    Value(u8, Key, Ver, Vec<u8>),
    Removed(u8, Option<Key>),
}

fn rec(kind: u8, u: Update) -> Option<Rec> {
    Some(match u {
        Update::Reset => Rec::Reset(kind),
        Update::Value { writer, value, .. } if value.is_empty() => Rec::Removed(kind, Some(writer.0)),
        Update::Value { writer, version, value, .. } => Rec::Value(kind, writer.0, ver(version), value),
        Update::Removed { path } => Rec::Removed(kind, path.split('/').nth(1).and_then(RKey::from_hex).map(|k| k.0)),
        Update::SnapshotDone => return None,
    })
}

fn f_event(r: Rec) -> Option<Event> {
    Some(match r {
        Rec::Reset(0) => Event::PlaybackReset,
        Rec::Reset(1) => Event::QueueReset,
        Rec::Reset(_) => Event::SeenReset,
        Rec::Value(0, writer, version, value) => Event::Playback { writer, version, value },
        Rec::Value(1, writer, version, value) => Event::Queue { writer, version, value },
        Rec::Value(_, writer, _, value) => Event::Seen { writer, value },
        Rec::Removed(0, _) => Event::PlaybackRemoved,
        Rec::Removed(1, _) => Event::QueueRemoved,
        Rec::Removed(_, w) => Event::SeenRemoved { writer: w? },
    })
}

fn a_event(r: Rec) -> Option<ArbEvent> {
    Some(match r {
        Rec::Reset(0) => ArbEvent::PlaybackReset,
        Rec::Reset(1) => ArbEvent::QueueReset,
        Rec::Reset(_) => ArbEvent::SeenReset,
        Rec::Value(0, writer, version, value) => ArbEvent::Playback { writer, version, value },
        Rec::Value(1, writer, version, value) => ArbEvent::Queue { writer, version, value },
        Rec::Value(_, writer, _, value) => ArbEvent::Seen { writer, value },
        Rec::Removed(0, _) => ArbEvent::PlaybackRemoved,
        Rec::Removed(1, _) => ArbEvent::QueueRemoved,
        Rec::Removed(_, w) => ArbEvent::SeenRemoved { writer: w? },
    })
}

fn coord_view(ev: &CoordinatorEvent) -> CoordView {
    let (epoch, holder, state) = match ev {
        CoordinatorEvent::Changed { epoch, holder } => (epoch, holder, CoordState::Live),
        CoordinatorEvent::Left { epoch, holder } => (epoch, holder, CoordState::Left),
        CoordinatorEvent::Unresponsive { epoch, holder } => (epoch, holder, CoordState::Unresponsive),
    };
    CoordView { generation: epoch.generation, term: epoch.term, holder: holder.0, state }
}

fn member_state(e: &MemberEvent) -> MemberState {
    match e {
        MemberEvent::Joined | MemberEvent::Online => MemberState::Online,
        MemberEvent::Offline => MemberState::Offline,
        MemberEvent::Unresponsive => MemberState::Unresponsive,
        MemberEvent::Removed => MemberState::Removed,
    }
}

impl World {
    /// `n` daemons, all joined and connected; no machines yet (arbiters start at the first step).
    pub fn new(seed: u64, n: usize, cfg: NetConfig) -> World {
        let mut sim = Sim::with_config(seed, n, cfg);
        // Node 0 founds; build the room like `Sim::bootstrap`, with the given net config.
        for i in 1..n {
            sim.join(i, 0);
            sim.run_for(2_000);
        }
        sim.run_for(15_000);
        World {
            lose_playback: Default::default(),
            shared_queue: true,
            action_log: Vec::new(),
            refuse_queue: Default::default(),
            drop_arb_sends: Default::default(),
            drop_sends: Default::default(),
            sim,
            nodes: (0..n).map(|_| None).collect(),
            arbs: (0..n).map(|_| None).collect(),
            no_arbiter: Default::default(),
            clocks: vec![(0.0, 0); n],
            up_i: vec![BTreeMap::new(); n],
            faults: Faults::default(),
            arb_faults: ArbFaults::default(),
            early_cmd: None,
        }
    }

    pub fn clock(&self, i: usize) -> u64 {
        let (ppm, off_us) = self.clocks[i];
        ((self.sim.now_us as f64 * (1.0 + ppm * 1e-6)) as i64 + off_us).max(0) as u64
    }

    fn snapshot_coord(&self, i: usize) -> Option<CoordView> {
        self.sim.status(i).coordinator.map(|(e, h)| CoordView {
            generation: e.generation,
            term: e.term,
            holder: h.0,
            state: CoordState::Live,
        })
    }

    /// Start (or restart) the arbiter on daemon `i`: a new process with a fresh view.
    pub fn start_arbiter(&mut self, i: usize) {
        self.no_arbiter.remove(&i);
        let me = self.sim.key(i).0;
        let mut cfg = ArbConfig::new(me, 1_800_000_000_000 + self.sim.now_us / 1000 + i as u64);
        cfg.shared_queue = self.shared_queue;
        cfg.faults = self.arb_faults.clone();
        let r = self.sim.request(i, |req| LocalCommand::RegisterChannel { req, channel: CH_ARBITER });
        assert_eq!(r, Reply::Ok);
        for (sub, pat) in A_SUBS {
            self.up_i[i].insert(sub, self.sim.nodes[i].updates.get(&sub).map_or(0, |v| v.len()));
            self.sim.subscribe(i, sub, pat);
        }
        self.arbs[i] = Some(Arb { a: Arbiter::new(cfg), ev_i: self.sim.nodes[i].events.len() });
        let mut q = vec![ArbEvent::Coordinator(self.snapshot_coord(i)), ArbEvent::DaemonSynced(self.sim.status(i).synced)];
        self.collect_arb(i, &mut q);
        q.push(ArbEvent::Synced);
        self.drain_arb(i, q);
    }

    /// The arbiter process on `i` goes away (its daemon stays).
    pub fn stop_arbiter(&mut self, i: usize) {
        self.no_arbiter.insert(i);
        self.arbs[i] = None;
        self.sim.command(i, LocalCommand::UnregisterChannel { channel: CH_ARBITER });
    }

    pub fn arb(&self, i: usize) -> &Arbiter {
        &self.arbs[i].as_ref().unwrap().a
    }

    fn ensure_arbiters(&mut self) {
        for i in 0..self.arbs.len() {
            if self.arbs[i].is_none() && !self.no_arbiter.contains(&i) && self.sim.nodes[i].up {
                self.start_arbiter(i);
            }
        }
    }

    /// Start a player on daemon `i`.
    pub fn start(&mut self, i: usize, duration: f64, ppm: f64, off_us: i64, media_ppm: f64) {
        // The host clock is the node's, shared with its arbiter: set it before that arbiter starts.
        // (Starting a player on a node whose arbiter already runs moves that host's clock: tests
        // that care preset `clocks`.)
        self.clocks[i] = (ppm, off_us);
        self.ensure_arbiters();
        let now = self.sim.now_us;
        let me = self.sim.key(i).0;
        let mut cfg = prim_cowatch::Config::new(me, 1_800_000_000_000 + now / 1000);
        cfg.faults = self.faults;
        cfg.shared_queue = self.shared_queue;
        let clk = self.clock(i);
        let (m, actions) = Cowatch::new(cfg, clk);
        self.nodes[i] = Some(Node {
            m,
            p: Player::new(duration, media_ppm),
            alive: true,
            ev_i: self.sim.nodes[i].events.len(),
            msg_tokens: BTreeMap::new(),
            notices: Vec::new(),
            send_log: Vec::new(),
            first_ready_us: None,
            started_us: now,
        });
        for ch in [CH_CONTROL, CH_PROBE] {
            let r = self.sim.request(i, |req| LocalCommand::RegisterChannel { req, channel: ch });
            assert_eq!(r, Reply::Ok);
        }
        for (sub, pat) in F_SUBS {
            self.up_i[i].insert(sub, self.sim.nodes[i].updates.get(&sub).map_or(0, |v| v.len()));
            self.sim.subscribe(i, sub, pat);
        }
        let mut q = Vec::new();
        if let Some(c) = self.snapshot_coord(i) {
            q.push(Event::Coordinator(Some(c)));
        }
        self.exec(i, actions, &mut q);
        self.drain(i, q);
        if let Some(c) = self.early_cmd.take() {
            self.command(i, c);
        }
        self.collect(i);
        self.drain(i, vec![Event::Synced]);
    }

    /// The player process dies (its `stop` never runs); the daemon and its arbiter stay up.
    pub fn crash_player(&mut self, i: usize) {
        for ch in [CH_CONTROL, CH_PROBE] {
            self.sim.command(i, LocalCommand::UnregisterChannel { channel: ch });
        }
        self.nodes[i].as_mut().unwrap().alive = false;
    }

    /// Daemon (with its arbiter and player) goes away. `silent`: crash without a goodbye.
    pub fn kill(&mut self, i: usize, silent: bool) {
        if !silent {
            let _ = self.sim.request(i, |req| LocalCommand::Leave { req });
            self.sim.run_for(300);
        }
        self.sim.stop(i, silent);
        if let Some(n) = self.nodes[i].as_mut() {
            n.alive = false;
        }
        self.arbs[i] = None;
    }

    /// A daemon killed silently comes back from its persisted state (member incarnation + 1),
    /// with a fresh arbiter (unless `no_arbiter`); start its player again with `start`.
    pub fn restart(&mut self, i: usize) {
        self.sim.restart(i);
        self.up_i[i].clear();
        if let Some(n) = self.nodes[i].as_mut() {
            n.alive = false;
        }
        self.arbs[i] = None;
        self.ensure_arbiters();
    }

    pub fn n(&self, i: usize) -> &Node {
        self.nodes[i].as_ref().unwrap()
    }
    pub fn nm(&mut self, i: usize) -> &mut Node {
        self.nodes[i].as_mut().unwrap()
    }

    pub fn command(&mut self, i: usize, c: UserCommand) {
        let clk = self.clock(i);
        let a = self.nm(i).m.handle(clk, Event::Command(c));
        let mut q = Vec::new();
        self.exec(i, a, &mut q);
        self.drain(i, q);
    }

    fn drain(&mut self, i: usize, mut q: Vec<Event>) {
        while !q.is_empty() {
            let evs = std::mem::take(&mut q);
            for ev in evs {
                let clk = self.clock(i);
                let a = self.nm(i).m.handle(clk, ev);
                self.exec(i, a, &mut q);
            }
        }
    }

    fn drain_arb(&mut self, i: usize, mut q: Vec<ArbEvent>) {
        while !q.is_empty() {
            let evs = std::mem::take(&mut q);
            for ev in evs {
                let clk = self.clock(i);
                let Some(arb) = self.arbs[i].as_mut() else { return };
                let a = arb.a.handle(clk, ev);
                self.exec_arb(i, a, &mut q);
            }
        }
    }

    fn write(&mut self, i: usize, scope: WriteScope, name: &str, value: Vec<u8>) -> bool {
        let scope = match scope {
            WriteScope::Room => Scope::Room,
            WriteScope::Member => Scope::Member,
        };
        let name = name.to_string();
        self.sim.request(i, |req| LocalCommand::Write {
            req,
            scope,
            name,
            class: Class::Durable,
            lifetime: Lifetime::PresenceBound,
            value,
        }) == Reply::Ok
    }

    fn exec_arb(&mut self, i: usize, actions: Vec<Action>, q: &mut Vec<ArbEvent>) {
        for a in actions {
            match a {
                Action::Write { token, scope, name, value } => {
                    self.action_log.push(format!("awrite:{name}"));
                    let ok = if name == "playback" && self.lose_playback.contains(&i) {
                        true
                    } else if name == "queue" && self.refuse_queue.contains(&i) && !value.is_empty() {
                        false
                    } else {
                        self.write(i, scope, name, value)
                    };
                    q.push(ArbEvent::WriteResult { token, ok });
                }
                Action::Send { to, payload, .. } => {
                    self.action_log.push(format!("asend:{}", payload[0] & 15));
                    if self.drop_arb_sends.contains(&i) {
                        continue;
                    }
                    let to = match to {
                        Dest::Coordinator => To::Coordinator,
                        Dest::Member(k) => To::Member(RKey(k)),
                    };
                    let channel = message_channel(&payload);
                    let _ = self.sim.request(i, |req| LocalCommand::Send { req, to, channel, reliable: true, payload });
                }
                Action::Datagram { to, payload } => {
                    let channel = datagram_channel(&payload);
                    self.sim.command(i, LocalCommand::SendDatagram { to: To::Member(RKey(to)), channel, payload, max_age_ms: 500 });
                }
                Action::Player(_) | Action::Notice(_) => {}
            }
        }
    }

    fn exec(&mut self, i: usize, actions: Vec<Action>, q: &mut Vec<Event>) {
        let sim_now = self.sim.now_us;
        for a in actions {
            match a {
                Action::Write { token, scope, name, value } => {
                    self.action_log.push(format!("write:{}:{}", if scope == WriteScope::Room { "room" } else { "member" }, name));
                    let ok = self.write(i, scope, name, value);
                    q.push(Event::WriteResult { token, ok });
                }
                Action::Send { token, to, payload } => {
                    self.action_log.push(format!("send:{}", payload[0] & 15));
                    if self.drop_sends.contains(&i) {
                        self.nm(i).send_log.push((sim_now, SendOutcome::Lost));
                        q.push(Event::SendResult { token, outcome: SendOutcome::Lost });
                        continue;
                    }
                    let to = match to {
                        Dest::Coordinator => To::Coordinator,
                        Dest::Member(k) => To::Member(RKey(k)),
                    };
                    let r = self.sim.request(i, |req| LocalCommand::Send { req, to, channel: CH_ARBITER, reliable: true, payload });
                    let outcome = match r {
                        Reply::Sending { msg_id, .. } => {
                            self.nm(i).msg_tokens.insert(msg_id, token);
                            continue;
                        }
                        Reply::Error(ErrorCode::NoCoordinator) => SendOutcome::NoCoordinator,
                        Reply::Error(ErrorCode::Offline) => SendOutcome::Offline,
                        _ => SendOutcome::Other,
                    };
                    self.nm(i).send_log.push((sim_now, outcome));
                    q.push(Event::SendResult { token, outcome });
                }
                Action::Datagram { to, payload } => {
                    self.sim.command(i, LocalCommand::SendDatagram { to: To::Member(RKey(to)), channel: CH_ARBITER, payload, max_age_ms: 500 });
                }
                Action::Player(c) => self.nm(i).p.apply(sim_now, &c),
                Action::Notice(nt) => self.nm(i).notices.push((sim_now, nt)),
            }
        }
    }

    fn take_updates(&mut self, i: usize, sub: u32) -> Vec<Update> {
        let all = self.sim.nodes[i].updates.get(&sub).cloned().unwrap_or_default();
        let from = self.up_i[i].get(&sub).copied().unwrap_or(0).min(all.len());
        self.up_i[i].insert(sub, all.len());
        all[from..].to_vec()
    }

    /// The daemon's new events and updates for node `i`'s arbiter.
    fn collect_arb(&mut self, i: usize, q: &mut Vec<ArbEvent>) {
        let Some(arb) = self.arbs[i].as_mut() else { return };
        let all = &self.sim.nodes[i].events;
        let evs = all[arb.ev_i..].to_vec();
        arb.ev_i = all.len();
        for e in evs {
            match e {
                LocalEvent::Message { from, channel, payload } if channel == CH_ARBITER => {
                    q.push(ArbEvent::Message { from: from.0, payload })
                }
                LocalEvent::Datagram { from, channel, payload, .. } if channel == CH_ARBITER => {
                    q.push(ArbEvent::Datagram { from: from.0, payload })
                }
                LocalEvent::Member { key, event } => q.push(ArbEvent::Member { key: key.0, state: member_state(&event) }),
                LocalEvent::Coordinator(ev) => q.push(ArbEvent::Coordinator(Some(coord_view(&ev)))),
                _ => {}
            }
        }
        for (k, (sub, _)) in A_SUBS.into_iter().enumerate() {
            for u in self.take_updates(i, sub) {
                if let Some(e) = rec(k as u8, u).and_then(a_event) {
                    q.push(e);
                }
            }
        }
    }

    /// Translate the daemon's new events and subscription updates for node `i`'s follower.
    fn collect(&mut self, i: usize) {
        let mut q = Vec::new();
        let sim_now = self.sim.now_us;
        let evs: Vec<LocalEvent> = {
            let n = self.nodes[i].as_mut().unwrap();
            let all = &self.sim.nodes[i].events;
            let new = all[n.ev_i..].to_vec();
            n.ev_i = all.len();
            new
        };
        for e in evs {
            match e {
                LocalEvent::Message { from, channel, payload } if channel == CH_CONTROL => {
                    q.push(Event::Message { from: from.0, payload })
                }
                LocalEvent::Datagram { from, channel, payload, .. } if channel == CH_PROBE => {
                    q.push(Event::Datagram { from: from.0, payload })
                }
                LocalEvent::MessageResult { msg_id, status, .. } => {
                    let n = self.nodes[i].as_mut().unwrap();
                    if let Some(token) = n.msg_tokens.remove(&msg_id) {
                        let outcome = match status {
                            MessageStatus::Acked(AckStatus::Delivered) => SendOutcome::Delivered,
                            MessageStatus::Acked(AckStatus::NoChannel) => SendOutcome::NoChannel,
                            MessageStatus::Acked(AckStatus::NotMember) => SendOutcome::NotMember,
                            MessageStatus::Acked(AckStatus::TooLarge) => SendOutcome::TooLarge,
                            MessageStatus::Lost => SendOutcome::Lost,
                            MessageStatus::Offline => SendOutcome::Offline,
                        };
                        n.send_log.push((sim_now, outcome));
                        q.push(Event::SendResult { token, outcome });
                    }
                }
                LocalEvent::Member { key, event } => q.push(Event::Member { key: key.0, state: member_state(&event) }),
                LocalEvent::Coordinator(ev) => q.push(Event::Coordinator(Some(coord_view(&ev)))),
                _ => {}
            }
        }
        for (k, (sub, _)) in F_SUBS.into_iter().enumerate() {
            for u in self.take_updates(i, sub) {
                if let Some(e) = rec(k as u8, u).and_then(f_event) {
                    q.push(e);
                }
            }
        }
        self.drain(i, q);
    }

    /// Advance by one step: daemon time, then each live machine (events, player report, tick).
    pub fn step(&mut self) {
        self.ensure_arbiters();
        self.sim.run_for(STEP_MS);
        let now = self.sim.now_us;
        for i in 0..self.arbs.len() {
            if self.arbs[i].is_some() {
                let mut q = Vec::new();
                q.push(ArbEvent::DaemonSynced(self.sim.status(i).synced));
                self.collect_arb(i, &mut q);
                q.push(ArbEvent::Tick);
                self.drain_arb(i, q);
            }
        }
        for i in 0..self.nodes.len() {
            if !self.nodes[i].as_ref().is_some_and(|n| n.alive) {
                continue;
            }
            self.collect(i);
            let n = self.nodes[i].as_mut().unwrap();
            n.p.advance(now);
            if n.p.playing_ready() && n.first_ready_us.is_none() {
                n.first_ready_us = Some(now);
            }
            let rep = n.p.report();
            let has_src = n.p.has_src;
            let mut q = Vec::new();
            if has_src {
                q.push(Event::Player(rep));
            }
            q.push(Event::Tick);
            self.drain(i, q);
        }
    }

    pub fn run(&mut self, ms: u64) {
        for _ in 0..ms / STEP_MS {
            self.step();
        }
    }

    /// Run until `pred` holds, at most `max_ms`; returns the sim ms it took, or None.
    pub fn run_until(&mut self, max_ms: u64, mut pred: impl FnMut(&World) -> bool) -> Option<u64> {
        let mut t = 0;
        while t <= max_ms {
            if pred(self) {
                return Some(t);
            }
            self.step();
            t += STEP_MS;
        }
        None
    }

    // ----- oracle helpers ------------------------------------------------------------

    pub fn live_players(&self) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| {
                self.nodes[i]
                    .as_ref()
                    .is_some_and(|n| n.alive && n.p.playing_ready())
            })
            .collect()
    }

    /// Largest position difference among ready players of `idxs` (seconds).
    pub fn skew(&self, idxs: &[usize]) -> f64 {
        let ps: Vec<f64> = idxs
            .iter()
            .filter(|&&i| self.n(i).p.playing_ready())
            .map(|&i| self.n(i).p.pos)
            .collect();
        if ps.len() < 2 {
            return 0.0;
        }
        ps.iter().cloned().fold(f64::MIN, f64::max) - ps.iter().cloned().fold(f64::MAX, f64::min)
    }

    pub fn all_paused(&self, idxs: &[usize]) -> bool {
        idxs.iter()
            .all(|&i| self.n(i).p.playing_ready() && self.n(i).p.paused)
    }

    pub fn all_playing(&self, idxs: &[usize]) -> bool {
        idxs.iter()
            .all(|&i| self.n(i).p.playing_ready() && !self.n(i).p.paused)
    }
}

pub fn url(s: &str) -> UserCommand {
    UserCommand::Load {
        kind: SourceKind::Url,
        source: s.as_bytes().to_vec(),
    }
}

impl World {
    /// Hand node `i`'s machine an event directly (a crafted message, say).
    pub fn inject(&mut self, i: usize, ev: Event) {
        self.drain(i, vec![ev]);
    }
}

impl World {
    /// A write straight to the daemon as member `i`, bypassing its machine (a buggy or hostile peer).
    pub fn raw_write(&mut self, i: usize, scope: WriteScope, name: &str, value: Vec<u8>) {
        assert!(self.write(i, scope, name, value), "the daemon refused the raw write");
    }

    /// A message straight from daemon `i`, bypassing its machines (a buggy or hostile peer).
    pub fn raw_send(&mut self, i: usize, to: Dest, channel: u16, payload: Vec<u8>) {
        let to = match to {
            Dest::Coordinator => To::Coordinator,
            Dest::Member(k) => To::Member(RKey(k)),
        };
        let _ = self.sim.request(i, |req| LocalCommand::Send { req, to, channel, reliable: true, payload });
    }

    /// The same, returning whether the daemon took it (a room write from a non-coordinator is refused).
    pub fn try_raw_write(&mut self, i: usize, scope: WriteScope, name: &str, value: Vec<u8>) -> bool {
        self.write(i, scope, name, value)
    }

    /// Hand node `i`'s arbiter an event directly.
    pub fn inject_arb(&mut self, i: usize, ev: ArbEvent) {
        self.drain_arb(i, vec![ev]);
    }
}
