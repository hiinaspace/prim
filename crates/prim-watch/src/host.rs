//! The cowatch host loop shared by `prim watch` (mpv over JSON IPC) and the Godot room client
//! (libmpv-zero): carries `prim-client` events into `prim_cowatch::Cowatch` and its actions
//! back out. The player is behind [`Sink`]; everything else (daemon wire, clock, notices) is
//! common. Nothing here blocks.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use data_encoding::{BASE64, HEXLOWER};
use prim_client::wire::{Event as W, ReplyJson, UpdateJson};
use prim_client::{Client, ClientEvent};
use prim_cowatch::wire::{Key, Ver, CH_ARBITER, CH_CONTROL, CH_PROBE};
use prim_cowatch::{
    Action, CoordState, CoordView, Cowatch, Dest, Event, MemberState, Notice, PlayerCmd, SendOutcome,
    WriteScope,
};

/// What the host needs from a player: commands in, and somewhere to say what happened.
pub trait Sink {
    fn apply(&mut self, cmd: &PlayerCmd);
    fn notice(&mut self, n: Notice);
}

/// A short line for the person, for the notices that deserve one.
pub fn notice_text(n: Notice) -> Option<String> {
    match n {
        Notice::Finished | Notice::NoAuthority | Notice::AuthorityFound => None,
        Notice::Reloading { attempt, of, .. } => Some(format!("Connection dropped; reloading ({attempt}/{of})")),
        Notice::Failed => Some("Could not keep the video going".to_string()),
        Notice::ControlUnavailable => Some("Nobody in the room can take control right now".to_string()),
        Notice::QueueRefused(_) | Notice::QueueUnavailable | Notice::QueueNewer => None,
        Notice::Reconciled => Some("The room reconnected: the video is what the other side chose".to_string()),
    }
}

/// Whether this client uses the room's shared queue. On by default (2026-12-23); `PRIM_SHARED_QUEUE=0` (or `false`) in
/// the environment, or the line `shared_queue = false` in `<config dir>/prim/experiments.conf`, turns it off: the panel then
/// keeps its own list and this client neither subscribes to `room/queue` nor sends queue edits. The environment wins.
pub fn shared_queue_enabled() -> bool {
    let val = |v: &str| match v.trim() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    };
    if let Some(on) = std::env::var("PRIM_SHARED_QUEUE").ok().and_then(|v| val(&v)) {
        return on;
    }
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let Some(dir) = dir else { return true };
    let Ok(text) = std::fs::read_to_string(dir.join("prim/experiments.conf")) else { return true };
    let mut on = true;
    for l in text.lines() {
        let l = l.split('#').next().unwrap_or("");
        if let Some((k, v)) = l.split_once('=') {
            if k.trim() == "shared_queue" {
                if let Some(b) = val(v) {
                    on = b;
                }
            }
        }
    }
    on
}

/// Register the cowatch channels and the follower's subscriptions on a connected client.
pub fn attach(client: &Client, shared_queue: bool) -> Result<HashMap<u32, &'static str>> {
    for ch in [CH_CONTROL, CH_PROBE] {
        client.register_channel(ch)?;
    }
    let mut subs = HashMap::new();
    let base = [("room/playback", "room"), ("member/*/cowseen", "seen")];
    let queue = [("room/queue", "qroom")];
    for (pat, kind) in base.into_iter().chain(queue.into_iter().filter(|_| shared_queue)) {
        subs.insert(client.subscribe(pat)?, kind);
    }
    Ok(subs)
}

pub fn ver(v: &prim_client::wire::VersionJson) -> Ver {
    Ver { generation: v.generation, term: v.term, seq: v.seq }
}

/// What a subscription update means to cowatch (the follower and the arbiter read the same records).
pub enum Rec {
    Value { kind: &'static str, writer: Key, version: Ver, value: Vec<u8> },
    Removed { kind: &'static str, writer: Option<Key> },
    Reset(&'static str),
    SnapshotDone(&'static str),
}

pub fn rec_of(kind: &'static str, u: UpdateJson) -> Option<Rec> {
    Some(match u {
        UpdateJson::Reset => Rec::Reset(kind),
        UpdateJson::SnapshotDone => Rec::SnapshotDone(kind),
        UpdateJson::Value { writer, version, value, .. } => {
            let writer = hex_key(&writer)?;
            let value = BASE64.decode(value.as_bytes()).ok()?;
            if value.is_empty() {
                Rec::Removed { kind, writer: Some(writer) }
            } else {
                Rec::Value { kind, writer, version: ver(&version), value }
            }
        }
        UpdateJson::Removed { path } => Rec::Removed { kind, writer: path.split('/').nth(1).and_then(hex_key) },
    })
}

pub fn hex_key(s: &str) -> Option<Key> {
    HEXLOWER.decode(s.as_bytes()).ok()?.try_into().ok()
}

fn hex(k: &Key) -> String {
    HEXLOWER.encode(k)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Copy)]
enum Pending {
    Write(u64),
    Send(u64),
    Status,
}


pub struct Host<P: Sink> {
    pub client: Client,
    pub cw: Cowatch,
    pending: HashMap<u64, Pending>,
    msg_tokens: HashMap<u64, u64>,
    subs: HashMap<u32, &'static str>,
    /// Subscriptions whose first snapshot has arrived.
    snaps: std::collections::HashSet<&'static str>,
    synced: bool,
    pub player: P,
    pub verbose: bool,
}

pub fn status_coord(status: &serde_json::Value) -> Option<CoordView> {
    let c = status.get("coordinator")?;
    Some(CoordView {
        generation: c.get("generation")?.as_u64()? as u32,
        term: c.get("term")?.as_u64()? as u32,
        holder: hex_key(c.get("holder")?.as_str()?)?,
        state: CoordState::Live,
    })
}

fn outcome(s: &str) -> SendOutcome {
    match s {
        "delivered" => SendOutcome::Delivered,
        "no_channel" => SendOutcome::NoChannel,
        "not_member" => SendOutcome::NotMember,
        "too_large" => SendOutcome::TooLarge,
        "lost" => SendOutcome::Lost,
        "offline" => SendOutcome::Offline,
        _ => SendOutcome::Other,
    }
}

pub fn mono_us() -> u64 {
    prim_sys::clock::mono_us()
}

impl<P: Sink> Host<P> {
    pub fn new(client: Client, cw: Cowatch, subs: HashMap<u32, &'static str>, player: P, verbose: bool) -> Self {
        Host {
            client,
            cw,
            pending: HashMap::new(),
            msg_tokens: HashMap::new(),
            subs,
            snaps: Default::default(),
            synced: false,
            player,
            verbose,
        }
    }

    pub fn now_us(&self) -> u64 {
        // Host-wide monotonic clock, not time since this process started: a watcher restarted
        // on the same daemon keeps the same clock identity in its peers' estimators, so its
        // timestamps must stay in the same timebase.
        mono_us()
    }

    /// Feed an event, carry out the actions, and feed what they cause, until quiet.
    pub fn feed(&mut self, ev: Event) {
        if self.verbose {
            if let Event::SendResult { token, outcome } = &ev {
                eprintln!("prim watch: t={}ms send {token} -> {outcome:?}", self.now_us() / 1000);
            }
            if let Event::Member { key, state } = &ev {
                eprintln!("prim watch: member {:02x}{:02x} {state:?}", key[0], key[1]);
            }
            if let Event::Coordinator(c) = &ev {
                eprintln!("prim watch: coordinator {c:?}");
            }
        }
        let mut q = vec![ev];
        while let Some(ev) = q.pop() {
            let acts = self.cw.handle(self.now_us(), ev);
            self.exec(acts, &mut q);
        }
    }

    pub fn exec(&mut self, acts: Vec<Action>, q: &mut Vec<Event>) {
        for a in acts {
            match a {
                Action::Write { token, scope, name, value } => {
                    let scope = match scope {
                        WriteScope::Room => "room",
                        WriteScope::Member => "member",
                    };
                    match self.client.write(scope, name, false, false, &value) {
                        Ok(req) => {
                            self.pending.insert(req, Pending::Write(token));
                        }
                        Err(_) => q.push(Event::WriteResult { token, ok: false }),
                    }
                }
                Action::Send { token, to, payload } => {
                    let to = match to {
                        Dest::Coordinator => "coordinator".to_string(),
                        Dest::Member(k) => hex(&k),
                    };
                    match self.client.send(&to, CH_ARBITER, true, &payload) {
                        Ok(req) => {
                            self.pending.insert(req, Pending::Send(token));
                        }
                        Err(_) => q.push(Event::SendResult { token, outcome: SendOutcome::Offline }),
                    }
                }
                Action::Datagram { to, payload } => {
                    let _ = self.client.send_datagram(&hex(&to), CH_ARBITER, &payload, 500);
                }
                Action::Player(c) => {
                    if self.verbose {
                        eprintln!("prim watch: player {c:?}");
                    }
                    self.player.apply(&c);
                }
                Action::Notice(n) => self.notice(n),
            }
        }
    }

    fn notice(&mut self, n: Notice) {
        eprintln!("prim watch: notice {n:?}");
        self.player.notice(n);
    }

    pub fn refresh_status(&mut self) {
        if let Ok(req) = self.client.status() {
            self.pending.insert(req, Pending::Status);
        }
    }

    pub fn client_event(&mut self, e: ClientEvent) -> Result<()> {
        match e {
            ClientEvent::Connected => self.refresh_status(),
            ClientEvent::Disconnected | ClientEvent::Unknown(_) => {}
            ClientEvent::Event(ev) => self.daemon_event(ev)?,
        }
        Ok(())
    }

    fn daemon_event(&mut self, ev: W) -> Result<()> {
        match ev {
            W::Reply { req, reply } => match (self.pending.remove(&req), reply) {
                (Some(Pending::Write(token)), r) => self.feed(Event::WriteResult { token, ok: r == ReplyJson::Ok }),
                (Some(Pending::Send(token)), ReplyJson::Sending { msg_id, targets }) => {
                    if targets.is_empty() {
                        self.feed(Event::SendResult { token, outcome: SendOutcome::NoCoordinator });
                    } else {
                        self.msg_tokens.insert(msg_id, token);
                    }
                }
                (Some(Pending::Send(token)), ReplyJson::Error { code }) => {
                    let o = match code.as_str() {
                        "no_coordinator" => SendOutcome::NoCoordinator,
                        "offline" => SendOutcome::Offline,
                        _ => SendOutcome::Other,
                    };
                    self.feed(Event::SendResult { token, outcome: o });
                }
                (Some(Pending::Send(token)), _) => self.feed(Event::SendResult { token, outcome: SendOutcome::Other }),
                (Some(Pending::Status), ReplyJson::Status { status }) => {
                    self.feed(Event::Coordinator(status_coord(&status)));
                }
                _ => {}
            },
            W::MessageResult { msg_id, status, .. } => {
                if let Some(token) = self.msg_tokens.remove(&msg_id) {
                    self.feed(Event::SendResult { token, outcome: outcome(&status) });
                }
            }
            W::Message { from, channel, payload } if channel == CH_CONTROL => {
                if let (Some(from), Ok(payload)) = (hex_key(&from), BASE64.decode(payload.as_bytes())) {
                    self.feed(Event::Message { from, payload });
                }
            }
            W::Datagram { from, channel, payload, .. } if channel == CH_PROBE => {
                if let (Some(from), Ok(payload)) = (hex_key(&from), BASE64.decode(payload.as_bytes())) {
                    self.feed(Event::Datagram { from, payload });
                }
            }
            W::Member { key, what } => {
                if let Some(key) = hex_key(&key) {
                    let state = match what.as_str() {
                        "joined" | "online" => MemberState::Online,
                        "offline" => MemberState::Offline,
                        "unresponsive" => MemberState::Unresponsive,
                        _ => MemberState::Removed,
                    };
                    self.feed(Event::Member { key, state });
                }
            }
            W::Coordinator { change, generation, term, holder } => {
                if let Some(holder) = hex_key(&holder) {
                    let state = match change.as_str() {
                        "left" => CoordState::Left,
                        "unresponsive" => CoordState::Unresponsive,
                        _ => CoordState::Live,
                    };
                    self.feed(Event::Coordinator(Some(CoordView { generation, term, holder, state })));
                }
            }
            W::Updates { sub, updates } => {
                let Some(kind) = self.subs.get(&sub).copied() else { return Ok(()) };
                for u in updates {
                    self.update(kind, u);
                }
            }
            W::Removed => bail!("this computer was removed from the room"),
            _ => {}
        }
        Ok(())
    }

    fn update(&mut self, kind: &'static str, u: UpdateJson) {
        let Some(r) = rec_of(kind, u) else { return };
        let ev = match r {
            Rec::SnapshotDone(k) => return self.snapshot_done(k),
            Rec::Reset("room") => Event::PlaybackReset,
            Rec::Reset("qroom") => Event::QueueReset,
            Rec::Reset(_) => Event::SeenReset,
            Rec::Value { kind: "room", writer, version, value } => Event::Playback { writer, version, value },
            Rec::Value { kind: "qroom", writer, version, value } => Event::Queue { writer, version, value },
            Rec::Value { writer, value, .. } => Event::Seen { writer, value },
            Rec::Removed { kind: "room", .. } => Event::PlaybackRemoved,
            Rec::Removed { kind: "qroom", .. } => Event::QueueRemoved,
            Rec::Removed { writer: Some(writer), .. } => Event::SeenRemoved { writer },
            Rec::Removed { .. } => return,
        };
        self.feed(ev);
    }

    fn snapshot_done(&mut self, kind: &'static str) {
        self.snaps.insert(kind);
        if !self.synced && self.subs.values().all(|k| self.snaps.contains(k)) {
            self.synced = true;
            self.feed(Event::Synced);
        }
    }
}
