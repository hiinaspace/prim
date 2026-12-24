//! `PrimCowatch`: shared playback for the Godot room client.
//!
//! The sans-IO machine (`prim-cowatch`) and its daemon host loop (`prim_watch::host`, shared
//! with `prim watch`) run here, on a connection of their own to room.sock. GDScript owns the
//! player (libmpv-zero): it receives `player_cmd` signals, applies them, and calls `report`
//! with what the player is doing. Person commands (`load_source`, `user_pause`, ...) go in
//! the other direction. Time is host-wide CLOCK_MONOTONIC, not engine time (PM's finding:
//! peers key their clock estimate by writer, so a restarted process must keep its timebase).

use godot::prelude::*;
use prim_client::transport::LocalTransport;
use prim_client::{Client, ClientEvent};
use prim_cowatch::queue::{QueueOp, Refusal, Repeat};
use prim_cowatch::{Config, Cowatch, Event, Notice, PlayerCmd, PlayerReport, PlayerState, UserCommand};
use prim_cowatch::wire::SourceKind;
use prim_watch::host::{self, hex_key, mono_us, now_ms, Host, Sink};
use prim_watch::player::{kind_of, normalize_source};
use std::collections::HashMap;

#[derive(Default)]
struct GodotSink {
    cmds: Vec<PlayerCmd>,
    notices: Vec<Notice>,
}

impl Sink for GodotSink {
    fn apply(&mut self, cmd: &PlayerCmd) {
        self.cmds.push(cmd.clone());
    }
    fn notice(&mut self, n: Notice) {
        self.notices.push(n);
    }
}

struct Pre {
    client: Client,
    subs: HashMap<u32, &'static str>,
    me: [u8; 32],
    shared_queue: bool,
}

#[derive(GodotClass)]
#[class(base=Node)]
pub struct PrimCowatch {
    base: Base<Node>,
    pre: Option<Pre>,
    host: Option<Host<GodotSink>>,
    has_src: bool,
    report: Option<PlayerReport>,
    /// `report` was set since it was last fed to the machine.
    report_fresh: bool,
    trace: bool,
    seek_why_seen: String,
    last_tick_us: u64,
    fault_no_correction: bool,
    fault_truncate_off: bool,
}

#[godot_api]
impl INode for PrimCowatch {
    fn init(base: Base<Node>) -> Self {
        Self { base, pre: None, host: None, has_src: false, report: None, report_fresh: false, trace: std::env::var_os("PRIM_COWATCH_TRACE").is_some(), seek_why_seen: String::new(), last_tick_us: 0, fault_no_correction: false, fault_truncate_off: false }
    }

    fn process(&mut self, _: f64) {
        self.pump();
    }
}

fn put<V: ToGodot>(d: &mut VarDictionary, k: &str, v: V) {
    d.set(&GString::from(k).to_variant(), &v.to_variant());
}

fn state_of(s: &str) -> PlayerState {
    match s {
        "loading" => PlayerState::Loading,
        "seeking" => PlayerState::Seeking,
        "buffering" => PlayerState::Buffering,
        "ended" => PlayerState::Ended,
        "error" => PlayerState::Error,
        _ => PlayerState::Ready,
    }
}

fn notice_kind(n: Notice) -> &'static str {
    match n {
        Notice::Finished => "finished",
        Notice::Reloading { .. } => "reloading",
        Notice::Failed => "failed",
        Notice::ControlUnavailable => "control_unavailable",
        Notice::NoAuthority => "no_authority",
        Notice::AuthorityFound => "authority_found",
        Notice::QueueRefused(_) => "queue_refused",
        Notice::QueueUnavailable => "queue_unavailable",
        Notice::QueueNewer => "queue_unavailable",
        Notice::Reconciled => "reconciled",
    }
}

/// What the panel says when the queue turned an edit down.
fn refusal_text(r: Refusal) -> &'static str {
    match r {
        Refusal::Full => "The queue is full (50 links).",
        Refusal::TooLarge => "The queue has no room for that link.",
        Refusal::BadLink => "That link can't be queued.",
        Refusal::NoSuchEntry => "That entry is no longer in the queue.",
        Refusal::Nothing => "",
    }
}

impl PrimCowatch {
    fn pump(&mut self) {
        if let Some(pre) = &self.pre {
            let mut up = false;
            // Stop at Connected: everything after it (the replayed state of our subscriptions)
            // belongs to the host loop below and must not be thrown away here.
            while let Some(e) = pre.client.try_recv() {
                if matches!(e, ClientEvent::Connected) {
                    up = true;
                    break;
                }
            }
            if up {
                let pre = self.pre.take().unwrap();
                let mut cfg = Config::new(pre.me, now_ms());
                cfg.shared_queue = pre.shared_queue;
                cfg.faults.no_correction = self.fault_no_correction;
                if self.fault_truncate_off {
                    cfg.early_eof_slack_s = 1e9; // every end of stream counts as a clean finish
                }
                let (cw, boot) = Cowatch::new(cfg, mono_us());
                let mut h = Host::new(pre.client, cw, pre.subs, GodotSink::default(), false);
                let mut q = vec![];
                h.exec(boot, &mut q);
                for ev in q {
                    h.feed(ev);
                }
                h.refresh_status();
                self.host = Some(h);
                self.last_tick_us = 0;
            }
        }
        let mut stopped: Option<String> = None;
        if let Some(h) = &mut self.host {
            // The frame's report goes in before the queued client events run the machine: events
            // that arrived while frames were stalled are evaluated against where the player is
            // now, and projection from an older sample is only the fallback.
            if self.report_fresh && self.has_src {
                if let Some(r) = self.report {
                    if self.trace {
                        eprintln!("cowatch-trace fresh sample={:?} pos={:.3} state={:?}", r.sample_us, r.position_s, r.state);
                    }
                    // Noted, not acted on: the room's queued events are still to come.
                    if !h.cw.note_player(mono_us(), r) {
                        h.feed(Event::Player(r));
                    }
                }
            }
            self.report_fresh = false;
            while let Some(e) = h.client.try_recv() {
                if let Err(err) = h.client_event(e) {
                    stopped = Some(err.to_string());
                    break;
                }
            }
            let now = mono_us();
            if stopped.is_none() && now.saturating_sub(self.last_tick_us) >= 100_000 {
                self.last_tick_us = now;
                if self.has_src {
                    if let Some(r) = self.report {
                        if self.trace {
                            eprintln!("cowatch-trace feed now={} sample={:?} pos={:.3} state={:?} paused={}", now, r.sample_us, r.position_s, r.state, r.paused);
                        }
                        h.feed(Event::Player(r));
                    }
                }
                h.feed(Event::Tick);
                if self.trace && h.cw.last_seek_why != self.seek_why_seen {
                    self.seek_why_seen = h.cw.last_seek_why.clone();
                    eprintln!("cowatch-trace seek {}", self.seek_why_seen);
                }
            }
        }
        self.drain();
        if let Some(reason) = stopped {
            self.host = None;
            self.base_mut().emit_signal("stopped", &[GString::from(reason.as_str()).to_variant()]);
        }
    }

    fn drain(&mut self) {
        let Some(h) = &mut self.host else { return };
        let cmds = std::mem::take(&mut h.player.cmds);
        let notices = std::mem::take(&mut h.player.notices);
        for c in cmds {
            let mut d = VarDictionary::new();
            let kind = match &c {
                PlayerCmd::Load { token, kind, source, start_s } => {
                    put(&mut d, "token", *token as i64);
                    put(&mut d, "source", GString::from(String::from_utf8_lossy(source).as_ref()));
                    put(&mut d, "is_url", *kind == SourceKind::Url);
                    put(&mut d, "start_s", *start_s);
                    self.has_src = true;
                    "load"
                }
                PlayerCmd::Seek(t) => {
                    put(&mut d, "t", *t);
                    "seek"
                }
                PlayerCmd::SetPaused(p) => {
                    put(&mut d, "paused", *p);
                    "set_paused"
                }
                PlayerCmd::SetSpeed(s) => {
                    put(&mut d, "speed", *s);
                    "set_speed"
                }
                PlayerCmd::Stop => {
                    self.has_src = false;
                    "stop"
                }
            };
            self.base_mut().emit_signal("player_cmd", &[GString::from(kind).to_variant(), d.to_variant()]);
        }
        for n in notices {
            let text = match n {
                Notice::QueueRefused(r) => refusal_text(r).to_string(),
                Notice::QueueUnavailable => "The shared queue is off here (or this room's player host does not have it): the queue stays on this computer.".to_string(),
                Notice::QueueNewer => "The room's queue was saved by a newer version of Prim; update to change it.".to_string(),
                _ => host::notice_text(n).unwrap_or_default(),
            };
            self.base_mut().emit_signal(
                "notice",
                &[GString::from(notice_kind(n)).to_variant(), GString::from(text.as_str()).to_variant()],
            );
        }
    }

    fn command(&mut self, c: UserCommand) {
        if let Some(h) = &mut self.host {
            h.feed(Event::Command(c));
        }
        self.drain();
    }
}

#[godot_api]
impl PrimCowatch {
    /// The machine asks the player to do something. `kind`: load (token, source, is_url,
    /// start_s), seek (t), set_paused (paused), set_speed (speed), stop.
    #[signal]
    fn player_cmd(kind: GString, args: VarDictionary);
    /// Something the person should hear about; `text` is empty for the quiet ones.
    #[signal]
    fn notice(kind: GString, text: GString);
    /// The daemon removed this computer from the room; the node is idle until `start` again.
    #[signal]
    fn stopped(reason: GString);

    /// Connect to the daemon at `socket` as member `me_hex`. The machine starts once the
    /// daemon answers.
    #[func]
    fn start(&mut self, socket: GString, me_hex: GString) -> bool {
        let Some(me) = hex_key(&me_hex.to_string()) else { return false };
        self.stop();
        let client = Client::start(LocalTransport::new(std::path::Path::new(&socket.to_string())));
        let shared_queue = host::shared_queue_enabled();
        let Ok(subs) = host::attach(&client, shared_queue) else { return false };
        self.pre = Some(Pre { client, subs, me, shared_queue });
        self.has_src = false;
        self.report = None;
        true
    }

    /// Say this player shows nothing any more, and drop the connection.
    #[func]
    fn stop(&mut self) {
        if let Some(mut h) = self.host.take() {
            let acts = h.cw.stop();
            let mut q = vec![];
            h.exec(acts, &mut q);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        self.pre = None;
        self.has_src = false;
    }

    #[func]
    fn is_ready(&self) -> bool {
        self.host.is_some()
    }

    /// Test hook: the correction loop off (red-before-green for the drift oracle).
    #[func]
    fn set_fault_no_correction(&mut self, on: bool) {
        self.fault_no_correction = on;
    }

    /// Test hook: early-EOF handling off (red-before-green for the early-EOF oracle).
    #[func]
    fn set_fault_truncate_off(&mut self, on: bool) {
        self.fault_truncate_off = on;
    }

    /// What the player is doing now. `state`: loading, ready, seeking, buffering, ended, error.
    #[func]
    fn report(&mut self, token: i64, state: GString, position: f64, duration: f64, paused: bool, sample_us: i64) {
        self.report = Some(PlayerReport {
            token: token as u32,
            state: state_of(&state.to_string()),
            position_s: position,
            duration_s: duration,
            paused,
            sample_us: if sample_us > 0 { Some(sample_us as u64) } else { None },
        });
        self.report_fresh = true;
    }

    #[func]
    fn load_source(&mut self, source: GString) {
        let s = source.to_string();
        let s = s.trim();
        if s.is_empty() {
            return;
        }
        let src = normalize_source(s);
        self.command(UserCommand::Load { kind: kind_of(&src), source: src.into_bytes() });
    }

    // ---- the room's shared queue (prim_cowatch::queue) -------------------------------------

    fn queue_link(&mut self, source: &GString) -> Option<(SourceKind, Vec<u8>)> {
        let s = source.to_string();
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let src = normalize_source(s);
        Some((kind_of(&src), src.into_bytes()))
    }

    /// Queue a link: at the end, or `next` (right after the playing entry); `play`: and start it now.
    #[func]
    fn queue_add(&mut self, source: GString, next: bool, play: bool) {
        if let Some((kind, source)) = self.queue_link(&source) {
            self.command(UserCommand::Queue(QueueOp::Add { kind, source, next, play }));
        }
    }

    #[func]
    fn queue_remove(&mut self, id: i64) {
        self.command(UserCommand::Queue(QueueOp::Remove { id: id as u32 }));
    }

    /// Put entry `id` right after entry `after` (0: first).
    #[func]
    fn queue_move(&mut self, id: i64, after: i64) {
        self.command(UserCommand::Queue(QueueOp::Move { id: id as u32, after: after as u32 }));
    }

    #[func]
    fn queue_clear(&mut self) {
        self.command(UserCommand::Queue(QueueOp::Clear));
    }

    #[func]
    fn queue_play_at(&mut self, id: i64) {
        self.command(UserCommand::Queue(QueueOp::PlayAt { id: id as u32 }));
    }

    #[func]
    fn queue_next(&mut self) {
        self.command(UserCommand::Queue(QueueOp::Next));
    }

    #[func]
    fn queue_previous(&mut self) {
        self.command(UserCommand::Queue(QueueOp::Previous));
    }

    /// `repeat`: 0 off, 1 all, 2 one, -1 leave; `shuffle`: 0 off, 1 on, -1 leave.
    #[func]
    fn queue_set_mode(&mut self, repeat: i64, shuffle: i64) {
        let repeat = match repeat {
            0 => Some(Repeat::Off),
            1 => Some(Repeat::All),
            2 => Some(Repeat::One),
            _ => None,
        };
        let shuffle = match shuffle {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        self.command(UserCommand::Queue(QueueOp::SetMode { repeat, shuffle }));
    }

    /// Changes whenever the record (its daemon version: every write has a new one, whoever wrote it)
    /// or the list of edits waiting for an answer does.
    #[func]
    fn queue_stamp(&self) -> i64 {
        let Some(h) = &self.host else { return 0 };
        let Some(q) = h.cw.queue_view() else { return 0 };
        let v = h.cw.queue_version().unwrap_or_default();
        let mut x: u64 = 0xcbf2_9ce4_8422_2325;
        for n in [v.generation as u64, v.term as u64, v.seq, q.pending.len() as u64 + 1] {
            x = (x ^ n).wrapping_mul(0x0100_0000_01b3);
        }
        (x >> 2) as i64 | 1
    }

    /// The queue as the room holds it: {rev, cur, repeat, shuffle, entries: [{id, url}], pending: [{kind, url|id}]}.
    /// Empty when the room has none.
    #[func]
    fn queue_view(&self) -> VarDictionary {
        let mut d = VarDictionary::new();
        let Some(h) = &self.host else { return d };
        let Some(q) = h.cw.queue_view() else { return d };
        put(&mut d, "rev", q.rev as i64);
        put(&mut d, "cur", q.cur as i64);
        put(&mut d, "repeat", q.repeat as i64);
        put(&mut d, "shuffle", q.shuffle);
        let mut entries = VarArray::new();
        for e in &q.entries {
            let mut x = VarDictionary::new();
            put(&mut x, "id", e.id as i64);
            put(&mut x, "url", GString::from(String::from_utf8_lossy(&e.source).as_ref()));
            entries.push(&x.to_variant());
        }
        put(&mut d, "entries", entries);
        let mut pend = VarArray::new();
        for op in &q.pending {
            let mut x = VarDictionary::new();
            match op {
                QueueOp::Add { source, next, .. } => {
                    put(&mut x, "kind", GString::from("add"));
                    put(&mut x, "url", GString::from(String::from_utf8_lossy(source).as_ref()));
                    put(&mut x, "next", *next);
                }
                QueueOp::Remove { id } => {
                    put(&mut x, "kind", GString::from("remove"));
                    put(&mut x, "id", *id as i64);
                }
                _ => put(&mut x, "kind", GString::from("other")),
            }
            pend.push(&x.to_variant());
        }
        put(&mut d, "pending", pend);
        d
    }

    #[func]
    fn user_play(&mut self) {
        self.command(UserCommand::Play);
    }

    #[func]
    fn user_pause(&mut self) {
        self.command(UserCommand::Pause);
    }

    #[func]
    fn user_toggle(&mut self) {
        self.command(UserCommand::Toggle);
    }

    #[func]
    fn user_seek_to(&mut self, t: f64) {
        self.command(UserCommand::SeekTo(t));
    }

    #[func]
    fn user_seek_by(&mut self, dt: f64) {
        self.command(UserCommand::SeekBy(dt));
    }

    /// Machine summary for status lines and tests: authority, drift, rtt, load/finish flags.
    #[func]
    fn view(&self) -> VarDictionary {
        let mut d = VarDictionary::new();
        let Some(h) = &self.host else { return d };
        let v = h.cw.view(mono_us());
        put(&mut d, "is_authority", h.cw.is_authority());
        put(&mut d, "has_authority", v.authority.is_some());
        put(&mut d, "clock_ready", v.clock_ready);
        put(&mut d, "loaded", v.loaded);
        put(&mut d, "finished", v.finished);
        put(&mut d, "failed", v.failed);
        put(&mut d, "reload_attempts", v.reload_attempts as i64);
        put(&mut d, "request_pending", v.request_pending);
        put(&mut d, "queue_capable", v.queue_capable);
        put(&mut d, "drift_s", v.drift_s.unwrap_or(f64::NAN));
        put(&mut d, "rtt_ms", v.rtt_ms.unwrap_or(f64::NAN));
        // Is everyone seeing the same film (docs/VIDEO_QUEUE.md, "Seeing the same film").
        put(&mut d, "sync_ok", v.sync.ok());
        put(&mut d, "sync_room", GString::from(v.sync.room));
        put(&mut d, "sync_own", GString::from(v.sync.own));
        let keys = |ks: &[[u8; 32]]| {
            let mut a = VarArray::new();
            for k in ks {
                a.push(&GString::from(k.iter().map(|b| format!("{b:02x}")).collect::<String>().as_str()).to_variant());
            }
            a
        };
        put(&mut d, "sync_different", keys(&v.sync.different));
        put(&mut d, "sync_unreachable", keys(&v.sync.unreachable));
        d
    }

    #[func]
    fn debug_state(&self) -> GString {
        match &self.host {
            Some(h) => GString::from(h.cw.debug_state().as_str()),
            None => GString::new(),
        }
    }
}
