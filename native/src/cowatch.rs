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
            let text = host::notice_text(n).unwrap_or_default();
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
        let Ok(subs) = host::attach(&client) else { return false };
        self.pre = Some(Pre { client, subs, me });
        self.has_src = false;
        self.report = None;
        true
    }

    /// Retract our capability record and drop the connection.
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
        put(&mut d, "is_authority", v.is_authority);
        put(&mut d, "has_authority", v.authority.is_some());
        put(&mut d, "clock_ready", v.clock_ready);
        put(&mut d, "loaded", v.loaded);
        put(&mut d, "finished", v.finished);
        put(&mut d, "failed", v.failed);
        put(&mut d, "reload_attempts", v.reload_attempts as i64);
        put(&mut d, "request_pending", v.request_pending);
        put(&mut d, "drift_s", v.drift_s.unwrap_or(f64::NAN));
        put(&mut d, "rtt_ms", v.rtt_ms.unwrap_or(f64::NAN));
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
