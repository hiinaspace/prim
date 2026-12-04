//! `prim voice` as a child of the session: kept running while a room is up.
//!
//! Wiring round 4 (docs/room/VOICE-CONTROL.md): the voice process is the one authority for
//! mic and deafen. The session keeps no desired mic or deafen state and never makes an
//! Unmute of its own. It does three things only:
//!
//! - **Lifecycle.** It starts voice when a room is up (always `--start-muted`, with
//!   `--start-deaf` if voice last reported deafened, and a fresh `--incarnation`), notices
//!   exits, and adopts a voice process an earlier session left running.
//! - **Relay.** A front end's Mute / Unmute / Deafen / Undeafen (with the version it saw) goes
//!   to voice unchanged, through the daemon ([`Link::set`]); the reply is voice's report. A
//!   retry is safe: a repeated Unmute names a version voice has moved past and is refused.
//! - **Report.** What it shows is what voice last reported, folded in version order, so a
//!   late reply or a stale status read never replaces a newer one.
//!
//! A toggle never starts, replaces or takes over a voice process. Exit 4 means another
//! program took the lease over (or policy ended it): not fought.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use prim_client::client::{Client, VoiceError, VoiceSet};
use prim_client::paths;
use prim_client::session::VoiceState;
use prim_client::transport::UnixTransport;
use prim_client::wire::VoiceStatus;

use crate::procs;

/// The one way to talk to a running voice client (faked in tests).
pub trait Link {
    fn status(&self, sock: &Path) -> Result<VoiceStatus, VoiceError>;
    /// Relay one change to voice and return its report.
    fn set(&self, sock: &Path, set: VoiceSet) -> Result<VoiceStatus, VoiceError>;
}

/// The real thing: the room daemon's local API (`voice_control` / `voice_status`).
pub struct Daemon;

impl Link for Daemon {
    fn status(&self, sock: &Path) -> Result<VoiceStatus, VoiceError> {
        connect(sock)?.voice_status()
    }

    fn set(&self, sock: &Path, set: VoiceSet) -> Result<VoiceStatus, VoiceError> {
        let c = connect(sock)?;
        if let Some(d) = test_delay(set) {
            std::thread::sleep(d);
        }
        // `voice_reconnecting` / no ack: wait and send the same change again (never a
        // restart). Safe because voice decides each one against its own version.
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            match c.voice_set(set) {
                Err(VoiceError::Reconnecting | VoiceError::NoAck) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(200))
                }
                r => return r,
            }
        }
    }
}

/// Test only, with `PRIM_SESSION_VOICE_TEST` set: `PRIM_SESSION_TEST_SEND_DELAY_MS` holds
/// every relay this long before it goes out, `PRIM_SESSION_TEST_UNMUTE_DELAY_MS` holds only
/// Unmutes, so a test can put other presses or a relaunch inside the window
/// (`crates/prim/tests/voice_press.rs`).
fn test_delay(set: VoiceSet) -> Option<Duration> {
    std::env::var_os("PRIM_SESSION_VOICE_TEST")?;
    let ms = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let mut t = ms("PRIM_SESSION_TEST_SEND_DELAY_MS");
    if matches!(set, VoiceSet::Mic { live: true, .. }) {
        t += ms("PRIM_SESSION_TEST_UNMUTE_DELAY_MS");
    }
    (t > 0).then(|| Duration::from_millis(t))
}

/// A nonzero stream incarnation for a new voice process, different from `prev`.
fn fresh_incarnation(prev: Option<u32>) -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut n = 0u64;
    loop {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        h.write_u64(now.map(|d| d.as_nanos() as u64).unwrap_or(0) ^ n);
        h.write_u32(std::process::id());
        let i = h.finish() as u32;
        if i != 0 && Some(i) != prev {
            return i;
        }
        n += 1;
    }
}

fn connect(sock: &Path) -> Result<Client, VoiceError> {
    let c = Client::start(UnixTransport::new(sock));
    for _ in 0..50 {
        if c.is_connected() {
            return Ok(c);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(VoiceError::Other("room daemon not reachable".into()))
}

/// What voice last reported, with its versions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub mic: bool,
    pub deaf: bool,
    pub mic_ver: u64,
    pub deaf_ver: u64,
}

/// A status read, planned under the lock (the supervisor's probe).
pub struct Job {
    pid: i32,
}

pub struct JobResult {
    job: Job,
    res: Result<VoiceStatus, VoiceError>,
}

/// Unlocked: do the read.
pub fn run_job(link: &dyn Link, sock: &Path, job: Job) -> JobResult {
    JobResult { res: link.status(sock), job }
}

pub struct Voice {
    /// The session starts voice by itself once a room is up.
    pub wanted: bool,
    /// What voice last reported (never what was asked for).
    seen: Seen,
    /// Relays in flight (the `pending` flag).
    pub relaying: u32,
    child: Option<Child>,
    /// A voice client left by an earlier session (we have no `Child`, only its pid).
    adopted: Option<i32>,
    /// The running process's stream incarnation, when known.
    inc: Option<u32>,
    state: &'static str,
    detail: String,
    starts: u32,
    last_probe: Option<Instant>,
    /// Private-sink mode for tests: a tone "microphone" and a null output, never real devices.
    test: bool,
}

impl Voice {
    pub fn new(auto: bool) -> Voice {
        Voice {
            wanted: auto,
            seen: Seen::default(),
            relaying: 0,
            child: None,
            adopted: None,
            inc: None,
            state: "off",
            detail: String::new(),
            starts: 0,
            last_probe: None,
            test: std::env::var_os("PRIM_SESSION_VOICE_TEST").is_some()
                || std::env::var_os("PRIM_UI_VOICE_TEST").is_some(),
        }
    }

    fn pid(&self) -> Option<i32> {
        self.child.as_ref().map(|c| c.id() as i32).or(self.adopted)
    }

    pub fn running(&self) -> bool {
        self.pid().is_some()
    }

    #[cfg(test)]
    pub fn seen(&self) -> Seen {
        self.seen
    }

    pub fn view(&self) -> VoiceState {
        VoiceState {
            running: self.running(),
            wanted: self.wanted,
            mic: self.seen.mic,
            deaf: self.seen.deaf,
            state: self.state.to_string(),
            detail: self.detail.clone(),
            pid: self.pid().map(|p| p as u32),
            starts: self.starts,
            pending: self.relaying > 0,
            mic_ver: self.seen.mic_ver,
            deaf_ver: self.seen.deaf_ver,
            incarnation: self.inc.unwrap_or(0),
            refused: false,
        }
    }

    /// Take in a report from voice (a relay's reply or a status read), in version order: a
    /// report for another process, or older than what is shown, changes nothing.
    pub fn fold(&mut self, st: &VoiceStatus) {
        if !st.voice_running || !st.reported || st.incarnation == 0 {
            return;
        }
        match self.inc {
            Some(i) if i != st.incarnation => return,
            Some(_) => {}
            // Adopted with no incarnation on its command line: the lease holder's.
            None if self.running() => self.inc = Some(st.incarnation),
            None => return,
        }
        if st.mic_ver >= self.seen.mic_ver {
            self.seen.mic = st.mic;
            self.seen.mic_ver = st.mic_ver;
        }
        if st.deaf_ver >= self.seen.deaf_ver {
            self.seen.deaf = st.deaf;
            self.seen.deaf_ver = st.deaf_ver;
        }
    }

    /// Voice starts muted, with the deafen state it last reported.
    fn args(&self, sock: &Path, takeover: bool) -> Vec<String> {
        let capture = if self.test { "tone:auto" } else { "device" };
        let output = if self.test { "null" } else { "device" };
        let mut a = vec![
            "voice".to_string(),
            format!("--rt-socket={}", paths::rt_socket(sock).display()),
            format!("--levels={}", paths::voice_levels(sock).display()),
            format!("--capture={capture}"),
            format!("--output={output}"),
            // Always muted: only an Unmute from a front end opens the mic.
            "--start-muted".to_string(),
        ];
        if self.seen.deaf {
            a.push("--start-deaf".into());
        }
        if crate::tray::live() {
            a.push("--tray-live".into());
        }
        if takeover {
            a.push("--takeover".into());
        }
        a
    }

    /// Keep this a single place: how a start is made.
    fn start(&mut self, sock: &Path, takeover: bool) {
        let mut args = self.args(sock, takeover);
        // A new incarnation: every version the old process handed out is stale for it.
        let inc = fresh_incarnation(self.inc);
        args.push(format!("--incarnation={inc}"));
        match procs::spawn(&args, "voice.log") {
            Ok(c) => {
                self.child = Some(c);
                self.adopted = None;
                self.inc = Some(inc);
                self.state = "running";
                self.detail.clear();
                self.starts += 1;
                // Muted, deafened as before, no version yet (its first report brings them).
                self.seen = Seen { mic: false, deaf: self.seen.deaf, mic_ver: 0, deaf_ver: 0 };
                self.last_probe = None;
            }
            Err(e) => {
                self.state = "failed";
                self.detail = e.to_string();
            }
        }
    }

    fn kill_running(&mut self, sock: &Path) {
        if let Some(mut c) = self.child.take() {
            procs::terminate(c.id() as i32);
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
        if let Some(p) = self.adopted.take() {
            procs::terminate(p);
        }
        // Any other voice client on this room (a stray from an older window).
        for (pid, _) in procs::find("voice", "rt-socket", &[paths::rt_socket(sock)], false) {
            procs::terminate(pid);
        }
    }

    pub fn stop(&mut self) {
        let sock = std::env::var_os("PRIM_SOCKET")
            .map(PathBuf::from)
            .unwrap_or_else(paths::room_socket);
        self.stop_at(&sock);
    }

    pub fn stop_at(&mut self, sock: &Path) {
        self.kill_running(sock);
        self.state = "off";
        self.detail.clear();
        self.inc = None;
        // Next time voice is turned on it starts muted and hearing, as documented.
        self.seen = Seen::default();
    }

    /// Someone turned voice on. If another program held the lease (or voice kept
    /// failing), this is the person saying "take it": start with `--takeover`.
    pub fn turn_on(&mut self, room_up: bool, sock: &Path) {
        self.wanted = true;
        if !self.running() && matches!(self.state, "busy" | "failed") {
            self.state = "off";
            self.detail.clear();
            if room_up {
                self.start(sock, true);
            }
        }
    }

    /// Under the lock: a status read once a second while voice runs (it is how voice's own
    /// changes, such as its safety mute, reach the status).
    pub fn next_job(&mut self, room_up: bool) -> Option<Job> {
        let pid = self.pid()?;
        if !room_up {
            return None;
        }
        if self.last_probe.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.last_probe = Some(Instant::now());
            return Some(Job { pid });
        }
        None
    }

    /// Under the lock again: fold in the read.
    pub fn finish(&mut self, r: JobResult) {
        if self.pid() != Some(r.job.pid) {
            return;
        }
        if let Ok(st) = r.res {
            self.fold(&st);
        }
    }

    /// Find a voice client for this room that is already running and treat it as ours.
    /// Its mic and deafen state is read from its own report.
    pub fn adopt(&mut self, link: &dyn Link, sock: &Path) {
        let found = procs::find("voice", "rt-socket", &[paths::rt_socket(sock)], false);
        if let Some((pid, argv)) = found.into_iter().next() {
            // Its incarnation: from its command line (session-made starts name it), else
            // from the lease holder's report (`fold`).
            self.inc = argv.iter().find_map(|a| a.strip_prefix("--incarnation=")?.parse().ok());
            self.adopted = Some(pid);
            self.state = "running";
            self.wanted = true;
            // Unknown until its report: shown muted, deafened as started.
            self.seen = Seen { deaf: argv.iter().any(|a| a == "--start-deaf"), ..Seen::default() };
            if let Ok(st) = link.status(sock) {
                self.fold(&st);
            }
        }
    }

    pub fn poll(&mut self, room_up: bool, sock: &Path) {
        if let Some(c) = &mut self.child {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                match st.code() {
                    Some(0) | None => self.state = "off",
                    Some(3) => {
                        self.state = "busy";
                        self.detail = "another program holds the voice lease".into();
                    }
                    Some(5) => {
                        self.state = "off";
                        self.detail = "the room daemon went away".into();
                    }
                    Some(4) => {
                        // Takeover or policy only (a lost lease is retried in-process).
                        self.state = "busy";
                        self.detail = "another voice client took over, or policy ended it".into();
                    }
                    Some(n) => {
                        self.state = "failed";
                        self.detail = format!("exited with {n}: {}", procs::last_log_line("voice.log"));
                    }
                }
            }
        }
        if let Some(p) = self.adopted {
            if !procs::pid_alive(p) {
                self.adopted = None;
                self.state = "off";
            }
        }
        // Voice follows the room: start it when a room is up, drop it when the room is gone.
        if self.wanted && room_up && !self.running() && self.state == "off" {
            self.start(sock, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(inc: u32, mic: bool, mic_ver: u64, deaf: bool, deaf_ver: u64) -> VoiceStatus {
        VoiceStatus {
            voice_running: true,
            reported: true,
            incarnation: inc,
            mic,
            mic_ver,
            deaf,
            deaf_ver,
            ..Default::default()
        }
    }

    /// A voice that is "up": any live pid will do; no process is touched.
    fn up(inc: u32) -> Voice {
        let mut v = Voice::new(true);
        v.adopted = Some(std::process::id() as i32);
        v.state = "running";
        v.inc = Some(inc);
        v
    }

    const SOCK: &str = "/nonexistent/room.sock";

    #[test]
    fn reports_fold_in_version_order_whatever_the_arrival_order() {
        let mut v = up(7);
        // An Unmute's reply (ver 3, live) and a later Mute's reply (ver 4, muted) arrive in
        // the wrong order; a stale status read (ver 2) comes last.
        v.fold(&st(7, false, 4, false, 1));
        v.fold(&st(7, true, 3, false, 1));
        v.fold(&st(7, false, 2, false, 1));
        assert_eq!(v.seen(), Seen { mic: false, deaf: false, mic_ver: 4, deaf_ver: 1 });
        // A safety mute arrives through the probe as a newer version.
        v.fold(&st(7, true, 5, false, 1));
        v.fold(&st(7, false, 6, false, 1));
        assert!(!v.view().mic && v.view().mic_ver == 6);
    }

    #[test]
    fn a_report_from_another_process_is_ignored() {
        let mut v = up(7);
        v.fold(&st(7, false, 2, false, 1));
        v.fold(&st(8, true, 9, true, 9));
        assert_eq!(v.seen(), Seen { mic: false, deaf: false, mic_ver: 2, deaf_ver: 1 });
    }

    #[test]
    fn mic_and_deafen_versions_are_separate() {
        let mut v = up(7);
        v.fold(&st(7, true, 5, false, 1));
        // A deafen reply carrying an older mic version leaves the mic as it is.
        v.fold(&st(7, false, 4, true, 2));
        assert!(v.view().mic && v.view().deaf);
    }

    #[test]
    fn a_start_is_muted_keeps_the_reported_deafen_and_has_no_version() {
        let mut v = Voice::new(true);
        v.seen = Seen { mic: true, deaf: true, mic_ver: 9, deaf_ver: 9 };
        let a = v.args(Path::new(SOCK), false);
        assert!(a.iter().any(|x| x == "--start-muted"), "{a:?}");
        assert!(a.iter().any(|x| x == "--start-deaf"), "{a:?}");
    }

    #[test]
    fn the_session_has_no_desired_state_to_resend() {
        // Nothing but a probe is ever planned: no job can carry a mic or deafen change.
        let mut v = up(7);
        let j = v.next_job(true).unwrap();
        let _: Job = j;
        assert!(v.next_job(true).is_none(), "one probe a second");
    }

    #[test]
    fn adopting_takes_the_incarnation_from_the_first_report() {
        let mut v = Voice::new(true);
        v.adopted = Some(std::process::id() as i32);
        v.fold(&st(42, true, 3, false, 1));
        assert_eq!((v.inc, v.view().mic), (Some(42), true));
        v.fold(&st(43, false, 9, false, 9));
        assert!(v.view().mic, "only the adopted process's reports count");
    }
}
