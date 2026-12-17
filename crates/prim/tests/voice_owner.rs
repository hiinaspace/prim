//! One owner for voice state: a real `prim session` running the real `prim voice` (a tone
//! "microphone" and a null output, never real devices), checked from the outside.
//!
//! What S judges by: when I mute or deafen it sticks and the menu shows what the voice
//! process is really doing; if voice is not answering the menu says so; a voice process that
//! restarts for any reason never comes back transmitting when I had muted.
//!
//! Each test starts its own session in its own directory, so they run side by side.

// Linux-only for now: these drive unix sockets, signals and /proc (Windows round W2).
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use prim_client::session::{SessionClient, SessionRequest, SessionStatus};

const PRIM: &str = env!("CARGO_BIN_EXE_prim");

struct Rig {
    dir: tempfile::TempDir,
    sock: PathBuf,
    session: Child,
    fail_once: PathBuf,
    extra: Vec<Child>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        // Only what this test started: the intruders, then the session (which stops its voice
        // and its room daemon).
        for c in &mut self.extra {
            let _ = c.kill();
            let _ = c.wait();
        }
        if matches!(self.session.try_wait(), Ok(None)) {
            // A test that froze the session must not leave it frozen for the quit.
            signal(self.session.id(), libc::SIGCONT);
        }
        let _ = self.client().call(&SessionRequest::Quit);
        for _ in 0..50 {
            if matches!(self.session.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.session.kill();
        let _ = self.session.wait();
    }
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn wait_for<T>(secs: u64, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() {
            return v;
        }
        if Instant::now() > end {
            panic!("timed out after {secs} s: {what}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn pid_dead(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        // "pid (name) S ...": a zombie nobody has reaped yet is dead too.
        Ok(s) => s.rsplit(')').next().is_some_and(|t| t.trim_start().starts_with('Z')),
    }
}

fn signal(pid: u32, sig: i32) {
    // SAFETY: signalling a process this test started (the session or its voice client).
    unsafe { libc::kill(pid as i32, sig) };
}

impl Rig {
    /// A session with a one-person room and voice wanted. `PRIM_BIN` is a wrapper that
    /// fails the next `prim voice` start when the `fail_once` file exists.
    fn start() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let wrapper = root.join("bin/prim");
        std::fs::write(
            &wrapper,
            "#!/bin/sh\nif [ \"$1\" = voice ] && [ -e \"$PRIM_TEST_FAIL_VOICE\" ]; then\n  rm -f \"$PRIM_TEST_FAIL_VOICE\"\n  echo 'prim voice: opening the output stream (test fault)' >&2\n  exit 1\nfi\nexec \"$PRIM_TEST_REAL\" \"$@\"\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let sock = root.join("run/room.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        let fail_once = root.join("fail-voice-once");
        let session = Command::new(PRIM)
            .args(["session", "--socket"])
            .arg(&sock)
            .env("PRIM_BIN", &wrapper)
            .env("PRIM_TEST_REAL", PRIM)
            .env("PRIM_TEST_FAIL_VOICE", &fail_once)
            .env("PRIM_SESSION_VOICE_TEST", "1")
            .env("XDG_STATE_HOME", root.join("state"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let rig = Rig {
            dir,
            sock,
            session,
            fail_once,
            extra: vec![],
        };
        wait_for(15, "the session answers", || rig.client().status().ok());
        let port = free_port();
        let args = vec![
            "--relay=none".to_string(),
            format!("--bind=127.0.0.1:{port}"),
            format!("--state-dir={}", rig.dir.path().join("room-state").display()),
        ];
        let st = rig
            .client()
            .call(&SessionRequest::Create {
                name: "voice-owner".into(),
                args,
            })
            .expect("a room is created");
        assert_eq!(st.room, "up");
        rig.client().call(&SessionRequest::Voice { on: true }).unwrap();
        rig.wait_voice_up();
        rig
    }

    fn client(&self) -> SessionClient {
        let mut c = SessionClient::new(&self.sock);
        c.timeout = Duration::from_secs(8);
        c
    }

    fn status(&self) -> SessionStatus {
        self.client().status().expect("session status")
    }

    fn call(&self, r: SessionRequest) -> SessionStatus {
        self.client().call(&r).expect("session call")
    }

    fn voice_pid(&self) -> Option<u32> {
        let v = self.status().voice;
        if v.running {
            v.pid
        } else {
            None
        }
    }

    /// The session says voice runs and its audio is open.
    fn wait_voice_up(&self) -> u32 {
        wait_for(30, "voice is running with its audio open", || {
            let v = self.client().status().ok()?.voice;
            (v.running && v.audio_open && v.state == "running").then_some(v.pid?)
        })
    }

    /// A voice process other than `old` that the session reports open.
    fn wait_replacement(&self, old: u32, secs: u64) -> u32 {
        wait_for(secs, "a replacement voice process, audio open", || {
            let v = self.client().status().ok()?.voice;
            let p = v.pid?;
            (v.running && p != old && v.audio_open).then_some(p)
        })
    }

    /// `prim ctl voice ARGS`: the daemon's (or, with a session, the session's) answer.
    fn ctl_voice(&self, op: &str) -> Option<serde_json::Value> {
        let out = Command::new(PRIM)
            .args(["ctl", "--socket"])
            .arg(&self.sock)
            .args(["voice", op])
            .env("XDG_STATE_HOME", self.dir.path().join("state"))
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        serde_json::from_slice(&out.stdout).ok()
    }

    /// What the voice process itself says (through the daemon).
    fn owner(&self) -> Option<serde_json::Value> {
        self.ctl_voice("status")
    }

    /// Wait until the voice process reports the mic live (`live`) or muted.
    fn wait_owner_mic(&self, live: bool) {
        wait_for(15, "the voice process reports the microphone as asked", || {
            let v = self.owner()?;
            (v["voice_running"] == true && v["reported"] == true && (v["muted"] == false) == live).then_some(())
        });
    }

    fn wait_owner_deaf(&self, deaf: bool) {
        wait_for(15, "the voice process reports deafen as asked", || {
            let v = self.owner()?;
            (v["voice_running"] == true && v["reported"] == true && (v["deaf"] == true) == deaf).then_some(())
        });
    }

    /// For `secs`, every answer from the voice process that says "running and reported"
    /// must satisfy `ok`. Returns how many answers were looked at.
    fn watch_owner(&self, secs: u64, mut ok: impl FnMut(&serde_json::Value) -> bool, what: &str) -> usize {
        let end = Instant::now() + Duration::from_secs(secs);
        let mut seen = 0;
        while Instant::now() < end {
            if let Some(v) = self.owner() {
                if v["voice_running"] == true && v["reported"] == true {
                    seen += 1;
                    assert!(ok(&v), "{what}: {v}");
                }
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        seen
    }
}

/// A person muted (menu or `prim ctl voice mute`), then the voice process was replaced:
/// the replacement must never be live.
fn replacement_stays_muted(rig: &Rig, new: u32) {
    let seen = rig.watch_owner(3, |v| v["muted"] == true && v["mic"] == false, "the replacement transmits after the mute");
    assert!(seen > 3, "the replacement never answered ({seen}), pid {new}");
}

fn mic_on_then(rig: &Rig, mute: impl FnOnce(&Rig)) {
    let st = rig.call(SessionRequest::SetMic { on: true });
    assert!(st.voice.mic, "the menu path turned the microphone on");
    rig.wait_owner_mic(true);
    mute(rig);
    rig.wait_owner_mic(false);
}

#[test]
fn a_mute_from_ctl_survives_a_crash_of_voice() {
    let rig = Rig::start();
    mic_on_then(&rig, |r| assert!(r.ctl_voice("mute").is_some()));
    let old = rig.voice_pid().unwrap();
    signal(old, libc::SIGKILL);
    let new = rig.wait_replacement(old, 40);
    replacement_stays_muted(&rig, new);
    assert!(!rig.status().voice.mic, "the menu shows muted");
}

#[test]
fn a_mute_from_the_menu_survives_a_crash_of_voice() {
    let rig = Rig::start();
    mic_on_then(&rig, |r| {
        r.call(SessionRequest::SetMic { on: false });
    });
    let old = rig.voice_pid().unwrap();
    signal(old, libc::SIGKILL);
    let new = rig.wait_replacement(old, 40);
    replacement_stays_muted(&rig, new);
}

#[test]
fn a_deafen_from_ctl_survives_a_crash_of_voice() {
    let rig = Rig::start();
    assert!(rig.ctl_voice("deafen").is_some());
    rig.wait_owner_deaf(true);
    let old = rig.voice_pid().unwrap();
    signal(old, libc::SIGKILL);
    let new = rig.wait_replacement(old, 40);
    let seen = rig.watch_owner(3, |v| v["deaf"] == true, "the replacement hears after the deafen");
    assert!(seen > 3, "the replacement never answered, pid {new}");
    assert!(rig.status().voice.deaf, "the menu shows deafened");
}

#[test]
fn a_mute_survives_losing_the_lease_to_another_program() {
    let mut rig = Rig::start();
    mic_on_then(&rig, |r| assert!(r.ctl_voice("mute").is_some()));
    let old = rig.voice_pid().unwrap();
    // Another voice client takes the lease: ours is revoked and exits.
    let rt = rig.sock.with_file_name("rt.sock");
    let intruder = Command::new(PRIM)
        .args(["voice", "--takeover", "--capture=none", "--output=null"])
        .arg(format!("--rt-socket={}", rt.display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    rig.extra.push(intruder);
    let new = rig.wait_replacement(old, 40);
    replacement_stays_muted(&rig, new);
}

#[test]
fn a_mute_survives_the_retry_after_a_failed_start() {
    let rig = Rig::start();
    mic_on_then(&rig, |r| assert!(r.ctl_voice("mute").is_some()));
    let old = rig.voice_pid().unwrap();
    // The next start fails (devices would not open); the session starts voice again later.
    std::fs::write(&rig.fail_once, b"").unwrap();
    signal(old, libc::SIGKILL);
    let new = rig.wait_replacement(old, 60);
    assert!(!rig.fail_once.exists(), "the failing start did happen");
    replacement_stays_muted(&rig, new);
}

#[test]
fn a_frozen_voice_process_is_reported_unavailable_within_two_seconds_and_recovers() {
    let rig = Rig::start();
    let pid = rig.voice_pid().unwrap();
    assert!(rig.status().voice.audio_open);
    signal(pid, libc::SIGSTOP);
    let t0 = Instant::now();
    let mut gone = None;
    while t0.elapsed() < Duration::from_secs(6) {
        let v = rig.status().voice;
        if !v.audio_open {
            gone = Some((t0.elapsed(), v));
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (after, v) = match gone {
        Some(g) => g,
        None => {
            signal(pid, libc::SIGCONT);
            panic!("a frozen voice process still reads as audio open after 6 s (a stale report)");
        }
    };
    assert!(after < Duration::from_millis(2600), "took {after:?} to say voice is off");
    assert!(!v.audio_error.is_empty(), "the menu needs a reason: {v:?}");
    // The toggles' own state never claims the frozen process is fine.
    signal(pid, libc::SIGCONT);
    wait_for(15, "the same process answers again", || {
        let v = rig.client().status().ok()?.voice;
        (v.audio_open && v.pid == Some(pid) && v.running).then_some(())
    });
}

#[test]
fn voice_mutes_itself_when_its_controller_goes_quiet_and_the_menu_follows() {
    let rig = Rig::start();
    rig.call(SessionRequest::SetMic { on: true });
    rig.wait_owner_mic(true);
    let session = rig.session.id();
    signal(session, libc::SIGSTOP);
    wait_for(10, "voice mutes itself with its controller frozen", || {
        let v = rig.owner()?;
        (v["voice_running"] == true && v["muted"] == true).then_some(())
    });
    signal(session, libc::SIGCONT);
    // Once the session is back it shows what voice does (muted), it does not unmute it.
    wait_for(15, "the menu follows the owner", || {
        let v = rig.client().status().ok()?.voice;
        (!v.mic && v.audio_open).then_some(())
    });
    let seen = rig.watch_owner(2, |v| v["muted"] == true, "the session unmuted a voice process that muted itself");
    assert!(seen > 2);
}

#[test]
fn voice_does_not_outlive_its_session() {
    let mut rig = Rig::start();
    let voice = rig.voice_pid().unwrap();
    signal(rig.session.id(), libc::SIGKILL);
    let _ = rig.session.wait();
    let died = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        pid_dead(voice)
    });
    // This test killed the session, so it also has to stop what the session left behind.
    if !died {
        signal(voice, libc::SIGKILL);
    }
    let _ = Command::new(PRIM)
        .args(["ctl", "--socket"])
        .arg(&rig.sock)
        .arg("shutdown")
        .output();
    assert!(died, "the voice process {voice} outlived its session");
}

/// The session is the app root: the room daemon it started is its child and ends with it,
/// even when the session is killed without a chance to clean up. (A daemon that outlived
/// its session used to be adopted by the next one; that no longer exists.)
#[test]
fn the_room_daemon_does_not_outlive_its_session() {
    let mut rig = Rig::start();
    let daemon = rig.status().room_pid.expect("the session reports the daemon it started");
    assert!(!pid_dead(daemon));
    signal(rig.session.id(), libc::SIGKILL);
    let _ = rig.session.wait();
    let died = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        pid_dead(daemon)
    });
    if !died {
        signal(daemon, libc::SIGKILL); // this test started it
    }
    assert!(died, "the room daemon {daemon} outlived its session");
}

/// A daemon the session did not start (run by hand, or left by an older build) is nobody's
/// to adopt or stop: the session reports no room, refuses to start one over it, and a quit
/// leaves the daemon running.
/// A helper process that ends when the test does, however it ends (an assertion unwinding
/// included): killed and waited for the moment it exists.
pub struct Reaped(pub std::process::Child);
impl std::ops::Deref for Reaped {
    type Target = std::process::Child;
    fn deref(&self) -> &std::process::Child {
        &self.0
    }
}
impl std::ops::DerefMut for Reaped {
    fn deref_mut(&mut self) -> &mut std::process::Child {
        &mut self.0
    }
}
impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_session_does_not_adopt_or_stop_a_daemon_it_did_not_start() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let mut daemon = Command::new(PRIM)
        .args(["room", "found", "--relay=none"])
        .arg(format!("--bind=127.0.0.1:{}", free_port()))
        .arg(format!("--socket={}", sock.display()))
        .arg(format!("--state-dir={}", dir.path().join("room-state").display()))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Reaped)
        .unwrap();
    wait_for(15, "the by-hand daemon answers", || prim_sys::ipc::alive(&sock).then_some(()));
    let mut session = Command::new(PRIM)
        .args(["session", "--socket"])
        .arg(&sock)
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Reaped)
        .unwrap();
    let mut sc = SessionClient::new(&sock);
    sc.timeout = Duration::from_secs(8);
    let st = wait_for(15, "the session answers", || sc.status().ok());
    assert_eq!(st.room, "none", "the session adopted a daemon it did not start");
    assert_eq!(st.room_pid, None);
    let e = sc
        .call(&SessionRequest::Create { name: "x".into(), args: vec![] })
        .expect_err("a room was started over a daemon the session does not own");
    assert!(e.to_string().contains("did not start"), "{e}");
    // Leave and cancel are about the session's own daemon: they must not touch this one.
    let _ = sc.call(&SessionRequest::Leave);
    let _ = sc.call(&SessionRequest::Cancel);
    let _ = sc.call(&SessionRequest::Quit);
    let _ = session.wait();
    std::thread::sleep(Duration::from_millis(500));
    let still = prim_sys::ipc::alive(&sock) && matches!(daemon.try_wait(), Ok(None));
    let _ = daemon.kill();
    let _ = daemon.wait();
    assert!(still, "the session stopped a daemon it did not start");
}

// ---- round 4: what a click does when voice cannot answer ----------------------------------

/// The microphone is live, then the voice process is frozen.
fn live_then_frozen(rig: &Rig) -> u32 {
    rig.call(SessionRequest::SetMic { on: true });
    rig.wait_owner_mic(true);
    let pid = rig.voice_pid().unwrap();
    signal(pid, libc::SIGSTOP);
    pid
}

fn wait_session_muted(rig: &Rig, secs: u64) {
    wait_for(secs, "the session shows the microphone off", || {
        let v = rig.client().status().ok()?.voice;
        (!v.mic).then_some(())
    });
}

#[test]
fn an_unmute_that_voice_never_confirmed_is_dropped_and_does_not_fire_later() {
    let rig = Rig::start();
    let pid = rig.voice_pid().unwrap();
    signal(pid, libc::SIGSTOP);
    // The click: voice cannot confirm, so the reply says the microphone is not on.
    let st = rig.call(SessionRequest::SetMic { on: true });
    assert!(!st.voice.mic, "an unconfirmed unmute must not read as on: {:?}", st.voice);
    std::thread::sleep(Duration::from_secs(3));
    signal(pid, libc::SIGCONT);
    // Voice is back: it must stay muted, and so must the session's idea of it.
    std::thread::sleep(Duration::from_millis(1500));
    let seen = rig.watch_owner(3, |v| v["muted"] == true, "the unconfirmed unmute fired after voice came back");
    assert!(seen > 2, "voice never answered ({seen})");
    assert!(!rig.status().voice.mic, "the menu shows the unmute that never happened");
}

#[test]
fn a_live_voice_frozen_shows_unknown_not_off_and_a_mute_click_sticks() {
    let rig = Rig::start();
    let pid = live_then_frozen(&rig);
    std::thread::sleep(Duration::from_millis(2200));
    let v = rig.status().voice;
    assert!(!v.audio_open && !v.audio_error.is_empty(), "the menu needs the reason: {v:?}");
    assert!(v.mic, "a live microphone must not read as a confident off while voice is silent: {v:?}");
    // Mute during the freeze: the session latches it at once, no confirmation needed.
    let st = rig.call(SessionRequest::SetMic { on: false });
    assert!(!st.voice.mic, "a mute click shows muted at once: {:?}", st.voice);
    signal(pid, libc::SIGCONT);
    rig.wait_owner_mic(false);
    let seen = rig.watch_owner(3, |v| v["muted"] == true, "voice came back live after the mute click");
    assert!(seen > 2);
    assert!(!rig.status().voice.mic);
}

#[test]
fn a_live_voice_frozen_for_five_seconds_comes_back_muted_without_any_click() {
    let rig = Rig::start();
    let pid = live_then_frozen(&rig);
    std::thread::sleep(Duration::from_secs(5));
    signal(pid, libc::SIGCONT);
    wait_for(3, "voice muted itself on resuming past its controller deadline", || {
        let v = rig.owner()?;
        (v["voice_running"] == true && v["muted"] == true).then_some(())
    });
    let seen = rig.watch_owner(3, |v| v["muted"] == true, "voice went live again after its deadline mute");
    assert!(seen > 2);
    wait_session_muted(&rig, 5);
}
