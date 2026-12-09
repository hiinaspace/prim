//! Runtime control of a running voice client: mic mute, deafen, and what to do when the
//! tracking lease goes away. The daemon forwards `VoiceControl`; this client owns the truth
//! and reports it back (`SetState` for peers, `VoiceReport` for the requester).
//!
//! Threads never wait on each other for this: the reader hands a command to the control
//! thread, which sets the atomics, waits (bounded) until the encoder and the mixer have
//! passed a frame boundary with the new targets, then reports.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use room_core::rt::{report_bits, MicLevel, RtMsg, TestOp};
use room_core::voice::voice_state;

use crate::clock::mono_us;
use crate::config::{CaptureSpec, Config, OutputSpec};
use crate::rtio::SendOutcome;
use crate::shared::Shared;

/// Longest the control thread waits for the encoder and the mixer to honour a change.
pub const APPLY_WAIT_US: u64 = 100_000;

/// How often an announce that did not go out is tried again.
pub const REANNOUNCE_US: u64 = 250_000;

/// How long a supervised client goes on without hearing from its controller before it
/// mutes itself (the session asks every 0.5 s, so this is several missed questions).
pub const LINK_GRACE_US: u64 = 3_000_000;

/// How long a byte from the session's tray pipe counts as current. The session writes about once a
/// second, so this is several missed beats; past it the tray is not live (fail closed).
pub const TRAY_FRESH_US: u64 = 3_000_000;

/// The microphone rule, as a level: a supervised client's microphone may be live only when it is
/// wanted and a control surface exists right now, a held tracking lease or a fresh live tray
/// signal from the session. Pure, and evaluated wherever the link deadline is.
pub fn mic_allowed(mic_wanted: bool, lease_held: bool, tray_fresh: bool) -> bool {
    mic_wanted && (lease_held || tray_fresh)
}

/// How long a microphone-monitor request keeps the capture stream open while muted. The
/// meter's owner renews it about once a second; if it goes away the microphone closes by
/// itself, so a watcher that dies cannot leave a muted microphone open.
pub const MONITOR_LEASE_US: u64 = 3_000_000;

/// What one audio device stream is doing (`Control::audio_out` / `audio_in`).
pub mod dev {
    /// Not open, and not being opened (no device wanted, or not yet tried).
    pub const CLOSED: u8 = 0;
    /// Opened, no callback yet.
    pub const OPENING: u8 = 1;
    /// Open and calling back.
    pub const OPEN: u8 = 2;
    /// The device would not open.
    pub const FAILED: u8 = 3;
    /// It was open and stopped answering or went away.
    pub const LOST: u8 = 4;
}

pub struct Control {
    /// Target: the microphone is live (not muted).
    pub mic_live: AtomicBool,
    pub deaf: AtomicBool,
    /// The last byte the session's tray pipe carried said live (see [`Control::tray_fresh`]).
    pub tray_live: AtomicBool,
    /// When (`mono_us`) that byte arrived; 0: none yet.
    pub tray_rx_us: AtomicU64,
    /// Test-only (debug builds): the tray counts as live with no pipe.
    tray_forced: bool,
    pub tracking_held: AtomicBool,
    /// Bumped after every change of the targets.
    pub version: AtomicU64,
    /// The newest version the encoder / the mixer has run a pass under.
    pub enc_seen: AtomicU64,
    pub mix_seen: AtomicU64,
    /// The speakers / the microphone as `dev` states. Only the device manager writes them.
    pub audio_out: AtomicU8,
    pub audio_in: AtomicU8,
    /// The configuration opens a speaker stream / a microphone stream (the microphone one
    /// only while `mic_live`).
    out_device: bool,
    in_device: bool,
    /// When a controller (a `VoiceControl`, even a question) last arrived.
    pub last_ctl_us: AtomicU64,
    /// Until when (`mono_us`) a level meter holds the microphone open while muted; 0: none.
    pub monitor_until_us: AtomicU64,
    /// Until when (`mono_us`) the loopback test's requester is believed to be there; 0: none.
    /// A lease of its own: the meter's requesters neither renew nor end it, and it does not
    /// hold the microphone open (the recording does, only while it records).
    pub test_until_us: AtomicU64,
    supervised: bool,
}

impl Control {
    pub fn new(cfg: &Config) -> Control {
        Control {
            // A supervised client starts muted whatever else it was given: the supervisor
            // applies what the person wants once it can talk to us.
            mic_live: AtomicBool::new(!cfg.start_muted && !cfg.supervised),
            deaf: AtomicBool::new(cfg.start_deaf),
            tray_live: AtomicBool::new(false),
            tray_rx_us: AtomicU64::new(0),
            tray_forced: cfg.tray_live && cfg!(debug_assertions),
            tracking_held: AtomicBool::new(false),
            version: AtomicU64::new(0),
            enc_seen: AtomicU64::new(0),
            mix_seen: AtomicU64::new(0),
            audio_out: AtomicU8::new(dev::CLOSED),
            audio_in: AtomicU8::new(dev::CLOSED),
            out_device: matches!(cfg.output, OutputSpec::Device),
            in_device: matches!(cfg.capture, CaptureSpec::Device),
            last_ctl_us: AtomicU64::new(mono_us()),
            monitor_until_us: AtomicU64::new(0),
            test_until_us: AtomicU64::new(0),
            supervised: cfg.supervised,
        }
    }

    /// A supervised client whose controller has been silent past `LINK_GRACE_US` is muted: the
    /// deadline is checked where audio would leave (the encoder, each pass) and where a late
    /// message would renew it (the reader), so a stall (SIGSTOP, a starved host) cannot end
    /// with the process transmitting first and noticing afterwards. True when this call muted.
    pub fn enforce_deadline(&self) -> bool {
        // Both rules run every time: neither may hide behind the other's result.
        let surface = self.enforce_surface();
        let link = self.supervised
            && mono_us().saturating_sub(self.last_ctl_us.load(Ordering::SeqCst)) > LINK_GRACE_US
            && self.mic_live.swap(false, Ordering::SeqCst);
        surface || link
    }

    /// The session's tray pipe carried a byte: 1 is live, anything else is not.
    pub fn tray_byte(&self, live: bool) {
        self.tray_live.store(live, Ordering::SeqCst);
        self.tray_rx_us.store(mono_us(), Ordering::SeqCst);
    }

    /// The pipe ended or failed: the tray is not live, and nothing can make it so again.
    pub fn tray_link_lost(&self) {
        self.tray_live.store(false, Ordering::SeqCst);
    }

    /// The session says its tray (or window) is live, and said so recently.
    pub fn tray_fresh(&self) -> bool {
        self.tray_fresh_at(mono_us())
    }

    fn tray_fresh_at(&self, now: u64) -> bool {
        let rx = self.tray_rx_us.load(Ordering::SeqCst);
        self.tray_forced || (self.tray_live.load(Ordering::SeqCst) && rx != 0 && now.saturating_sub(rx) <= TRAY_FRESH_US)
    }

    /// A supervised client's live microphone with no control surface is muted: the level rule
    /// [`mic_allowed`] judged from the state now, not from the edge that last changed it. True
    /// when this call muted.
    pub fn enforce_surface(&self) -> bool {
        self.surface_missing() && self.mic_live.swap(false, Ordering::SeqCst)
    }

    /// The one answer to "may audio leave right now", read where it leaves (the encoder's gate): the
    /// target is live and, for a supervised client, the level rule allows it at this instant.
    pub fn mic_gate(&self) -> bool {
        self.mic_live.load(Ordering::SeqCst)
            && (!self.supervised || mic_allowed(true, self.tracking_held.load(Ordering::SeqCst), self.tray_fresh()))
    }

    /// A supervised client's microphone is live with no control surface (read only).
    pub fn surface_missing(&self) -> bool {
        self.supervised
            && self.mic_live.load(Ordering::SeqCst)
            && !mic_allowed(true, self.tracking_held.load(Ordering::SeqCst), self.tray_fresh())
    }

    /// A meter or loopback request arrived. It is not the controller: it never renews the
    /// controller deadline (a stalled controller whose meter keeps asking must not keep a
    /// live microphone live), and a deadline already past is enforced first. True when this
    /// call muted.
    pub fn diagnostic_arrived(&self) -> bool {
        self.enforce_deadline()
    }

    /// The microphone stream is wanted right now.
    pub fn wants_input(&self) -> bool {
        self.in_device && self.mic_live.load(Ordering::SeqCst)
    }

    /// Someone is watching the microphone level: the capture stream is open even while muted.
    /// The gate in front of the encoder is not touched, so nothing is sent.
    pub fn monitoring(&self) -> bool {
        mono_us() < self.monitor_until_us.load(Ordering::SeqCst)
    }

    /// A meter request: `Some(true)` renews the meter lease, `Some(false)` ends it.
    pub fn meter_request(&self, on: Option<bool>) {
        match on {
            Some(true) => self.monitor_until_us.store(mono_us() + MONITOR_LEASE_US, Ordering::SeqCst),
            Some(false) => self.monitor_until_us.store(0, Ordering::SeqCst),
            None => {}
        }
    }

    /// The test's requester started or renewed its lease.
    pub fn test_lease_renewed(&self) {
        self.test_until_us.store(mono_us() + MONITOR_LEASE_US, Ordering::SeqCst);
    }

    /// The test's requester has renewed within the lease.
    pub fn test_leased(&self) -> bool {
        mono_us() < self.test_until_us.load(Ordering::SeqCst)
    }

    /// The capture stream should be open: the microphone is live, or a meter is watching it
    /// (the loopback test adds its own need, see `Loopback::recording`). Readiness
    /// (`audio`) asks only [`Control::wants_input`]: a meter is not a reason to report the
    /// microphone as missing.
    pub fn wants_capture_stream(&self) -> bool {
        self.in_device && (self.mic_live.load(Ordering::SeqCst) || self.monitoring())
    }

    /// A microphone is configured at all (a device, or a synthetic source).
    pub fn has_capture(&self, cfg: &Config) -> bool {
        !matches!(cfg.capture, CaptureSpec::None)
    }

    pub fn wants_output(&self) -> bool {
        self.out_device
    }

    /// (every device the current settings need is open, why not as an `AUDIO_WHY_*`).
    /// Muted, the microphone is not needed: with nothing to open, nothing is missing.
    pub fn audio(&self) -> (bool, u8) {
        let why = |state: u8, failed: u8| match state {
            dev::OPEN => None,
            dev::FAILED => Some(failed),
            dev::LOST => Some(report_bits::AUDIO_WHY_LOST),
            _ => Some(report_bits::AUDIO_WHY_OPENING),
        };
        let out = if self.wants_output() { why(self.audio_out.load(Ordering::SeqCst), report_bits::AUDIO_WHY_OUTPUT) } else { None };
        let inp = if self.wants_input() { why(self.audio_in.load(Ordering::SeqCst), report_bits::AUDIO_WHY_INPUT) } else { None };
        match out.or(inp) {
            None => (true, 0),
            Some(w) => (false, w),
        }
    }

    /// The command a lost tracking lease turns into: unless the tray is the mute authority,
    /// an open microphone with nobody watching it is muted. Evaluated when the command
    /// reaches the front of the control queue, so it sees the effect of every earlier one.
    pub fn on_tracking_lost(&self) -> Option<Cmd> {
        if !self.tray_fresh() && self.mic_live.load(Ordering::SeqCst) {
            Some(Cmd::Apply {
                req: 0,
                mic: Some(false),
                deaf: None,
                tray_live: None,
            })
        } else {
            None
        }
    }

    /// Take new targets, then judge the microphone by the level rule ([`Control::enforce_surface`]).
    /// `tray_live` is not a way to say the tray is live: the daemon refuses it, and voice takes the
    /// tray only from the session's pipe, so it is ignored here.
    pub fn set_targets(&self, mic: Option<bool>, deaf: Option<bool>, _tray_live: Option<bool>) {
        if let Some(v) = mic {
            // Never store a live value the rule does not allow: compute it first, store once.
            let v = if self.supervised { mic_allowed(v, self.tracking_held.load(Ordering::SeqCst), self.tray_fresh()) } else { v };
            self.mic_live.store(v, Ordering::SeqCst);
        }
        if let Some(v) = deaf {
            self.deaf.store(v, Ordering::SeqCst);
        }
        self.enforce_surface();
    }

    /// `report_bits` for the current targets.
    pub fn report_state(&self) -> u8 {
        let mut s = 0;
        if !self.mic_live.load(Ordering::SeqCst) {
            s |= report_bits::MUTED;
        }
        if self.deaf.load(Ordering::SeqCst) {
            s |= report_bits::DEAF;
        }
        if self.tray_fresh() {
            s |= report_bits::TRAY_LIVE;
        }
        match self.audio() {
            (true, _) => s |= report_bits::AUDIO_OPEN,
            (false, why) => s |= why << report_bits::AUDIO_WHY_SHIFT,
        }
        s
    }

    /// The `member/<id>/voice` flags peers see.
    pub fn wire_flags(&self, cfg: &Config) -> u8 {
        wire_flags(
            self.mic_live.load(Ordering::SeqCst),
            self.deaf.load(Ordering::SeqCst),
            !matches!(cfg.capture, CaptureSpec::None),
        )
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

/// What the control thread is asked to do.
#[derive(Debug, Clone)]
pub enum Cmd {
    /// Apply the given targets; `req` is the daemon's request id (0: our own decision).
    Apply {
        req: u32,
        mic: Option<bool>,
        deaf: Option<bool>,
        tray_live: Option<bool>,
    },
    /// A question, not a change: answer with the report. (It also counts as the controller
    /// being there, see [`LINK_GRACE_US`].)
    Query { req: u32 },
    /// Re-announce the current state (after a (re)connect).
    Announce,
    /// The tracking lease went away. The control thread decides whether that mutes, in
    /// queue order (see [`Control::on_tracking_lost`]).
    TrackingLost,
    /// Hold the microphone open for a meter / start or cancel the loopback test; answered
    /// with a `VoiceAudio` that acks `req`. Mute, deafen and the wire flags are not touched.
    Audio {
        req: u32,
        monitor: Option<bool>,
        test: TestOp,
    },
    /// A menu choice about devices or receive gains; answered like `Audio` (a `refused`
    /// reason on failure).
    Setting {
        req: u32,
        setting: room_core::rt::Setting,
    },
}

pub fn spawn(sh: Arc<Shared>, rx: Receiver<Cmd>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("voice-control".into())
        .spawn(move || {
            let mut pending = false;
            let mut last_try = 0u64;
            if sh.cfg.tray_stdin {
                spawn_tray_reader(sh.clone());
            }
            while !sh.is_shutdown() {
                sh.loopback_tick();
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Cmd::Apply {
                        req,
                        mic,
                        deaf,
                        tray_live,
                    }) => {
                        pending = !apply(&sh, req, mic, deaf, tray_live);
                        last_try = mono_us();
                    }
                    Ok(Cmd::Query { req }) => {
                        send_report(&sh, req);
                    }
                    Ok(Cmd::Audio { req, monitor, test }) => {
                        let refused = apply_audio(&sh, monitor, test);
                        send_audio(&sh, req, &refused);
                    }
                    Ok(Cmd::Setting { req, setting }) => {
                        let refused = apply_setting(&sh, setting);
                        send_audio(&sh, req, &refused);
                    }
                    Ok(Cmd::Announce) => {
                        pending = !report(&sh, 0);
                        last_try = mono_us();
                    }
                    Ok(Cmd::TrackingLost) => {
                        if let Some(Cmd::Apply {
                            req,
                            mic,
                            deaf,
                            tray_live,
                        }) = sh.ctl.on_tracking_lost()
                        {
                            sh.stats.bump("tray_safety_mutes");
                            pending = !apply(&sh, req, mic, deaf, tray_live);
                            last_try = mono_us();
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        // The control surface went (the tray pipe fell silent or ended, the lease
                        // dropped): the level rule mutes, whatever else is or is not arriving.
                        if sh.ctl.surface_missing() {
                            sh.stats.bump("tray_safety_mutes");
                            pending = !apply(&sh, 0, Some(false), None, None);
                            last_try = mono_us();
                        }
                        // A supervised client whose controller has gone quiet does not stay
                        // live: muting is the safe direction, and the controller (if it comes
                        // back) sees the report and follows it.
                        if sh.cfg.supervised
                            && sh.ctl.mic_live.load(Ordering::SeqCst)
                            && mono_us().saturating_sub(sh.ctl.last_ctl_us.load(Ordering::SeqCst)) > LINK_GRACE_US
                        {
                            sh.stats.bump("link_mutes");
                            pending = !apply(&sh, 0, Some(false), None, None);
                            last_try = mono_us();
                        }
                        // A state change that could not be put on the wire (socket full, link
                        // down) is announced again until it goes out, so the room's flags
                        // cannot stay stale.
                        if pending && mono_us().saturating_sub(last_try) >= REANNOUNCE_US {
                            sh.stats.bump("control_reannounces");
                            pending = !report(&sh, 0);
                            last_try = mono_us();
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .expect("spawn control")
}

/// Read the session's tray pipe (our stdin, `--tray-stdin`) on a thread of its own: a byte 1 is
/// live, any other byte is not, and the end of the pipe or an error is not live for good. Only the
/// session holds the write end.
fn spawn_tray_reader(sh: Arc<Shared>) {
    let _ = std::thread::Builder::new().name("tray-pipe".into()).spawn(move || {
        use std::io::Read;
        let mut buf = [0u8; 64];
        let mut stdin = std::io::stdin();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    for b in &buf[..n] {
                        sh.ctl.tray_byte(*b == 1);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        sh.ctl.tray_link_lost();
    });
}

/// `true` when the report went out.
fn apply(
    sh: &Shared,
    req: u32,
    mic: Option<bool>,
    deaf: Option<bool>,
    tray_live: Option<bool>,
) -> bool {
    let c = &sh.ctl;
    let before = (
        c.mic_live.load(Ordering::SeqCst),
        c.deaf.load(Ordering::SeqCst),
    );
    c.set_targets(mic, deaf, tray_live);
    let now = (
        c.mic_live.load(Ordering::SeqCst),
        c.deaf.load(Ordering::SeqCst),
    );
    if before.0 != now.0 {
        sh.stats.bump(if now.0 { "mic_unmutes" } else { "mic_mutes" });
    }
    if before.1 != now.1 {
        sh.stats.bump(if now.1 { "deafens" } else { "undeafens" });
    }
    let v = c.version.fetch_add(1, Ordering::SeqCst) + 1;
    let deadline = mono_us() + APPLY_WAIT_US;
    while (c.enc_seen.load(Ordering::SeqCst) < v || c.mix_seen.load(Ordering::SeqCst) < v)
        && mono_us() < deadline
        && !sh.is_shutdown()
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    if c.enc_seen.load(Ordering::SeqCst) < v || c.mix_seen.load(Ordering::SeqCst) < v {
        sh.stats.bump("control_ack_timeouts");
    }
    sh.stats.bump("control_applies");
    report(sh, req)
}

/// Take a microphone-monitor and loopback-test request. Returns why a request was refused
/// (empty: taken).
fn apply_audio(sh: &Shared, monitor: Option<bool>, test: TestOp) -> String {
    sh.ctl.meter_request(monitor);
    match test {
        TestOp::Leave => String::new(),
        TestOp::Renew => {
            sh.ctl.test_lease_renewed();
            String::new()
        }
        TestOp::Cancel => {
            sh.loopback.cancel();
            sh.stats.bump("loopback_cancelled");
            String::new()
        }
        TestOp::Start { seconds } => {
            // The request is itself the first lease of the test's own: the requester renews it
            // (about every second) for as long as it waits for the recording, and a requester
            // that dies lets the recording go within the lease (`Loopback::tick`). It is not
            // the meter's lease: the capture stream is held open by the recording alone.
            sh.ctl.test_lease_renewed();
            let rate = sh.gen.capture_rate.load(Ordering::SeqCst);
            match sh.loopback.start(seconds, sh.ctl.has_capture(&sh.cfg), rate, mono_us()) {
                Ok(()) => {
                    sh.stats.bump("loopback_started");
                    String::new()
                }
                Err(why) => {
                    sh.stats.bump("loopback_refused");
                    why
                }
            }
        }
    }
}

/// How long a device switch may take before the answer goes out (the switch itself goes on).
const SWITCH_WAIT: Duration = Duration::from_millis(900);

/// Take a device or gain choice. Returns why it was refused (empty: taken).
fn apply_setting(sh: &Shared, s: room_core::rt::Setting) -> String {
    let relist = matches!(s, room_core::rt::Setting::Input(_) | room_core::rt::Setting::Output(_) | room_core::rt::Setting::Rescan);
    let refused = apply_setting_inner(sh, s);
    // The session reads the state file right after this answer: it must already say so.
    if let Some(p) = &sh.cfg.audio_state {
        crate::devstate::write_state(sh, p, relist);
    }
    refused
}

fn apply_setting_inner(sh: &Shared, s: room_core::rt::Setting) -> String {
    use room_core::rt::Setting;
    let Some(a) = sh.cfg.audio.as_ref() else {
        return "this client keeps no audio settings".into();
    };
    let saved = |a: &crate::audio::Audio| match a.persist() {
        Ok(()) => String::new(),
        Err(e) => format!("could not save the choice: {e:#}"),
    };
    match s {
        Setting::VoiceGain(g) => {
            a.gains.set_voice(g as i32);
            sh.gen.switch.dirty.store(true, Ordering::SeqCst);
            saved(a)
        }
        Setting::PersonGain(k, g) => {
            a.gains.set_person(&k.hex(), g as i32);
            sh.gen.switch.dirty.store(true, Ordering::SeqCst);
            saved(a)
        }
        Setting::Rescan => {
            sh.gen.switch.dirty.store(true, Ordering::SeqCst);
            String::new()
        }
        Setting::Input(id) => switch_device(sh, crate::devstate::IN, id),
        Setting::Output(id) => switch_device(sh, crate::devstate::OUT, id),
    }
}

/// Switch the microphone or speakers: check the device exists, hand the reopen to the device
/// manager and wait for it to settle (rolled back by the manager if the new one will not open).
fn switch_device(sh: &Shared, dir: usize, id: Option<String>) -> String {
    let Some(a) = sh.cfg.audio.as_ref() else { return String::new() };
    let what = if dir == crate::devstate::IN { "microphone" } else { "speakers" };
    let want = match resolve_device(dir == crate::devstate::IN, id.as_deref()) {
        Ok(w) => w,
        Err(why) => {
            sh.gen.switch.set_notice(format!("could not use the {what}: {why}"));
            return format!("could not use the {what}: {why}");
        }
    };
    let prev = if dir == crate::devstate::IN { a.input() } else { a.output() };
    if prev == want {
        return String::new();
    }
    let seq = sh.gen.switch.seq.load(Ordering::SeqCst);
    if dir == crate::devstate::IN {
        a.set_input(want);
    } else {
        a.set_output(want);
    }
    sh.gen.switch.begin(dir, prev);
    let deadline = mono_us() + SWITCH_WAIT.as_micros() as u64;
    while sh.gen.switch.seq.load(Ordering::SeqCst) == seq && mono_us() < deadline && !sh.is_shutdown() {
        std::thread::sleep(Duration::from_millis(5));
    }
    if sh.gen.switch.seq.load(Ordering::SeqCst) == seq {
        // Still opening: it will settle; the state file says how it went.
        return String::new();
    }
    sh.gen.switch.last_err()
}

/// The device a menu id names (`None`: the system default). An id that is not connected is an error.
#[cfg(feature = "device")]
fn resolve_device(input: bool, id: Option<&str>) -> Result<Option<crate::audio::DeviceRef>, String> {
    let Some(id) = id else { return Ok(None) };
    let l = crate::audio::dev::list().map_err(|e| format!("{e:#}"))?;
    let v = if input { l.inputs } else { l.outputs };
    v.into_iter().find(|d| d.id == id).map(Some).ok_or_else(|| "that device is not connected".to_string())
}

#[cfg(not(feature = "device"))]
fn resolve_device(_input: bool, id: Option<&str>) -> Result<Option<crate::audio::DeviceRef>, String> {
    match id {
        None => Ok(None),
        Some(id) => Ok(Some(crate::audio::DeviceRef { id: id.to_string(), name: id.to_string() })),
    }
}

/// The microphone and loopback state, as the client itself sees them.
pub fn audio_msg(sh: &Shared, ack: u32, refused: &str) -> RtMsg {
    let mic = sh.cfg.audio.as_ref().and_then(|a| a.mic_level()).map(|(rms, peak)| MicLevel {
        rms_cdb: (rms * 100.0).round().clamp(-32_000.0, 32_000.0) as i16,
        peak_cdb: (peak * 100.0).round().clamp(-32_000.0, 32_000.0) as i16,
    });
    let st = sh.loopback.status();
    RtMsg::VoiceAudio {
        ack,
        mic,
        state: st.state,
        t_ds: st.t_ds,
        of_ds: st.of_ds,
        reason: st.reason,
        refused: refused.to_string(),
    }
}

fn send_audio(sh: &Shared, ack: u32, refused: &str) -> bool {
    if !sh.link.is_up() {
        return false;
    }
    sh.link.send(&audio_msg(sh, ack, refused)) == SendOutcome::Sent
}

/// Answer a question: the report alone (nothing changed, so peers hear nothing).
fn send_report(sh: &Shared, ack: u32) -> bool {
    if !sh.link.is_up() {
        return false;
    }
    // The audio facts first: the report answers the waiting request, and the daemon must
    // already hold them when it builds its reply.
    send_audio(sh, 0, "");
    let state = sh.ctl.report_state();
    sh.link.send(&RtMsg::VoiceReport { ack, state }) == SendOutcome::Sent
}

/// Tell the daemon (and so peers) the state: the wire flags first, then the report that
/// answers `ack`.
/// `true` when both messages were sent.
fn report(sh: &Shared, ack: u32) -> bool {
    let flags = sh.ctl.wire_flags(&sh.cfg);
    let state = sh.ctl.report_state();
    // A report during a reconnect is lost; the reader announces again once it is up.
    if !sh.link.is_up() {
        sh.stats.bump("control_report_no_link");
        return false;
    }
    send_audio(sh, 0, "");
    let a = sh.link.send(&RtMsg::SetState {
        flags,
        incarnation: sh.incarnation,
    });
    let b = sh.link.send(&RtMsg::VoiceReport { ack, state });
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
    fn a_meter_request_neither_renews_nor_outruns_the_controller_deadline() {
        let c = Control::new(&Config {
            supervised: true,
            ..Config::default()
        });
        c.mic_live.store(true, Ordering::SeqCst);
        // The controller spoke long ago; the meter's renewal is the first message after a stall.
        c.last_ctl_us.store(1, Ordering::SeqCst);
        assert!(c.diagnostic_arrived(), "the expired deadline is enforced first");
        assert!(!c.mic_live.load(Ordering::SeqCst), "a stalled controller's live microphone is muted");
        // A diagnostic never counts as the controller being there.
        c.mic_live.store(true, Ordering::SeqCst);
        let before = c.last_ctl_us.load(Ordering::SeqCst);
        c.diagnostic_arrived();
        assert_eq!(c.last_ctl_us.load(Ordering::SeqCst), before, "no renewal from a meter");
    }

    #[test]
    fn the_meter_and_the_test_hold_separate_leases() {
        let c = Control::new(&Config::default());
        // A test starts: its lease is its own, and the capture stream is not held for it.
        c.test_lease_renewed();
        assert!(c.test_leased() && !c.monitoring(), "a test is not a meter");
        // A meter comes and goes: the test's lease is neither ended nor prolonged by it.
        c.meter_request(Some(true));
        assert!(c.monitoring());
        c.meter_request(Some(false));
        assert!(!c.monitoring() && c.test_leased(), "the meter ending does not end the test's lease");
        // The test's requester dies while a meter still renews: the test lease lapses anyway.
        c.test_until_us.store(1, Ordering::SeqCst);
        c.meter_request(Some(true));
        assert!(c.monitoring() && !c.test_leased(), "a meter does not keep a dead test's requester alive");
    }

    #[test]
    fn wire_flags_follow_the_targets() {
        assert_eq!(wire_flags(true, false, true), voice_state::LISTENING | voice_state::MIC);
        assert_eq!(wire_flags(false, false, true), voice_state::LISTENING);
        assert_eq!(wire_flags(true, true, true), voice_state::MIC);
        assert_eq!(wire_flags(false, true, true), 0);
        assert_eq!(wire_flags(true, false, false), voice_state::LISTENING, "no capture: never MIC");
    }

    /// The safety mute is evaluated in queue order: an unmute queued ahead of the loss is
    /// applied first, so the loss then mutes it. (Decided at arrival, the mic still read as
    /// muted, nothing was queued, and the unmute left the mic open with no tracker.)
    #[test]
    fn a_queued_unmute_does_not_slip_past_the_safety_mute() {
        let c = Control::new(&Config {
            start_muted: true,
            ..Config::default()
        });
        assert!(c.on_tracking_lost().is_none(), "decided now: still muted, nothing to do");
        // The queue: Apply{unmute}, then TrackingLost.
        c.mic_live.store(true, Ordering::SeqCst);
        match c.on_tracking_lost() {
            Some(Cmd::Apply { mic: Some(false), .. }) => {}
            other => panic!("expected a mute, got {other:?}"),
        }
        // A live tray signal keeps the mic as it is.
        tray(&c, true, 0);
        assert!(c.on_tracking_lost().is_none());
    }

    fn supervised() -> Control {
        Control::new(&Config { supervised: true, start_muted: true, ..Config::default() })
    }

    /// Make the tray look fresh (`age_us` old) or live-but-stale.
    fn tray(c: &Control, live: bool, age_us: u64) {
        c.tray_live.store(live, Ordering::SeqCst);
        c.tray_rx_us.store(mono_us().saturating_sub(age_us).max(1), Ordering::SeqCst);
    }

    #[test]
    fn the_mic_rule_over_every_input() {
        for wanted in [false, true] {
            for lease in [false, true] {
                for fresh in [false, true] {
                    assert_eq!(mic_allowed(wanted, lease, fresh), wanted && (lease || fresh), "{wanted} {lease} {fresh}");
                }
            }
        }
        assert!(!mic_allowed(true, false, false), "no surface: never");
        assert!(!mic_allowed(false, true, true), "not wanted: never");
    }

    #[test]
    fn an_ordinary_unmute_with_no_surface_is_muted_before_any_tray_event() {
        let c = supervised();
        c.set_targets(Some(true), None, None);
        assert!(!c.mic_live.load(Ordering::SeqCst), "no pipe byte, no lease");
        // A stale 1 proves nothing, and neither does a tray_live the caller claims.
        tray(&c, true, TRAY_FRESH_US + 1_000_000);
        c.set_targets(Some(true), None, Some(true));
        assert!(!c.mic_live.load(Ordering::SeqCst), "a stale byte is not live; the wire flag is ignored");
        tray(&c, true, 0);
        c.set_targets(Some(true), None, None);
        assert!(c.mic_live.load(Ordering::SeqCst), "a fresh live byte allows it");
    }

    #[test]
    fn the_gate_where_audio_leaves_applies_the_rule_itself() {
        let c = supervised();
        // The target says live (as if stored a moment before the enforcement ran), nothing allows it.
        c.mic_live.store(true, Ordering::SeqCst);
        assert!(!c.mic_gate(), "no surface: the gate is shut though the target is live");
        tray(&c, true, 0);
        assert!(c.mic_gate());
        tray(&c, true, TRAY_FRESH_US + 1_000_000);
        assert!(!c.mic_gate(), "a stale byte shuts it");
        c.tracking_held.store(true, Ordering::SeqCst);
        assert!(c.mic_gate(), "a lease opens it");
        c.mic_live.store(false, Ordering::SeqCst);
        assert!(!c.mic_gate());
        // set_targets never stores a live value that is not allowed.
        let d = supervised();
        d.set_targets(Some(true), None, None);
        assert!(!d.mic_live.load(Ordering::SeqCst));
        // An unsupervised client is not subject to the rule.
        let u = Control::new(&Config::default());
        u.mic_live.store(true, Ordering::SeqCst);
        assert!(u.mic_gate());
    }

    #[test]
    fn a_tray_that_goes_silent_or_ends_mutes_a_live_mic_with_no_lease() {
        let c = supervised();
        tray(&c, true, 0);
        c.set_targets(Some(true), None, None);
        assert!(c.mic_live.load(Ordering::SeqCst));
        tray(&c, true, TRAY_FRESH_US + 1_000_000);
        assert!(c.enforce_deadline(), "silence past the freshness window: the next pass mutes");
        assert!(!c.mic_live.load(Ordering::SeqCst));
        tray(&c, true, 0);
        c.set_targets(Some(true), None, None);
        c.tray_link_lost();
        assert!(c.enforce_deadline() && !c.mic_live.load(Ordering::SeqCst), "end of file is not live");
        tray(&c, true, 0);
        c.set_targets(Some(true), None, None);
        c.tray_byte(false);
        assert!(c.enforce_deadline() && !c.mic_live.load(Ordering::SeqCst), "a not-live byte mutes at once");
    }

    #[test]
    fn a_held_lease_is_a_surface_without_the_tray() {
        let c = supervised();
        c.tracking_held.store(true, Ordering::SeqCst);
        c.set_targets(Some(true), None, None);
        assert!(c.mic_live.load(Ordering::SeqCst));
        c.tracking_held.store(false, Ordering::SeqCst);
        assert!(matches!(c.on_tracking_lost(), Some(Cmd::Apply { mic: Some(false), .. })));
        assert!(c.enforce_deadline() && !c.mic_live.load(Ordering::SeqCst), "and the level rule agrees");
    }

    #[test]
    fn the_forced_tray_is_a_debug_only_test_override() {
        let c = Control::new(&Config { supervised: true, start_muted: true, tray_live: true, ..Config::default() });
        c.set_targets(Some(true), None, None);
        assert_eq!(c.mic_live.load(Ordering::SeqCst), cfg!(debug_assertions));
    }

    /// Whatever happens, in whatever order (up to six steps of every kind), a supervised client's
    /// live microphone always has a lease or a fresh live tray behind it once the step's own
    /// enforcement ran (a control message or an encoder pass).
    #[test]
    fn a_live_mic_always_has_a_surface_over_every_short_sequence() {
        #[derive(Clone, Copy, Debug)]
        enum Op {
            Unmute,
            Mute,
            Lease(bool),
            Byte(bool),
            Stale,
            Closed,
            Pass,
            RawLive,
        }
        const OPS: [Op; 8] = [Op::Unmute, Op::Mute, Op::Lease(true), Op::Lease(false), Op::Byte(true), Op::Byte(false), Op::Stale, Op::Closed];
        let all: Vec<Op> = OPS.iter().copied().chain([Op::Pass, Op::RawLive]).collect();
        let mut n = 0usize;
        fn run(depth: usize, all: &[Op], trail: &mut Vec<Op>, n: &mut usize) {
            if depth == 0 {
                return;
            }
            for &op in all {
                // Each branch is rebuilt by replaying its trail.
                trail.push(op);
                let c2 = replay(trail);
                assert!(!c2.mic_gate() || c2.tracking_held.load(Ordering::SeqCst) || c2.tray_fresh());
                assert!(
                    !c2.mic_live.load(Ordering::SeqCst) || c2.tracking_held.load(Ordering::SeqCst) || c2.tray_fresh(),
                    "a live mic with no surface after {trail:?}"
                );
                *n += 1;
                run(depth - 1, all, trail, n);
                trail.pop();
            }
        }
        fn replay(trail: &[Op]) -> Control {
            let c = supervised();
            for op in trail {
                match *op {
                    Op::Unmute => c.set_targets(Some(true), None, None),
                    Op::Mute => c.set_targets(Some(false), None, None),
                    Op::Lease(h) => {
                        c.tracking_held.store(h, Ordering::SeqCst);
                        // A dropped lease is judged on the control thread, in queue order.
                        if !h {
                            if let Some(Cmd::Apply { mic, deaf, tray_live, .. }) = c.on_tracking_lost() {
                                c.set_targets(mic, deaf, tray_live);
                            }
                        }
                    }
                    Op::Byte(live) => c.tray_byte(live),
                    Op::Stale => c.tray_rx_us.store(1, Ordering::SeqCst),
                    Op::Closed => c.tray_link_lost(),
                    Op::Pass => {
                        c.enforce_deadline();
                    }
                    // A target stored live and not yet enforced (the interleaving point between
                    // "targets received" and "enforced").
                    Op::RawLive => c.mic_live.store(true, Ordering::SeqCst),
                }
                // What the sender would read at this point, before any enforcement.
                assert!(!c.mic_gate() || c.tracking_held.load(Ordering::SeqCst) || c.tray_fresh(), "the gate is open with no surface after {op:?} in {trail:?}");
                // Every control message and every encoder pass ends in the level rule; a plain
                // `Byte`/`Stale`/`Lease` is followed by the pass or the control loop's next turn.
                c.enforce_deadline();
            }
            c
        }
        let mut trail = Vec::new();
        run(5, &all, &mut trail, &mut n);
        assert!(n > 10_000, "the sequences were enumerated ({n})");
    }

    #[test]
    fn audio_needs_only_the_devices_the_settings_use() {
        let cfg = Config {
            capture: CaptureSpec::Device,
            output: OutputSpec::Device,
            start_muted: true,
            ..Config::default()
        };
        let c = Control::new(&cfg);
        // Muted: the microphone is not needed, the speakers are.
        assert_eq!(c.audio(), (false, report_bits::AUDIO_WHY_OPENING));
        c.audio_out.store(dev::OPEN, Ordering::SeqCst);
        assert_eq!(c.audio(), (true, 0), "speakers open, muted: nothing else is needed");
        assert_ne!(c.report_state() & report_bits::AUDIO_OPEN, 0);
        // Unmuting needs the microphone, which is not open yet.
        c.mic_live.store(true, Ordering::SeqCst);
        assert_eq!(c.audio(), (false, report_bits::AUDIO_WHY_OPENING));
        c.audio_in.store(dev::FAILED, Ordering::SeqCst);
        assert_eq!(c.audio(), (false, report_bits::AUDIO_WHY_INPUT));
        assert_eq!(report_bits::audio_reason(c.report_state()), "no usable audio input (microphone)");
        c.audio_in.store(dev::OPEN, Ordering::SeqCst);
        assert_eq!(c.audio(), (true, 0));
        c.audio_out.store(dev::LOST, Ordering::SeqCst);
        assert_eq!(c.audio(), (false, report_bits::AUDIO_WHY_LOST));
        // No device configured: nothing to open, always ready.
        assert_eq!(Control::new(&Config::default()).audio(), (true, 0));
    }

    #[test]
    fn a_supervised_client_starts_muted_whatever_it_is_given() {
        let c = Control::new(&Config {
            supervised: true,
            start_muted: false,
            ..Config::default()
        });
        assert!(!c.mic_live.load(Ordering::SeqCst));
    }

    #[test]
    fn start_flags_set_the_targets() {
        let cfg = Config {
            start_muted: true,
            start_deaf: true,
            tray_live: true,
            ..Config::default()
        };
        let c = Control::new(&cfg);
        let tray = if cfg!(debug_assertions) { report_bits::TRAY_LIVE } else { 0 };
        assert_eq!(c.report_state(), report_bits::MUTED | report_bits::DEAF | tray | report_bits::AUDIO_OPEN);
        assert_eq!(Control::new(&Config::default()).report_state(), report_bits::AUDIO_OPEN);
    }
}
