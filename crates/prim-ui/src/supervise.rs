//! What the dev window still does by itself: launch other clients (`prim watch`) and short
//! audio helpers. The room daemon and `prim voice` are the session supervisor's
//! (`prim session`, crate `prim-session`); [`start_daemon`], [`stop_daemon`] and [`Voice`]
//! here only send it requests.

use std::collections::VecDeque;
use prim_client::session::{SessionClient, SessionRequest};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::Result;

/// The `prim` binary to spawn: this one, or `PRIM_UI_EXE` (tests run from another binary).
pub fn exe() -> PathBuf {
    std::env::var_os("PRIM_UI_EXE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("prim"))
}

/// Where the window keeps logs of what it spawned.
pub fn log_dir() -> PathBuf {
    let base = prim_sys::paths::state_home();
    let d = base.join("prim").join("ui");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn socket_path() -> PathBuf {
    prim_client::paths::room_socket()
}

pub fn rt_socket_path(socket: &Path) -> PathBuf {
    socket.with_file_name("rt.sock")
}

/// Where `prim voice` publishes the live microphone level while it is running.
pub fn voice_levels_path(socket: &Path) -> PathBuf {
    socket.with_file_name("voice.levels")
}

/// Where the settings panel's own meter (`prim voice meter`) publishes it when voice is off.
pub fn meter_levels_path(socket: &Path) -> PathBuf {
    socket.with_file_name("meter.levels")
}

pub fn daemon_alive(socket: &Path) -> bool {
    prim_sys::ipc::alive(socket)
}

/// Asks "is the daemon there?" on a worker thread, so the window never waits on a
/// connect (a stale endpoint can make one take seconds). One probe at a time.
pub struct AliveProbe {
    rx: Option<std::sync::mpsc::Receiver<bool>>,
}

impl AliveProbe {
    pub fn new() -> Self {
        Self { rx: None }
    }

    pub fn in_flight(&self) -> bool {
        self.rx.is_some()
    }

    /// Start a probe unless one is already running. Returns at once.
    pub fn begin(&mut self, socket: &Path) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let socket = socket.to_path_buf();
        self.rx = Some(rx);
        let spawned = std::thread::Builder::new().name("daemon-probe".into()).spawn(move || {
            let _ = tx.send(daemon_alive(&socket));
        });
        if spawned.is_err() {
            self.rx = None;
        }
    }

    /// The finished probe's answer, if there is one. Never blocks.
    pub fn poll(&mut self) -> Option<bool> {
        match self.rx.as_ref()?.try_recv() {
            Ok(v) => {
                self.rx = None;
                Some(v)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
        }
    }
}

impl Default for AliveProbe {
    fn default() -> Self {
        Self::new()
    }
}

fn log_file(name: &str) -> Result<File> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir().join(name))?;
    use std::io::Write;
    let _ = writeln!(f, "--- {:?} ---", std::time::SystemTime::now());
    Ok(f)
}

fn last_log_line(name: &str) -> String {
    std::fs::read_to_string(log_dir().join(name))
        .ok()
        .and_then(|s| {
            s.lines()
                .rev()
                .find(|l| !l.trim().is_empty() && !l.starts_with("---"))
                .map(str::to_string)
        })
        .unwrap_or_default()
}

pub(crate) fn command(args: &[String], log: &str) -> Result<Command> {
    let mut c = Command::new(exe());
    c.args(args)
        .stdin(Stdio::null())
        .stdout(log_file(log)?)
        .stderr(log_file(log)?);
    prim_sys::proc::own_group(&mut c);
    Ok(c)
}

#[derive(Clone, Debug)]
pub enum StartMode {
    Found { meta: String },
    Join(String),
    Resume(String),
}

/// Ask the session (starting it if none runs) to start the room daemon for `mode`.
pub fn start_daemon(mode: &StartMode, socket: &Path) -> Result<()> {
    let sc = SessionClient::new(socket);
    sc.ensure_running(socket)?;
    let req = match mode {
        StartMode::Found { meta } => SessionRequest::Create { name: meta.trim().to_string(), args: vec![] },
        StartMode::Join(t) => SessionRequest::Join { token: t.trim().to_string(), args: vec![] },
        StartMode::Resume(h) => SessionRequest::Resume { room: h.clone(), args: vec![] },
    };
    sc.call(&req).map(|_| ()).map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn terminate(pid: i32) {
    prim_sys::proc::terminate(pid as u32);
}

/// Leave the room and stop the daemon (and voice), through the session.
pub fn stop_daemon(socket: &Path) -> bool {
    let sc = SessionClient::new(socket);
    if sc.alive() {
        let _ = sc.call(&SessionRequest::Leave);
    }
    !daemon_alive(socket)
}

/// Rooms with saved state on this machine, newest first: `(room hex, modified)`.
pub fn saved_rooms() -> Vec<(String, std::time::SystemTime)> {
    let mut v: Vec<_> = std::fs::read_dir(prim_room::state::rooms_root())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let md = e.path().join("room.bin").metadata().ok()?;
            let t = md.modified().ok()?;
            (name.len() == 64 && !name.starts_with('.')).then_some((name, t))
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v
}

// ---- supervised programs --------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum ProcState {
    Off,
    Running,
    /// Exited and will be relaunched.
    Restarting(String),
    /// `prim voice` exit 3: another program holds the lease.
    Busy,
    Failed(String),
}

/// One program the window started and watches.
pub struct Supervised {
    pub id: &'static str,
    pub state: ProcState,
    child: Option<Child>,
    restarts: VecDeque<Instant>,
}

impl Supervised {
    pub fn new(id: &'static str) -> Self {
        Self {
            id,
            state: ProcState::Off,
            child: None,
            restarts: VecDeque::new(),
        }
    }

    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    /// Start a helper that lives as long as the session `session_pid`: not tied to this
    /// window (it survives the window closing or crashing) but to the program that owns
    /// the call, so it can never outlive it.
    pub fn start(&mut self, args: &[String], session_pid: u32, session_start: Option<String>) -> Result<()> {
        self.stop(); // never overwrite (and so orphan) a live child
        // The session reported its own pid and start time: the helper checks both, so a pid
        // that was reused in the meantime cannot redirect it. Without the start time there is
        // nothing to pin the pid to, and no helper is started.
        let Some(start) = session_start.filter(|s| !s.is_empty()) else {
            anyhow::bail!("the session did not report its start time; not starting a helper it cannot be tied to");
        };
        let mut cmd = command(args, &format!("{}.log", self.id))?;
        cmd.env(prim_sys::proc::DIE_WITH_ENV, session_pid.to_string());
        cmd.env(prim_sys::proc::DIE_WITH_START_ENV, start);
        let c = cmd.spawn()?;
        self.child = Some(c);
        self.state = ProcState::Running;
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            terminate(c.id() as i32);
            // Reap off-thread so the window never waits on it.
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
        self.state = ProcState::Off;
    }

    /// Notice an exit. Returns true when the program should be started again now
    /// (`relaunch`: only for exits that are expected, with a rate limit).
    pub fn poll(&mut self, relaunch: bool) -> bool {
        let Some(c) = &mut self.child else {
            return false;
        };
        let Ok(Some(st)) = c.try_wait() else {
            return false;
        };
        self.child = None;
        let code = st.code();
        let log = format!("{}.log", self.id);
        match code {
            Some(0) | None => self.state = ProcState::Off,
            Some(3) => self.state = ProcState::Busy,
            Some(5) => {
                self.state = ProcState::Failed("the room daemon went away".into());
            }
            Some(4) if relaunch => {
                let now = Instant::now();
                self.restarts.retain(|t| now.duration_since(*t) < Duration::from_secs(30));
                if self.restarts.len() >= 5 {
                    self.state = ProcState::Failed("keeps stopping; not restarting".into());
                } else {
                    self.restarts.push_back(now);
                    self.state = ProcState::Restarting("lost its lease; restarting".into());
                    return true;
                }
            }
            Some(n) => {
                let tail = last_log_line(&log);
                self.state = ProcState::Failed(format!("exited with {n}: {tail}"));
            }
        }
        false
    }
}

/// The session's voice client as the window sees it: it asks, the session does.
pub struct Voice {
    pub sup: VoiceView,
    pub mic: bool,
    pub deaf: bool,
    socket: PathBuf,
    test: bool,
    last: Instant,
}

/// Running state of the session's voice client.
pub struct VoiceView {
    pub state: ProcState,
    running: bool,
}

impl VoiceView {
    pub fn running(&self) -> bool {
        self.running
    }
}

impl Voice {
    pub fn new(socket: &Path) -> Self {
        Self {
            sup: VoiceView { state: ProcState::Off, running: false },
            mic: false,
            deaf: false,
            socket: socket.to_path_buf(),
            test: std::env::var_os("PRIM_UI_VOICE_TEST").is_some()
                || std::env::var_os("PRIM_SESSION_VOICE_TEST").is_some(),
            last: Instant::now() - Duration::from_secs(10),
        }
    }

    /// Tone microphone and null speakers instead of real devices.
    pub fn test_mode(&self) -> bool {
        self.test
    }

    fn ask(&mut self, req: SessionRequest) {
        let sc = SessionClient::new(&self.socket);
        match sc.ensure_running(&self.socket).and_then(|_| sc.call(&req)) {
            Ok(st) => self.apply(&st),
            Err(e) => self.sup.state = ProcState::Failed(e.to_string()),
        }
    }

    fn apply(&mut self, st: &prim_client::session::SessionStatus) {
        let v = &st.voice;
        self.mic = v.mic;
        self.deaf = v.deaf;
        self.sup.running = v.running;
        self.sup.state = match v.state.as_str() {
            "running" => ProcState::Running,
            "restarting" => ProcState::Restarting(v.detail.clone()),
            "busy" => ProcState::Busy,
            "failed" => ProcState::Failed(v.detail.clone()),
            _ => ProcState::Off,
        };
    }

    /// Turn voice on (muted, hearing). `takeover`: the session replaces another program's.
    pub fn start(&mut self, _takeover: bool) {
        self.ask(SessionRequest::Voice { on: true });
    }

    pub fn stop(&mut self) {
        self.ask(SessionRequest::Voice { on: false });
    }

    pub fn restart_with(&mut self, mic: bool, deaf: bool) {
        self.ask(SessionRequest::SetMic { on: mic });
        self.ask(SessionRequest::SetDeafen { on: deaf });
    }

    /// Refresh from the session about twice a second.
    pub fn tick(&mut self) {
        if self.last.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last = Instant::now();
        if let Ok(st) = SessionClient::new(&self.socket).status() {
            self.apply(&st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    const ROLE: &str = "PRIM_UI_TEST_ROLE";
    const HELPER: &str = "PRIM_UI_TEST_HELPER";

    fn me(test: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", test, "--nocapture", "--test-threads=1"]);
        c
    }

    /// The program the window supervises, and the stand-in for the session: the same test
    /// binary, told which by the environment.
    #[test]
    fn helper_role() {
        match std::env::var(HELPER).as_deref() {
            Ok("helper") => {
                // What `prim watch` does at start.
                prim_sys::proc::die_with_session(|| std::process::exit(0));
                std::thread::sleep(Duration::from_secs(120));
            }
            Ok("session") => std::thread::sleep(Duration::from_secs(120)),
            _ => {}
        }
    }

    #[test]
    fn window_role() {
        if std::env::var(ROLE).as_deref() != Ok("window") {
            return;
        }
        let dir = std::env::var("PRIM_UI_TEST_STATE").unwrap();
        let session: u32 = std::env::var("PRIM_UI_TEST_SESSION").unwrap().parse().unwrap();
        std::env::set_var("XDG_STATE_HOME", &dir);
        std::env::set_var("LOCALAPPDATA", &dir);
        std::env::set_var("PRIM_UI_EXE", std::env::current_exe().unwrap());
        std::env::set_var(HELPER, "helper");
        let mut s = Supervised::new("t");
        s.start(&["--exact".into(), "supervise::tests::helper_role".into(), "--nocapture".into()], session, std::env::var("PRIM_UI_TEST_START").ok()).unwrap();
        println!("\nHELPER {}", s.child.as_ref().unwrap().id());
        use std::io::Write;
        std::io::stdout().flush().unwrap();
        std::process::exit(0);
    }

    fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        f()
    }

    /// Kills (and reaps) what a test started, even when an assertion unwinds first.
    struct Reap(Option<std::process::Child>);
    impl Drop for Reap {
        fn drop(&mut self) {
            if let Some(c) = &mut self.0 {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// Start a stand-in session and a window that starts a helper for it with `start` as the
    /// session's start token. Returns the guard for the session, the helper's pid and a guard
    /// that kills the helper if the test ends before it did.
    fn start_helper(start: &str) -> (Reap, u32, HelperGuard) {
        let state = tempfile::tempdir().unwrap();
        let session = me("supervise::tests::helper_role").env(HELPER, "session").stdout(Stdio::null()).spawn().unwrap();
        let session_id = session.id();
        let session = Reap(Some(session));
        let start = if start.is_empty() { prim_sys::proc::start_token(session_id).expect("the stand-in session has a start time") } else { start.to_string() };
        let window = me("supervise::tests::window_role")
            .env(ROLE, "window")
            .env("PRIM_UI_TEST_STATE", state.path())
            .env("PRIM_UI_TEST_SESSION", session_id.to_string())
            .env("PRIM_UI_TEST_START", start)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut window = Reap(Some(window));
        let mut lines = BufReader::new(window.0.as_mut().unwrap().stdout.take().unwrap()).lines();
        let pid: u32 = loop {
            let l = lines.next().expect("the window exited before reporting").unwrap();
            if let Some(p) = l.trim().strip_prefix("HELPER ") {
                break p.trim().parse().unwrap();
            }
        };
        let guard = HelperGuard(prim_sys::proc::Hold::open(pid));
        window.0.as_mut().unwrap().wait().unwrap();
        (session, pid, guard)
    }

    /// Kills, at the end of the test, exactly the helper process it holds (a pidfd / process
    /// handle taken when the pid was reported), never whatever may later have the same pid.
    struct HelperGuard(Option<prim_sys::proc::Hold>);
    impl Drop for HelperGuard {
        fn drop(&mut self) {
            if let Some(h) = &self.0 {
                h.kill();
            }
        }
    }

    /// A helper the window starts outlives the window (closing or crashing it does not end a
    /// call) and ends with the session, which owns the call.
    #[test]
    fn a_helper_dies_with_the_session_not_with_the_window() {
        let (mut session, pid, _guard) = start_helper("");
        std::thread::sleep(Duration::from_millis(700));
        let with_window = prim_sys::proc::pid_alive(pid);
        let s = session.0.as_mut().unwrap();
        s.kill().unwrap();
        s.wait().unwrap();
        let after_session = wait_until(10, || !prim_sys::proc::pid_alive(pid));
        assert!(with_window, "the helper died with the window");
        assert!(after_session, "the helper outlived the session");
    }

    /// The session's pid alone is not trusted: if the pid no longer names the process that
    /// reported it (it was reused), the helper does not tie itself to a stranger and
    /// outlive nothing; it stops at once. Red against a helper that only checks the pid.
    #[test]
    fn a_helper_told_the_session_start_time_exits_when_the_pid_names_something_else() {
        let (_session, pid, _guard) = start_helper("1");
        assert!(wait_until(10, || !prim_sys::proc::pid_alive(pid)), "the helper kept running tied to a process that is not the session");
    }

    /// No start time from the session: no helper (the pid alone cannot be trusted).
    #[test]
    fn no_helper_is_started_without_the_sessions_start_time() {
        // If this ever started a helper, it must be a harmless one: these arguments run a test
        // that returns at once (with no args the whole test binary would start, and with it
        // this test again).
        let harmless: Vec<String> = ["--exact", "supervise::tests::helper_role", "--nocapture"].map(String::from).to_vec();
        let mut s = Supervised::new("t");
        assert!(s.start(&harmless, std::process::id(), None).is_err());
        assert!(s.start(&harmless, std::process::id(), Some(String::new())).is_err());
        assert!(!s.running());
    }

    /// A helper that is given a session pid but no start time exits at once instead of
    /// watching the pid alone. Red against a helper with a pid-only fallback.
    #[test]
    fn a_helper_with_a_pid_but_no_start_time_exits() {
        let session = me("supervise::tests::helper_role").env(HELPER, "session").stdout(Stdio::null()).spawn().unwrap();
        let session = Reap(Some(session));
        let helper = me("supervise::tests::helper_role")
            .env(HELPER, "helper")
            .env(prim_sys::proc::DIE_WITH_ENV, session.0.as_ref().unwrap().id().to_string())
            .env_remove(prim_sys::proc::DIE_WITH_START_ENV)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut helper = Reap(Some(helper));
        let end = Instant::now() + Duration::from_secs(10);
        let mut exited = false;
        while Instant::now() < end {
            if matches!(helper.0.as_mut().unwrap().try_wait(), Ok(Some(_))) {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(exited, "the helper kept running with a session pid it could not pin");
    }

    /// The window asks about the daemon every second or so: asking must never wait on the
    /// answer.
    #[test]
    fn the_liveness_probe_never_blocks_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("room.sock");
        let mut probe = AliveProbe::new();
        let t = Instant::now();
        probe.begin(&sock);
        assert!(probe.in_flight() || probe.poll().is_some());
        let _ = probe.poll();
        assert!(t.elapsed() < Duration::from_millis(200), "begin/poll waited {:?}", t.elapsed());
        let end = Instant::now() + Duration::from_secs(6);
        let answer = loop {
            if let Some(a) = probe.poll() {
                break a;
            }
            assert!(Instant::now() < end, "the probe never finished");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(!answer);
    }
}
