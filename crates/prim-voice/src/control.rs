//! Runtime control of a running voice client: mic mute, deafen, and what to do when the
//! tracking lease goes away. The daemon forwards `VoiceControl`; this process is the one
//! authority for mic and deafen (docs/room/VOICE-CONTROL.md) and reports its state back
//! (`SetState` for peers, `VoiceReport` for the requester).
//!
//! Each of mic and deafen has a version, `incarnation << 31 | n`. A Mute and a Deafen always
//! apply. An Unmute / Undeafen applies only when it names the version voice holds now (the
//! one its sender last saw), and is refused otherwise, with the current state in the reply.
//! Every applied change, voice's own safety mute included, takes a new version.
//!
//! Threads never wait on each other for this: the reader hands a command to the control
//! thread, which decides it, sets the atomics, waits (bounded) until the encoder and the
//! mixer have passed a frame boundary with the new targets, then reports. A Mute is
//! reported only once the encoder is quiet (its fade tail and end marker are out); if the
//! encoder is stalled, the send path is sealed instead, so no frame follows the report.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use room_core::rt::{report_bits, RtMsg, VoiceCmd};
use room_core::voice::voice_state;

use crate::clock::mono_us;
use crate::config::{CaptureSpec, Config};
use crate::rtio::SendOutcome;
use crate::shared::Shared;

/// Longest the control thread waits for the encoder and the mixer to honour a change.
pub const APPLY_WAIT_US: u64 = 100_000;

/// How often an announce that did not go out is tried again.
pub const REANNOUNCE_US: u64 = 250_000;

/// Bits of the per-process counter in a version.
pub const VER_BITS: u32 = 31;
/// The counter's last value; once reached, nothing that needs a version applies again.
pub const VER_MAX_N: u64 = (1 << VER_BITS) - 1;

/// A version: the voice incarnation and a counter from 1. Unique across voice processes
/// (incarnations are fresh per process) and below 2^63 (it survives an i64 hop).
pub fn version(incarnation: u32, n: u64) -> u64 {
    ((incarnation as u64) << VER_BITS) | n
}

/// The decision rule, alone (the seeded many-writer test drives this type).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    incarnation: u32,
    mic_n: u64,
    deaf_n: u64,
    pub mic_live: bool,
    pub deaf: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Applied,
    /// Stale version (or the counter is spent): nothing changed.
    Refused,
}

impl Authority {
    pub fn new(incarnation: u32, mic_live: bool, deaf: bool) -> Authority {
        Authority { incarnation, mic_n: 1, deaf_n: 1, mic_live, deaf }
    }

    /// For tests: an authority whose mic counter is at `n`.
    pub fn with_mic_counter(mut self, n: u64) -> Authority {
        self.mic_n = n.clamp(1, VER_MAX_N);
        self
    }

    pub fn mic_ver(&self) -> u64 {
        version(self.incarnation, self.mic_n)
    }

    pub fn deaf_ver(&self) -> u64 {
        version(self.incarnation, self.deaf_n)
    }

    fn bump(n: &mut u64) {
        if *n < VER_MAX_N {
            *n += 1;
        }
    }

    /// Mute always applies (and takes a new version, so every Unmute made before it is
    /// stale). Unmute applies only against the current version.
    pub fn mic(&mut self, live: bool, expect: u64) -> Verdict {
        if live && (expect != self.mic_ver() || self.mic_n >= VER_MAX_N) {
            return Verdict::Refused;
        }
        self.mic_live = live;
        Authority::bump(&mut self.mic_n);
        Verdict::Applied
    }

    /// Deafen always applies; Undeafen only against the current version.
    pub fn deafen(&mut self, on: bool, expect: u64) -> Verdict {
        if !on && (expect != self.deaf_ver() || self.deaf_n >= VER_MAX_N) {
            return Verdict::Refused;
        }
        self.deaf = on;
        Authority::bump(&mut self.deaf_n);
        Verdict::Applied
    }

    /// Voice lost its link to the daemon: a Mute like any other, applied whether or not the
    /// mic was live (so every Unmute made before the loss is stale), and whatever the tray
    /// says. A voice that comes back is muted and announces it. `true` if the mic was live.
    pub fn link_lost(&mut self) -> bool {
        let was = self.mic_live;
        self.mic(false, 0);
        was
    }

    /// Voice's own safety mute (tracking lost, no tray): a Mute like any other.
    pub fn safety_mute(&mut self) -> bool {
        if self.mic_live {
            self.mic(false, 0);
            true
        } else {
            false
        }
    }
}

pub struct Control {
    /// Target: the microphone is live (not muted). Read by the encoder at frame boundaries.
    pub mic_live: AtomicBool,
    pub deaf: AtomicBool,
    /// The user's tray (the tracking process) is the mute authority: do not mute on its loss.
    pub tray_live: AtomicBool,
    pub tracking_held: AtomicBool,
    /// Bumped after every change of the targets.
    pub version: AtomicU64,
    /// The newest version the encoder / the mixer has run a pass under.
    pub enc_seen: AtomicU64,
    pub mix_seen: AtomicU64,
    /// The newest version the encoder finished a pass under with the gate closed and the
    /// talkspurt ended (nothing more will go out until the mic is live again).
    pub enc_quiet: AtomicU64,
    /// Set (under `wire`) when a Mute is reported: from then on no `VoiceOut` is sent until
    /// an Unmute is applied. Normally the encoder is already quiet; this covers a stall.
    pub sealed: AtomicBool,
    /// Held across "check `sealed`, send a frame" and across "seal, send the report", so a
    /// frame can never follow the report on the socket.
    pub wire: Mutex<()>,
    /// The decision state (only the control thread changes it).
    pub auth: Mutex<Authority>,
    /// Link-loss mutes asked for (by the reader, before it reconnects) and applied (by the
    /// control thread, after the seal).
    pub link_mutes_asked: AtomicU64,
    pub link_mutes_done: AtomicU64,
}

impl Control {
    pub fn new(cfg: &Config, incarnation: u32) -> Control {
        Control {
            mic_live: AtomicBool::new(!cfg.start_muted),
            deaf: AtomicBool::new(cfg.start_deaf),
            tray_live: AtomicBool::new(cfg.tray_live),
            tracking_held: AtomicBool::new(false),
            version: AtomicU64::new(0),
            enc_seen: AtomicU64::new(0),
            mix_seen: AtomicU64::new(0),
            enc_quiet: AtomicU64::new(0),
            sealed: AtomicBool::new(cfg.start_muted),
            wire: Mutex::new(()),
            auth: Mutex::new(Authority::new(incarnation, !cfg.start_muted, cfg.start_deaf)),
            link_mutes_asked: AtomicU64::new(0),
            link_mutes_done: AtomicU64::new(0),
        }
    }

    /// The command a lost tracking lease turns into: unless the tray is the mute authority,
    /// an open microphone with nobody watching it is muted. Evaluated when the command
    /// reaches the front of the control queue, so it sees the effect of every earlier one.
    pub fn on_tracking_lost(&self) -> Option<Cmd> {
        if !self.tray_live.load(Ordering::SeqCst) && self.auth.lock().unwrap().mic_live {
            Some(Cmd::Mic { req: 0, live: false, expect: 0 })
        } else {
            None
        }
    }

    /// `report_bits` for the current state.
    pub fn report_state(&self) -> u8 {
        let a = self.auth.lock().unwrap();
        let mut s = 0;
        if !a.mic_live {
            s |= report_bits::MUTED;
        }
        if a.deaf {
            s |= report_bits::DEAF;
        }
        if self.tray_live.load(Ordering::SeqCst) {
            s |= report_bits::TRAY_LIVE;
        }
        s
    }

    /// The `member/<id>/voice` flags peers see.
    pub fn wire_flags(&self, cfg: &Config) -> u8 {
        let a = self.auth.lock().unwrap();
        wire_flags(a.mic_live, a.deaf, !matches!(cfg.capture, CaptureSpec::None))
    }
}

pub fn wire_flags(mic_live: bool, deaf: bool, has_capture: bool) -> u8 {
    let mut f = 0;
    if !deaf {
        f |= voice_state::LISTENING;
    }
    if mic_live && has_capture {
        f |= voice_state::MIC;
    }
    f
}

/// What the control thread is asked to do. `req` is the daemon's request id (0: our own
/// decision).
#[derive(Debug, Clone, Copy)]
pub enum Cmd {
    Mic { req: u32, live: bool, expect: u64 },
    Deaf { req: u32, on: bool, expect: u64 },
    Tray { req: u32, live: bool },
    /// Re-announce the current state (after a (re)connect).
    Announce,
    /// The tracking lease went away. The control thread decides whether that mutes, in
    /// queue order (see [`Control::on_tracking_lost`]).
    TrackingLost,
    /// The daemon link went down; the reader waits for this Mute before it reconnects.
    LinkLost,
}

impl Cmd {
    pub fn from_wire(req: u32, cmd: VoiceCmd) -> Cmd {
        match cmd {
            VoiceCmd::Mic { live, expect } => Cmd::Mic { req, live, expect },
            VoiceCmd::Deaf { on, expect } => Cmd::Deaf { req, on, expect },
            VoiceCmd::TrayLive(live) => Cmd::Tray { req, live },
        }
    }
}

pub fn spawn(sh: Arc<Shared>, rx: Receiver<Cmd>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("voice-control".into())
        .spawn(move || {
            let mut pending = false;
            let mut last_try = 0u64;
            while !sh.is_shutdown() {
                let cmd = match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Cmd::TrackingLost) => match sh.ctl.on_tracking_lost() {
                        Some(c) => {
                            sh.stats.bump("tray_safety_mutes");
                            c
                        }
                        None => continue,
                    },
                    Ok(Cmd::LinkLost) => {
                        let was = sh.ctl.auth.lock().unwrap().mic_live;
                        sh.stats.bump(if was { "link_safety_mutes" } else { "link_safety_bumps" });
                        pending = !handle(&sh, Cmd::LinkLost);
                        last_try = mono_us();
                        sh.ctl.link_mutes_done.fetch_add(1, Ordering::SeqCst);
                        continue;
                    }
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => {
                        // A state change that could not be put on the wire (socket full, link
                        // down) is announced again until it goes out, so the room's flags
                        // cannot stay stale.
                        if pending && mono_us().saturating_sub(last_try) >= REANNOUNCE_US {
                            sh.stats.bump("control_reannounces");
                            pending = !report(&sh, 0, false);
                            last_try = mono_us();
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                pending = !handle(&sh, cmd);
                last_try = mono_us();
            }
        })
        .expect("spawn control")
}

/// Decide one command and report. `true` when the report went out.
fn handle(sh: &Shared, cmd: Cmd) -> bool {
    let c = &sh.ctl;
    match cmd {
        Cmd::Announce | Cmd::TrackingLost => report(sh, 0, false),
        Cmd::Tray { req, live } => {
            c.tray_live.store(live, Ordering::SeqCst);
            report(sh, req, false)
        }
        Cmd::Deaf { req, on, expect } => {
            let (verdict, before) = {
                let mut a = c.auth.lock().unwrap();
                let before = a.deaf;
                (a.deafen(on, expect), before)
            };
            if verdict == Verdict::Refused {
                sh.stats.bump("control_refused");
                return report(sh, req, true);
            }
            if before != on {
                sh.stats.bump(if on { "deafens" } else { "undeafens" });
            }
            c.deaf.store(on, Ordering::SeqCst);
            let v = c.version.fetch_add(1, Ordering::SeqCst) + 1;
            wait_until(sh, || c.mix_seen.load(Ordering::SeqCst) >= v);
            sh.stats.bump("control_applies");
            report(sh, req, false)
        }
        Cmd::Mic { .. } | Cmd::LinkLost => {
            let (req, live, expect) = match cmd {
                Cmd::Mic { req, live, expect } => (req, live, expect),
                _ => (0, false, 0),
            };
            let (verdict, before) = {
                let mut a = c.auth.lock().unwrap();
                let before = a.mic_live;
                let v = match cmd {
                    Cmd::LinkLost => {
                        a.link_lost();
                        Verdict::Applied
                    }
                    _ => a.mic(live, expect),
                };
                (v, before)
            };
            if verdict == Verdict::Refused {
                sh.stats.bump("control_refused");
                return report(sh, req, true);
            }
            if before != live {
                sh.stats.bump(if live { "mic_unmutes" } else { "mic_mutes" });
            }
            sh.stats.bump("control_applies");
            if live {
                // Report first: the daemon sees the live report before the first frame.
                let ok = report(sh, req, false);
                c.sealed.store(false, Ordering::SeqCst);
                c.mic_live.store(true, Ordering::SeqCst);
                c.version.fetch_add(1, Ordering::SeqCst);
                ok
            } else {
                c.mic_live.store(false, Ordering::SeqCst);
                let v = c.version.fetch_add(1, Ordering::SeqCst) + 1;
                // The fade tail and the end marker go out before the report.
                if !wait_until(sh, || c.enc_quiet.load(Ordering::SeqCst) >= v) {
                    sh.stats.bump("control_mute_sealed");
                }
                let _wire = c.wire.lock().unwrap();
                c.sealed.store(true, Ordering::SeqCst);
                let ok = report(sh, req, false);
                if req != 0 && std::env::var_os("PRIM_VOICE_TEST_FRAME_AFTER_MUTE_ACK").is_some() {
                    leak_one_frame(sh);
                }
                ok
            }
        }
    }
}

/// Test fault only (`PRIM_VOICE_TEST_FRAME_AFTER_MUTE_ACK`): one media frame on the wire
/// right after a Mute's report, past the seal. It exists so the end-to-end quiet check can
/// be seen to fail; nothing sets it outside `crates/prim/tests/voice_press.rs`.
fn leak_one_frame(sh: &Shared) {
    let p = voice_core::VoicePacket {
        seq: 0xfff0,
        timestamp: 0,
        flags: voice_core::PacketFlags::from_bits(0),
        payload: vec![0xf8, 0xff, 0xfe],
    };
    sh.stats.bump("test_leaked_frames");
    let _ = sh.link.send(&RtMsg::VoiceOut {
        sent_mono_us: mono_us(),
        env: crate::send::envelope(&p, sh.incarnation, u64::MAX),
    });
}

/// Wait (bounded by `APPLY_WAIT_US`) for `done`. `false` on a timeout.
fn wait_until(sh: &Shared, done: impl Fn() -> bool) -> bool {
    let deadline = mono_us() + APPLY_WAIT_US;
    while !done() && mono_us() < deadline && !sh.is_shutdown() {
        std::thread::sleep(Duration::from_millis(1));
    }
    if done() {
        true
    } else {
        sh.stats.bump("control_ack_timeouts");
        false
    }
}

/// Tell the daemon (and so peers) the state: the wire flags first, then the report that
/// answers `ack`. `true` when both messages were sent.
fn report(sh: &Shared, ack: u32, refused: bool) -> bool {
    let flags = sh.ctl.wire_flags(&sh.cfg);
    let state = sh.ctl.report_state();
    let (mic_ver, deaf_ver) = {
        let a = sh.ctl.auth.lock().unwrap();
        (a.mic_ver(), a.deaf_ver())
    };
    // A report during a reconnect is lost; the reader announces again once it is up.
    if !sh.link.is_up() {
        sh.stats.bump("control_report_no_link");
        return false;
    }
    let a = sh.link.send(&RtMsg::SetState {
        flags,
        incarnation: sh.incarnation,
    });
    let b = sh.link.send(&RtMsg::VoiceReport {
        ack,
        state,
        mic_ver,
        deaf_ver,
        refused,
    });
    sh.last_send_us.store(mono_us(), Ordering::Relaxed);
    let ok = a == SendOutcome::Sent && b == SendOutcome::Sent;
    if !ok {
        sh.stats.bump("control_report_unsent");
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_flags_follow_the_targets() {
        assert_eq!(wire_flags(true, false, true), voice_state::LISTENING | voice_state::MIC);
        assert_eq!(wire_flags(false, false, true), voice_state::LISTENING);
        assert_eq!(wire_flags(true, true, true), voice_state::MIC);
        assert_eq!(wire_flags(false, true, true), 0);
        assert_eq!(wire_flags(true, false, false), voice_state::LISTENING, "no capture: never MIC");
    }

    /// The safety mute is evaluated in queue order: an unmute queued ahead of the loss is
    /// applied first, so the loss then mutes it.
    #[test]
    fn a_queued_unmute_does_not_slip_past_the_safety_mute() {
        let c = Control::new(&Config { start_muted: true, ..Config::default() }, 5);
        assert!(c.on_tracking_lost().is_none(), "decided now: still muted, nothing to do");
        let v = c.auth.lock().unwrap().mic_ver();
        assert_eq!(c.auth.lock().unwrap().mic(true, v), Verdict::Applied);
        match c.on_tracking_lost() {
            Some(Cmd::Mic { live: false, .. }) => {}
            other => panic!("expected a mute, got {other:?}"),
        }
        c.tray_live.store(true, Ordering::SeqCst);
        assert!(c.on_tracking_lost().is_none());
    }

    #[test]
    fn start_flags_set_the_targets() {
        let cfg = Config { start_muted: true, start_deaf: true, tray_live: true, ..Config::default() };
        let c = Control::new(&cfg, 5);
        assert_eq!(c.report_state(), report_bits::MUTED | report_bits::DEAF | report_bits::TRAY_LIVE);
        assert_eq!(Control::new(&Config::default(), 5).report_state(), 0);
    }

    #[test]
    fn mute_always_applies_and_a_stale_unmute_is_refused() {
        let mut a = Authority::new(7, false, false);
        let v1 = a.mic_ver();
        assert_eq!(v1, version(7, 1));
        assert_eq!(a.mic(false, 0), Verdict::Applied, "a Mute needs no version");
        assert_eq!(a.mic(true, v1), Verdict::Refused, "the Mute made v1 stale");
        let v2 = a.mic_ver();
        assert_eq!(a.mic(true, v2), Verdict::Applied);
        assert!(a.mic_live);
        assert_eq!(a.mic(true, v2), Verdict::Refused, "a retry of an applied Unmute is refused");
        assert!(a.safety_mute());
        let v = a.mic_ver();
        assert!(!a.link_lost(), "already muted");
        assert!(a.mic_ver() > v, "a link loss takes a version even when muted");
        assert!(!a.mic_live);
        assert_eq!(a.mic(true, a.mic_ver() - 1), Verdict::Refused, "the safety mute took a version");
        // Another process never accepts this one's versions, even with the same counter.
        let b = Authority::new(8, false, false);
        assert_ne!(b.mic_ver(), version(7, 1));
    }

    #[test]
    fn undeafen_is_versioned_and_never_touches_the_mic() {
        let mut a = Authority::new(7, false, false);
        let d1 = a.deaf_ver();
        let m1 = a.mic_ver();
        assert_eq!(a.deafen(true, 0), Verdict::Applied);
        assert_eq!(a.deafen(false, d1), Verdict::Refused);
        assert_eq!(a.deafen(false, a.deaf_ver()), Verdict::Applied);
        assert_eq!((a.mic_live, a.mic_ver()), (false, m1));
    }

    #[test]
    fn a_spent_counter_refuses_every_unmute() {
        let mut a = Authority::new(u32::MAX, false, false).with_mic_counter(VER_MAX_N - 1);
        let v = a.mic_ver();
        assert!(v < 1 << 63);
        assert_eq!(a.mic(true, v), Verdict::Applied);
        assert_eq!(a.mic(false, 0), Verdict::Applied, "a Mute still applies");
        assert_eq!(a.mic(true, a.mic_ver()), Verdict::Refused);
        assert!(!a.mic_live);
    }
}
