//! `prim voice` as a child of the session, and the one place its mic and deafen state is
//! decided.
//!
//! The voice client is the only owner of "is the microphone live", "am I deafened" and "are
//! my audio devices open". This module keeps only what the person asked for (`want_mic`,
//! `want_deaf`) and pushes it over the room daemon's control channel; what the menu shows
//! is voice's own answer to a question asked within the last moment. No answer (a frozen,
//! starting or dead client) is "owner unavailable": nothing is inferred from launch
//! arguments, pids or files.
//!
//! - Every voice process starts supervised: muted, and muting itself if this session goes
//!   quiet. The link thread pushes the wanted state as soon as the process answers.
//! - A process is proven ours by the incarnation we gave it on its command line coming
//!   back in its report; nothing else is ever signalled. A voice left by an older session
//!   is not adopted (a new start takes the lease over it).
//! - The voice process dies with this session (parent-death signal, see `procs`).

use std::path::{Path, PathBuf};
use prim_sys::proc::Child;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use prim_client::paths;
use prim_client::client::VoiceError;
use prim_client::session::VoiceState;
use prim_client::wire::VoiceStatus;

use crate::procs;

/// An answer older than this is no answer.
const FRESH: Duration = Duration::from_millis(1500);
/// How often the link asks when nothing else wakes it.
const ASK_EVERY: Duration = Duration::from_millis(500);
/// How long a setter waits for voice to confirm.
const CONFIRM: Duration = Duration::from_millis(1500);
/// A run this long counts as healthy: the next failure starts the back-off over.
const STABLE: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// How often the session repeats the surface byte when nothing changed. Voice counts it current for
/// 3 s (`prim_voice::control::TRAY_FRESH_US`), so this is three beats.
const SURFACE_BEAT: Duration = Duration::from_secs(1);

struct Inner {
    want_mic: bool,
    want_deaf: bool,
    pid: Option<i32>,
    /// What the running process was told to call itself (`--incarnation`).
    incarnation: u32,
    /// One per started process, and the epoch whose desired state voice has acknowledged.
    epoch: u64,
    synced: u64,
    /// One per change of the wanted state, and the last one voice acknowledged.
    gen: u64,
    acked: u64,
    report: Option<(Instant, VoiceStatus)>,
    /// A microphone-monitor or loopback-test request waiting for the link thread (which holds
    /// the connection to the room daemon) and its answer.
    audio_req: Option<AudioReq>,
    audio_res: Option<Result<VoiceStatus, String>>,
    /// A caller of `audio` owns the hand-off from its request to its answer (no second caller
    /// may take the first one's reply).
    audio_busy: bool,
}

#[derive(Clone)]
struct AudioReq {
    monitor: Option<bool>,
    test: Option<&'static str>,
    seconds: Option<u8>,
    /// A device or gain choice (rides the same hand-off).
    setting: Option<SettingReq>,
}

#[derive(Clone)]
struct SettingReq {
    op: String,
    id: Option<String>,
    key: Option<String>,
    cdb: Option<i32>,
}

/// The wanted state and the latest answer from voice, shared with the link thread.
pub struct Owner {
    m: Mutex<Inner>,
    kick: Condvar,
    done: Condvar,
    /// Who is watching the microphone level, each with a lease of their own.
    meter: Mutex<MeterLeases>,
}

impl Owner {
    pub fn new() -> Arc<Owner> {
        Arc::new(Owner {
            m: Mutex::new(Inner {
                // Being in the room without talking is the default.
                want_mic: false,
                want_deaf: false,
                pid: None,
                incarnation: 0,
                epoch: 0,
                synced: 0,
                gen: 0,
                acked: 0,
                report: None,
                audio_req: None,
                audio_res: None,
                audio_busy: false,
            }),
            kick: Condvar::new(),
            done: Condvar::new(),
            meter: Mutex::new(MeterLeases::default()),
        })
    }

    /// A watcher's renewal or letting go; what (if anything) to tell voice (`MeterLeases::request`).
    pub fn meter_request(&self, who: &str, on: bool) -> Option<bool> {
        self.meter.lock().unwrap_or_else(|e| e.into_inner()).request(who, on, Instant::now())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.m.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn spawned(&self, pid: i32, incarnation: u32) {
        let mut g = self.lock();
        g.pid = Some(pid);
        g.incarnation = incarnation;
        g.epoch += 1;
        g.report = None;
        self.kick.notify_all();
    }

    fn gone(&self) {
        let mut g = self.lock();
        g.pid = None;
        g.report = None;
        self.done.notify_all();
    }

    /// Back to the documented start: muted and hearing.
    fn reset(&self) {
        let mut g = self.lock();
        g.want_mic = false;
        g.want_deaf = false;
        g.gen += 1;
    }

    /// The one write path for mic and deafen (the menu and `prim ctl voice` both end here).
    /// Records what is wanted, then waits (briefly) for voice to confirm. Muting is
    /// recorded before anything else and cannot be undone by an older answer.
    pub fn set(&self, mic: Option<bool>, deaf: Option<bool>) {
        let mut g = self.lock();
        if let Some(m) = mic {
            g.want_mic = m;
        }
        if let Some(d) = deaf {
            g.want_deaf = d;
        }
        g.gen += 1;
        let want = g.gen;
        self.kick.notify_all();
        let deadline = Instant::now() + CONFIRM;
        while g.acked < want && g.pid.is_some() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            g = self.done.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        // Unconfirmed: the direction that is not the safe one is dropped, not kept for later.
        // A click that voice never saw must not take effect when it comes back; the person
        // clicks again once it answers. (Muting stays: it is pushed until voice confirms.)
        if g.acked < want {
            let mut dropped = false;
            if mic == Some(true) && g.want_mic {
                g.want_mic = false;
                dropped = true;
            }
            if deaf == Some(false) && !g.want_deaf {
                g.want_deaf = true;
                dropped = true;
            }
            if dropped {
                g.gen += 1;
                self.kick.notify_all();
            }
        }
    }

    /// The one path for the microphone meter and the loopback test: hands the request to the
    /// link thread and waits for voice's answer. Errors: voice is not there, does not answer,
    /// or refused (`loopback.refused`: a test already runs).
    pub fn audio(&self, monitor: Option<bool>, test: Option<&'static str>, seconds: Option<u8>) -> Result<(), String> {
        self.hand_off(AudioReq { monitor, test, seconds, setting: None })
    }

    /// A device or gain choice for voice, through the same hand-off. Errors say why it was refused.
    pub fn setting(&self, op: &str, id: Option<String>, key: Option<String>, cdb: Option<i32>) -> Result<(), String> {
        let setting = Some(SettingReq { op: op.to_string(), id, key, cdb });
        self.hand_off(AudioReq { monitor: None, test: None, seconds: None, setting })
    }

    fn hand_off(&self, req: AudioReq) -> Result<(), String> {
        let mut g = self.lock();
        if g.pid.is_none() {
            return Err("voice is not running".into());
        }
        // One at a time: the slot is a hand-off, not a queue.
        let deadline = Instant::now() + CONFIRM + Duration::from_millis(1500);
        while g.audio_busy {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("voice is busy with another audio request".into());
            }
            g = self.done.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        g.audio_busy = true;
        g.audio_res = None;
        g.audio_req = Some(req);
        self.kick.notify_all();
        let deadline = Instant::now() + CONFIRM + Duration::from_millis(1500);
        let res = loop {
            if let Some(r) = g.audio_res.take() {
                break r;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                g.audio_req = None;
                break Err("voice did not answer".into());
            }
            g = self.done.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        };
        g.audio_busy = false;
        self.done.notify_all();
        let st = res?;
        // Show what voice just said without making the report look fresher than it is.
        if let Some((_, r)) = g.report.as_mut() {
            r.loopback = st.loopback.clone();
            r.mic_level = st.mic_level;
        }
        if !st.loopback.refused.is_empty() {
            return Err(st.loopback.refused);
        }
        Ok(())
    }

    pub fn wanted(&self) -> (bool, bool) {
        let g = self.lock();
        (g.want_mic, g.want_deaf)
    }

    /// Voice's answer, if it is recent enough to show.
    fn fresh(&self) -> Option<VoiceStatus> {
        let g = self.lock();
        g.report
            .as_ref()
            .filter(|(t, _)| t.elapsed() < FRESH)
            .map(|(_, s)| s.clone())
    }

    fn has_ever_answered(&self) -> bool {
        self.lock().report.is_some()
    }

    /// The link thread: keep asking voice, and keep telling it what is wanted until it
    /// agrees. Runs for the life of the session.
    pub fn run_link(self: Arc<Self>, sock: PathBuf) {
        let client = prim_client::Client::start(prim_client::transport::LocalTransport::new(sock));
        loop {
            let (pid, incarnation, epoch, gen, want_mic, want_deaf, push) = {
                let mut g = self.lock();
                if g.pid.is_none() || (g.epoch == g.synced && g.gen == g.acked && g.audio_req.is_none()) {
                    g = self.kick.wait_timeout(g, ASK_EVERY).unwrap_or_else(|e| e.into_inner()).0;
                }
                (
                    g.pid,
                    g.incarnation,
                    g.epoch,
                    g.gen,
                    g.want_mic,
                    g.want_deaf,
                    g.epoch != g.synced || g.gen != g.acked,
                )
            };
            if pid.is_none() {
                continue;
            }
            // A meter or loopback request is answered first and on its own: it changes no
            // wanted state, so it neither pushes nor compares anything.
            let audio = self.lock().audio_req.take();
            if let Some(a) = audio {
                let r = match &a.setting {
                    Some(s) => client.voice_setting(&s.op, s.id.as_deref(), s.key.as_deref(), s.cdb),
                    None => client.voice_audio(a.monitor, a.test, a.seconds),
                }
                    .map_err(|e| match e {
                        VoiceError::NotRunning => "voice is not running".to_string(),
                        VoiceError::Reconnecting => "voice is reconnecting; try again in a moment".to_string(),
                        VoiceError::NoAck => "voice did not answer".to_string(),
                        other => format!("{other:?}"),
                    });
                let mut g = self.lock();
                g.audio_res = Some(r);
                self.done.notify_all();
                continue;
            }
            let answer = if push {
                client.voice_control(Some(want_mic), Some(want_deaf), None)
            } else {
                client.voice_control(None, None, None)
            };
            let mut g = self.lock();
            let mut failed = false;
            match answer {
                Ok(st) if st.voice_running && st.reported && st.incarnation == incarnation && g.epoch == epoch => {
                    if push {
                        g.synced = epoch;
                        g.acked = g.acked.max(gen);
                    }
                    if g.gen == gen {
                        // Voice can mute itself (it lost this session, or tracking): that
                        // sticks. Anything that does not match the wanted state otherwise
                        // is pushed again, a mute first.
                        if st.muted && g.want_mic {
                            g.want_mic = false;
                        }
                        if (!st.muted && !g.want_mic) || st.deaf != g.want_deaf {
                            g.gen += 1;
                        }
                    }
                    g.report = Some((Instant::now(), st));
                }
                // Someone else holds the lease, or nothing answered: not our owner.
                other => {
                    failed = true;
                    // The request is queued at a voice that does not answer: the unmute must
                    // not be left to fire when it wakes up, so it is withdrawn now.
                    if push && matches!(other, Err(prim_client::client::VoiceError::NoAck)) && g.gen == gen {
                        // Only what voice last said differs from: a confirmed live mic or an
                        // already-open ear is not a pending request.
                        let (was_muted, was_deaf) = g.report.as_ref().map_or((true, false), |(_, s)| (s.muted, s.deaf));
                        if want_mic && g.want_mic && was_muted {
                            g.want_mic = false;
                            g.gen += 1;
                        }
                        if !want_deaf && !g.want_deaf && was_deaf {
                            g.want_deaf = true;
                            g.gen += 1;
                        }
                    }
                }
            }
            self.done.notify_all();
            drop(g);
            if failed && push {
                // Voice has not taken the lease yet: do not spin.
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

pub struct Voice {
    /// The session starts voice by itself once a room is up.
    pub wanted: bool,
    pub owner: Arc<Owner>,
    child: Option<Child>,
    state: &'static str,
    detail: String,
    starts: u32,
    /// Private-sink mode for tests: a tone "microphone" and a null output, never real devices.
    test: bool,
    started_at: Instant,
    /// How long to wait after the next failure, and when to try again (None: not until
    /// someone asks).
    backoff: Duration,
    retry_at: Option<Instant>,
    /// The retry should take the lease over (it was lost to another program).
    retry_takeover: bool,
    /// Where voice publishes its device lists and gains (set when it is started).
    audio_state: Option<PathBuf>,
    /// The write end of voice's stdin: the one way it learns a control surface (a live tray, or a
    /// window process) exists. Only this session holds it. None: voice runs with no surface signal
    /// and so needs a held tracking lease to keep a microphone open.
    surface_pipe: Option<std::fs::File>,
    /// What the session last said through it, and when.
    surface_sent: Option<(bool, Instant)>,
    /// What the session wants said now (set under the state lock from the lifecycle's own state).
    surface: bool,
}

impl Voice {
    pub fn new(auto: bool) -> Voice {
        Voice {
            wanted: auto,
            owner: Owner::new(),
            child: None,
            state: "off",
            detail: String::new(),
            starts: 0,
            // Test audio (a tone and a null sink): never in a release build, whatever the environment says.
            test: crate::test_hook("PRIM_SESSION_VOICE_TEST").is_some() || crate::test_hook("PRIM_UI_VOICE_TEST").is_some(),
            started_at: Instant::now(),
            backoff: Duration::ZERO,
            retry_at: None,
            retry_takeover: false,
            audio_state: None,
            surface_pipe: None,
            surface_sent: None,
            surface: false,
        }
    }

    fn pid(&self) -> Option<i32> {
        self.child.as_ref().map(|c| c.id() as i32)
    }

    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    pub fn view(&self) -> VoiceState {
        let fresh = self.owner.fresh();
        let (want_mic, want_deaf) = self.owner.wanted();
        // What the menu shows is voice's own answer. Without one the microphone shows as wanted
        // (the wanted state, never a claim voice has not confirmed) and the reason says why.
        let (mic_level, loopback) = match &fresh {
            Some(s) => (s.mic_level, s.loopback.clone()),
            // Not an answer: neither idle nor done. A front end waiting on a test keeps waiting.
            None => (None, prim_client::wire::Loopback { state: "unknown".into(), ..Default::default() }),
        };
        let (mic, deaf, audio_open, audio_error) = match &fresh {
            Some(s) => (!s.muted, s.deaf, s.audio_open, s.audio_error.clone()),
            None => {
                let why = if !self.running() {
                    if self.detail.is_empty() { "voice is not running".to_string() } else { self.detail.clone() }
                } else if self.owner.has_ever_answered() {
                    "voice is not answering".to_string()
                } else {
                    "starting voice".to_string()
                };
                // Not knowing is not "off": a microphone that was live stays shown as it was wanted
                // (so its mute stays offered); only a mute click or voice's own answer changes it.
                (want_mic, want_deaf, false, why)
            }
        };
        let running = self.running();
        let phase = phase_of(
            running,
            fresh.is_some(),
            self.owner.has_ever_answered(),
            audio_open,
            &audio_error,
            self.state,
            &self.detail,
        )
        .to_string();
        VoiceState {
            audio_open,
            audio_error,
            phase,
            running,
            wanted: self.wanted,
            mic,
            deaf,
            state: self.state.to_string(),
            detail: self.detail.clone(),
            pid: self.pid().map(|p| p as u32),
            starts: self.starts,
            mic_level,
            loopback,
            audio: self
                .audio_state
                .as_ref()
                .filter(|_| running)
                .and_then(|p| prim_client::audiostate::AudioState::read(p, Duration::from_secs(8))),
        }
    }

    fn args(&self, sock: &Path, takeover: bool, incarnation: u32) -> Vec<String> {
        // The devices follow the wanted state inside voice; the session only says what
        // kind of sources and sinks there are. Tests get a tone and a null sink.
        let (capture, output) = if self.test { ("tone:auto", "null") } else { ("device", "device") };
        let mut a = vec![
            "voice".to_string(),
            "--supervised".to_string(),
            format!("--incarnation={incarnation}"),
            format!("--rt-socket={}", paths::rt_socket(sock).display()),
            // Poses are read from the room daemon: say where it is instead of letting voice guess.
            format!("--room-socket={}", sock.display()),
            format!("--levels={}", paths::voice_levels(sock).display()),
            format!("--visemes={}", paths::voice_visemes(sock).display()),
            format!("--audio-state={}", paths::voice_audio_state(sock).display()),
            "--tray-stdin".to_string(),
            format!("--capture={capture}"),
            format!("--output={output}"),
        ];
        if takeover {
            a.push("--takeover".into());
        }
        a
    }

    /// Keep this a single place: how a start is made.
    fn start(&mut self, sock: &Path, takeover: bool) {
        self.retry_at = None;
        if !cfg!(unix) {
            // No realtime voice socket on this platform yet: say so instead of retrying.
            self.state = "failed";
            self.detail = "voice is not available on Windows yet".into();
            return;
        }
        self.audio_state = Some(paths::voice_audio_state(sock));
        let incarnation = random_incarnation();
        let args = self.args(sock, takeover, incarnation);
        match procs::spawn_tied_with_pipe(&args, "voice.log") {
            Ok(mut c) => {
                self.surface_pipe = c.stdin.take();
                self.surface_sent = None;
                set_nonblocking(self.surface_pipe.as_ref());
                self.beat();
                self.owner.spawned(c.id() as i32, incarnation);
                self.child = Some(c);
                self.state = "running";
                self.detail.clear();
                self.starts += 1;
                self.started_at = Instant::now();
            }
            Err(e) => {
                self.state = "failed";
                self.detail = e.to_string();
                self.schedule_retry(Duration::from_secs(1), false);
            }
        }
    }

    fn schedule_retry(&mut self, base: Duration, takeover: bool) {
        self.backoff = if self.backoff.is_zero() { base } else { (self.backoff * 2).min(BACKOFF_MAX) };
        self.retry_at = Some(Instant::now() + self.backoff);
        self.retry_takeover = takeover;
    }

    /// Say whether a control surface exists (a live tray, or a window process). Written the moment
    /// it changes and repeated about once a second: voice counts it only while the last byte was
    /// live and recent, so a session that stalls or dies leaves the microphone to the lease alone.
    pub fn set_surface(&mut self, surface: bool) {
        self.surface = surface;
        self.beat();
    }

    fn beat(&mut self) {
        use std::io::Write;
        let Some(pipe) = self.surface_pipe.as_mut() else { return };
        let due = match self.surface_sent {
            Some((was, at)) => was != self.surface || at.elapsed() >= SURFACE_BEAT,
            None => true,
        };
        if !due {
            return;
        }
        match pipe.write(&[u8::from(self.surface)]) {
            Ok(1) => self.surface_sent = Some((self.surface, Instant::now())),
            // A full pipe: voice is not reading; it will count us not live. Try again next time.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            // Voice is gone: its exit is handled by `poll`.
            Err(_) => self.surface_pipe = None,
            Ok(_) => {}
        }
    }

    fn kill_running(&mut self) {
        self.surface_pipe = None;
        if let Some(mut c) = self.child.take() {
            procs::terminate(c.id() as i32);
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
        self.owner.gone();
    }

    pub fn stop(&mut self) {
        self.kill_running();
        self.state = "off";
        self.detail.clear();
        self.retry_at = None;
        self.backoff = Duration::ZERO;
        // Next time voice is turned on it starts muted and hearing, as documented.
        self.owner.reset();
    }

    pub fn stop_at(&mut self, _sock: &Path) {
        self.stop();
    }

    /// Someone turned voice on. If another program held the lease (or voice kept
    /// failing), this is the person saying "take it": start with `--takeover`.
    pub fn turn_on(&mut self, room_up: bool, sock: &Path) {
        self.wanted = true;
        if !self.running() && matches!(self.state, "busy" | "failed" | "restarting") {
            self.backoff = Duration::ZERO;
            self.retry_at = None;
            self.state = "off";
            self.detail.clear();
            if room_up {
                self.start(sock, true);
            }
        }
    }

    /// Make sure a client runs for a change of mic or deafen.
    pub fn ensure_running(&mut self, room_up: bool, sock: &Path) {
        if !self.running() && self.wanted && room_up {
            self.start(sock, true);
        }
    }

    pub fn poll(&mut self, room_up: bool, sock: &Path) {
        if let Some(c) = &mut self.child {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                self.surface_pipe = None;
                self.owner.gone();
                if self.started_at.elapsed() >= STABLE {
                    self.backoff = Duration::ZERO;
                }
                let one = Duration::from_secs(1);
                match st.code() {
                    Some(3) => {
                        self.state = "busy";
                        self.detail = "another program holds the voice lease".into();
                    }
                    Some(5) => {
                        self.state = "off";
                        self.detail = "the room daemon went away".into();
                    }
                    // A usage or configuration error: trying again changes nothing.
                    Some(2) => {
                        self.state = "failed";
                        self.detail = explain_exit(2, &procs::last_run_log("voice.log"));
                    }
                    Some(4) => {
                        self.state = "restarting";
                        self.detail = "lost its lease; restarting".into();
                        self.schedule_retry(one, true);
                    }
                    // The audio devices would not open: devices come and go (a headset
                    // plugged in, the sound server restarted), so look again, slowly.
                    Some(6) => {
                        self.state = "failed";
                        self.detail = explain_exit(6, &procs::last_run_log("voice.log"));
                        self.schedule_retry(Duration::from_secs(5), false);
                    }
                    // Success or a signal: it was told to stop, or it crashed. Never
                    // relaunch at once.
                    Some(0) | None => {
                        self.state = "restarting";
                        self.detail = "stopped; restarting".into();
                        self.schedule_retry(one, false);
                    }
                    Some(n) => {
                        self.state = "failed";
                        self.detail = explain_exit(n, &procs::last_run_log("voice.log"));
                        self.schedule_retry(one, false);
                    }
                }
            }
        }
        if self.wanted && room_up && !self.running() && self.retry_at.is_some_and(|t| Instant::now() >= t) {
            let takeover = self.retry_takeover;
            self.start(sock, takeover);
        }
        // Voice follows the room: start it when a room is up.
        if self.wanted && room_up && !self.running() && self.state == "off" {
            self.start(sock, false);
        }
    }
}

fn random_incarnation() -> u32 {
    use std::io::Read;
    let mut b = [0u8; 4];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        b = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1))
        .to_le_bytes();
    }
    u32::from_le_bytes(b).max(1)
}

/// One line for the room menu from a failed voice client's last run: which device it could
/// not open and the cause, without the sound libraries' own chatter (`ALSA lib ...`).
fn explain_exit(code: i32, log: &str) -> String {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("---") && !l.starts_with("ALSA lib"))
        .collect();
    let cause = lines.last().copied().unwrap_or("no message");
    let cause = cause.strip_prefix("prim voice: ").unwrap_or(cause);
    let what = if log.contains("output stream") {
        "no usable audio output (speakers)"
    } else if log.contains("input stream") || log.contains("input config") || log.contains("default input") {
        "no usable audio input (microphone)"
    } else if log.contains("default output") {
        "no usable audio output (speakers)"
    } else {
        return format!("exited with {code}: {cause}");
    };
    format!("{what}: {cause}")
}

/// The one place that turns voice's state into a phase for front ends (see `VoiceState::phase`).
/// `fresh`: voice answered within the last moment. A voice that died because no device would
/// open is a device problem, and the fix (another device) is in the menu.
pub fn phase_of(
    running: bool,
    fresh: bool,
    ever_answered: bool,
    audio_open: bool,
    audio_error: &str,
    state: &str,
    detail: &str,
) -> &'static str {
    if !running {
        if detail.starts_with("no usable audio") || detail.starts_with("the audio device") {
            return "device_error";
        }
        return match state {
            "restarting" => "restarting",
            "busy" => "busy",
            _ => "off",
        };
    }
    if !fresh {
        return if ever_answered { "unavailable" } else { "starting" };
    }
    if audio_open {
        "ready"
    } else if audio_error.is_empty() || audio_error == "opening the audio devices" {
        "starting"
    } else {
        "device_error"
    }
}

/// How long a meter requester's lease holds the microphone open (voice's own is the same).
const METER_LEASE: Duration = Duration::from_secs(3);

/// Meter leases, one per requester. Voice holds one lease for "somebody is watching"; this is
/// what decides when the last watcher has really gone, so one watcher exiting never closes the
/// microphone under another, and one that dies without a word lapses on its own.
#[derive(Default)]
pub struct MeterLeases {
    held: std::collections::HashMap<String, Instant>,
}

impl MeterLeases {
    /// A watcher renewed (`on`) or let go. What to tell voice: `Some(true)` renews its lease,
    /// `Some(false)` ends it, `None` leaves it (another watcher still holds the microphone).
    pub fn request(&mut self, who: &str, on: bool, now: Instant) -> Option<bool> {
        self.held.retain(|_, at| now.saturating_duration_since(*at) < METER_LEASE);
        if on {
            self.held.insert(who.to_string(), now);
            Some(true)
        } else {
            self.held.remove(who);
            self.held.is_empty().then_some(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{explain_exit, phase_of, MeterLeases, Voice};
    use prim_client::wire::VoiceStatus;
    use std::time::{Duration, Instant};

    fn answer(v: &Voice, age: Duration, muted: bool, open: bool) {
        let st = VoiceStatus {
            voice_running: true,
            reported: true,
            muted,
            audio_open: open,
            audio_error: if open { String::new() } else { "no speakers".into() },
            ..Default::default()
        };
        v.owner.lock().report = Some((Instant::now() - age, st));
    }

    #[test]
    fn one_watcher_letting_go_leaves_the_others_lease_alone() {
        let t0 = Instant::now();
        let mut l = MeterLeases::default();
        assert_eq!(l.request("menu", true, t0), Some(true));
        assert_eq!(l.request("ctl", true, t0), Some(true));
        assert_eq!(l.request("ctl", false, t0 + Duration::from_secs(1)), None, "the menu still watches");
        assert_eq!(l.request("menu", false, t0 + Duration::from_secs(1)), Some(false), "the last one out closes it");
    }

    #[test]
    fn a_watcher_that_died_does_not_hold_the_microphone_for_the_others_exit() {
        let t0 = Instant::now();
        let mut l = MeterLeases::default();
        l.request("dead", true, t0);
        l.request("menu", true, t0 + Duration::from_secs(5));
        assert_eq!(l.request("menu", false, t0 + Duration::from_secs(5)), Some(false), "a lapsed lease no longer counts");
    }

    #[test]
    fn the_phase_is_decided_here() {
        // running, fresh, devices open
        assert_eq!(phase_of(true, true, true, true, "", "running", ""), "ready");
        assert_eq!(phase_of(true, true, true, false, "opening the audio devices", "running", ""), "starting");
        assert_eq!(phase_of(true, true, true, false, "", "running", ""), "starting");
        assert_eq!(phase_of(true, true, true, false, "no input device", "running", ""), "device_error");
        // running but silent: unavailable once it has answered, starting before
        assert_eq!(phase_of(true, false, true, false, "voice is not answering", "running", ""), "unavailable");
        assert_eq!(phase_of(true, false, false, false, "starting voice", "running", ""), "starting");
        // not running
        assert_eq!(phase_of(false, false, true, false, "", "busy", ""), "busy");
        assert_eq!(phase_of(false, false, true, false, "", "restarting", "lost its lease; restarting"), "restarting");
        assert_eq!(phase_of(false, false, false, false, "", "failed", "no usable audio output (speakers): x"), "device_error");
        assert_eq!(phase_of(false, false, false, false, "", "off", ""), "off");
    }

    #[test]
    fn the_menu_shows_voices_own_fresh_answer_and_nothing_else() {
        let v = Voice::new(false);
        let s = v.view();
        assert!(!s.audio_open && !s.mic, "nothing runs");
        // An answer from voice, however it got there, is what shows while it is recent.
        answer(&v, Duration::ZERO, false, true);
        let s = v.view();
        assert!(s.audio_open && s.mic && s.audio_error.is_empty());
        answer(&v, Duration::ZERO, true, false);
        let s = v.view();
        assert!(!s.audio_open && !s.mic && s.audio_error == "no speakers");
        // An old answer is no answer: owner unavailable, with a reason, never "open".
        answer(&v, Duration::from_secs(3), false, true);
        let s = v.view();
        assert!(!s.audio_open && !s.mic && !s.audio_error.is_empty());
    }

    #[test]
    fn a_missing_device_is_named_without_alsa_chatter() {
        let log = "--- t ---\nALSA lib dlmisc.c:339:(x) Cannot open shared library libasound_module_pcm_pipewire.so\n\
Error: opening the output stream (48 kHz stereo f32)\n\nCaused by:\n    ALSA function 'snd_pcm_open' failed with error 'No such device or address (6)'\n";
        assert_eq!(
            explain_exit(1, log),
            "no usable audio output (speakers): ALSA function 'snd_pcm_open' failed with error 'No such device or address (6)'"
        );
        let mic = "Error: input config\n\nCaused by:\n    no default input device\n";
        assert!(explain_exit(1, mic).starts_with("no usable audio input (microphone): "));
        // The client's own one-line form of the same failure.
        let one = "prim voice: opening the output stream (48 kHz stereo f32): ALSA function 'snd_pcm_open' failed\n";
        assert_eq!(
            explain_exit(1, one),
            "no usable audio output (speakers): opening the output stream (48 kHz stereo f32): ALSA function 'snd_pcm_open' failed"
        );
        assert_eq!(explain_exit(2, "usage: prim voice\n"), "exited with 2: usage: prim voice");
    }
}

/// Make our end of the pipe non-blocking: a voice that stops reading must not stall the session.
#[cfg(unix)]
fn set_nonblocking(f: Option<&std::fs::File>) {
    use std::os::fd::AsRawFd;
    if let Some(f) = f {
        // SAFETY: plain fcntl calls on a descriptor we own.
        unsafe {
            let fl = libc::fcntl(f.as_raw_fd(), libc::F_GETFL);
            if fl >= 0 {
                libc::fcntl(f.as_raw_fd(), libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
        }
    }
}

#[cfg(not(unix))]
fn set_nonblocking(_: Option<&std::fs::File>) {}
