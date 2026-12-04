//! Wiring round 4 oracle (Rust half): the microphone is never live after a Mute, whoever
//! presses what, in whatever order the requests arrive, and whatever happens to the session
//! or the voice process meanwhile. Mute and Deafen never restart voice.
//!
//! Real processes: one room daemon (in this test), a real `prim session` (spawned), and the
//! real voice client it starts (tone "microphone", null output: never real devices).
//! The assertions read **voice's own report** (`VoiceStatus` from the daemon: what the
//! voice process reported, never the session's belief) and the **encoded frames** voice
//! puts on the wire (`rt.sent`, the `VoiceOut` packets the daemon accepted from the voice
//! holder). Quiet is checked **from the instant** of the acknowledgement (or the press),
//! with no settling wait: zero frames after voice acknowledged a Mute, until an accepted
//! Unmute.
//!
//! Each case names the item it covers: `hole N` is `wiring-check.md` D N, `astra N` is item
//! N of `wiring-fix3-check-astra.md`.
//!
//! How each front end talks is in `mod fe`, the only part that depends on the protocol.
//!
//! The Godot half (menu -> RoomSession -> PrimClient -> session) is
//! `client/net/voice_press_test.gd`, driven by `tools/test-voice-press.py`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prim_client::session::{SessionClient, SessionRequest, SessionStatus, VoiceState};
use prim_room::daemon::{Daemon, DaemonOpts, Start};
use prim_room::local::{Client, ReplyJson, Request};
use prim_room::rt::VoiceStatusJson;
use prim_room::transport::iroh::{IrohConfig, IrohTransport, PeerAddrs, RelaySetting};

/// The requests each front end sends, as built at the commit under test. A front end acts on
/// what it last saw (`seen`), never on anything newer. Round 4 (docs/room/VOICE-CONTROL.md):
/// every writer sends one change and the version it saw; voice decides.
mod fe {
    use super::*;

    /// CLOCK_MONOTONIC microseconds (kept so the cases read the same on every API).
    pub fn now_seq() -> u64 {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: ts is a valid out pointer.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
    }

    /// The Godot menu's Microphone switch (room_session.gd `set_mic`): the change and the
    /// mic version on screen.
    pub fn godot_mic(on: bool, seen: &VoiceState) -> SessionRequest {
        SessionRequest::SetMic { on, ver: Some(seen.mic_ver) }
    }

    /// The same press, made at `when` (delivered later): the version is what was on screen.
    pub fn godot_mic_at(on: bool, seen: &VoiceState, _when: u64) -> SessionRequest {
        godot_mic(on, seen)
    }

    /// The menu's Deafen switch: the deafen change only, never the mic.
    pub fn godot_deaf(on: bool, seen: &VoiceState) -> SessionRequest {
        SessionRequest::SetDeafen { on, ver: Some(seen.deaf_ver) }
    }

    /// `prim ui`'s Mic button: it flips the mic it shows (supervise.rs `set_mic`).
    pub fn ui_mic_click(seen: &VoiceState) -> Vec<SessionRequest> {
        vec![SessionRequest::SetMic { on: !seen.mic, ver: Some(seen.mic_ver) }]
    }

    /// `prim ctl session mic on|off` (with no VER it names the version the session shows).
    pub fn cli_mic(on: bool, seen: &VoiceState) -> SessionRequest {
        SessionRequest::SetMic { on, ver: Some(seen.mic_ver) }
    }

    /// `prim ctl session deafen on|off`.
    pub fn cli_deaf(on: bool, seen: &VoiceState) -> SessionRequest {
        SessionRequest::SetDeafen { on, ver: Some(seen.deaf_ver) }
    }

    /// A CLI Unmute and a Godot Mute made at the same instant (astra 2).
    pub fn same_instant(seen: &VoiceState) -> (SessionRequest, SessionRequest) {
        (cli_mic(true, seen), godot_mic(false, seen))
    }

    /// An Unmute from a writer that names no version.
    pub fn unmute_without_version() -> SessionRequest {
        SessionRequest::SetMic { on: true, ver: None }
    }

    /// `prim ctl voice mute|unmute VER` straight to the daemon, from what it read before.
    pub fn direct_mic(req: u64, on: bool, seen: &VoiceStatusJson) -> Request {
        Request::VoiceControl { req, mic: Some(on), deaf: None, tray_live: None, ver: Some(seen.mic_ver) }
    }

    /// The session's reply to a press is voice's acknowledgement.
    pub fn acked(_v: &VoiceState) -> bool {
        true
    }

    /// Env for a session whose relay of an Unmute is held this long (test hook).
    pub fn hold_unmute_env(ms: &'static str) -> Vec<(&'static str, &'static str)> {
        vec![("PRIM_SESSION_TEST_UNMUTE_DELAY_MS", ms)]
    }

    /// The session shows voice's first report (its versions), so a press can name one.
    pub fn has_report(v: &VoiceState) -> bool {
        v.mic_ver != 0
    }
}

struct Room {
    dir: tempfile::TempDir,
    daemon: Option<Daemon>,
    socket: PathBuf,
    session: Option<std::process::Child>,
    env: Vec<(String, String)>,
    /// Processes this test started itself (a hand-started voice, a tracker).
    others: Vec<std::process::Child>,
}

impl Room {
    async fn start(extra_env: &[(&str, &str)]) -> Room {
        let mut r = Room::daemon_only(extra_env).await;
        r.spawn_session();
        r
    }

    /// A founded room with no session yet.
    async fn daemon_only(extra_env: &[(&str, &str)]) -> Room {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("room.sock");
        let opts = DaemonOpts {
            state_dir: Some(dir.path().join("state")),
            socket: Some(socket.clone()),
            rt_socket: Some(dir.path().join("rt.sock")),
            ..Default::default()
        };
        let addrs: PeerAddrs = Arc::new(Mutex::new(Default::default()));
        let daemon = Daemon::start(opts, Start::Found { meta: b"press".to_vec() }, move |id| async move {
            let cfg = IrohConfig {
                relay: RelaySetting::Disabled,
                bind: Some("127.0.0.1:0".parse::<SocketAddr>().unwrap()),
                peer_addrs: addrs.clone(),
                dial_timeout: Duration::from_secs(5),
                ..Default::default()
            };
            let t = IrohTransport::bind(id.secret(), cfg).await.map_err(|e| anyhow::anyhow!("{e}"))?;
            addrs.lock().unwrap().insert(id.key(), t.bound_sockets());
            Ok(t)
        })
        .await
        .unwrap();
        let env = extra_env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Room { dir, daemon: Some(daemon), socket, session: None, env, others: vec![] }
    }

    fn rt_socket(&self) -> PathBuf {
        self.dir.path().join("rt.sock")
    }

    fn spawn_session(&mut self) {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_prim"));
        cmd.args(["session", "--socket"])
            .arg(&self.socket)
            .env("PRIM_BIN", env!("CARGO_BIN_EXE_prim"))
            .env("PRIM_SESSION_VOICE_TEST", "1")
            .env("XDG_STATE_HOME", self.dir.path().join("xdg-state"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        self.session = Some(cmd.spawn().unwrap());
    }

    /// The session dies (SIGKILL); voice keeps running.
    fn kill_session(&mut self) {
        if let Some(mut s) = self.session.take() {
            let _ = s.kill();
            let _ = s.wait();
        }
    }

    /// `prim voice` started by hand (not by a session): tone mic, null sink, muted, and no
    /// `--incarnation` on its command line.
    fn spawn_voice_by_hand(&mut self) {
        let c = std::process::Command::new(env!("CARGO_BIN_EXE_prim"))
            .arg("voice")
            .arg(format!("--rt-socket={}", self.rt_socket().display()))
            .args(["--capture=tone:auto", "--output=null", "--start-muted"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        self.others.push(c);
    }

    /// A tracking source holding the tracking lease (voice safety-mutes when it goes).
    fn spawn_tracker(&mut self) -> u32 {
        let c = std::process::Command::new(env!("CARGO_BIN_EXE_prim"))
            .arg("voice")
            .arg("track")
            .arg(format!("--rt-socket={}", self.rt_socket().display()))
            .args(["--yaw", "0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = c.id();
        self.others.push(c);
        pid
    }

    fn sc(&self) -> SessionClient {
        SessionClient::new(&self.socket)
    }

    /// One request on its own connection, as `PrimClient.session_request` sends each one.
    fn call(&self, r: &SessionRequest) -> SessionStatus {
        tokio::task::block_in_place(|| self.sc().call(r).unwrap_or_else(|e| panic!("{r:?}: {e}")))
    }

    /// A press whose reply is the acknowledgement (waits for it where the reply is not).
    fn press(&self, r: &SessionRequest) -> SessionStatus {
        let mut st = self.call(r);
        let end = Instant::now() + Duration::from_secs(5);
        while !fe::acked(&st.voice) {
            assert!(Instant::now() < end, "{r:?} never acknowledged: {:?}", st.voice);
            std::thread::sleep(Duration::from_millis(2));
            st = self.call(&SessionRequest::Status);
        }
        st
    }

    fn presses(&self, rs: &[SessionRequest]) {
        for r in rs {
            self.press(r);
        }
    }

    fn seen(&self) -> VoiceState {
        self.call(&SessionRequest::Status).voice
    }

    /// Voice's own report (through the daemon, which keeps what voice last reported) and
    /// the encoded frames voice has put on the wire so far.
    async fn probe(&self) -> Probe {
        let mut c = Client::connect(&self.socket).await.unwrap();
        let v = match c.call(|req| Request::VoiceStatus { req }).await.unwrap() {
            ReplyJson::Voice { voice } => voice,
            other => panic!("voice status: {other:?}"),
        };
        let sent = match c.call(|req| Request::Status { req }).await.unwrap() {
            ReplyJson::Status { status } => status.rt.map(|r| r.sent).unwrap_or(0),
            other => panic!("status: {other:?}"),
        };
        Probe {
            running: v.voice_running && v.reported,
            live: v.voice_running && v.reported && !v.muted,
            deaf: v.voice_running && v.reported && v.deaf,
            inc: v.incarnation,
            sent,
            report: v,
        }
    }

    async fn direct(&self, mk: impl FnOnce(u64) -> Request) -> ReplyJson {
        let mut c = Client::connect(&self.socket).await.unwrap();
        c.call(mk).await.unwrap()
    }

    async fn wait(&self, secs: u64, what: &str, mut f: impl FnMut(&Probe) -> bool) -> Probe {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let p = self.probe().await;
            if f(&p) {
                return p;
            }
            assert!(Instant::now() < end, "timed out waiting for {what}: {p:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// From `base` (taken at the instant that matters) for `ms`: voice never reports a live
    /// mic and puts no frame on the wire. Sampled every 10 ms, no settling allowed.
    ///
    /// The frame count is also judged at the acknowledgement itself, not only from `base`
    /// on: the daemon counts every frame it accepts while voice's last report (read off the
    /// same socket, in order) says muted (`frames_while_muted`). A frame between the ack
    /// and the first probe is counted there.
    async fn quiet_from(&self, what: &str, base: &Probe, ms: u64) {
        if let Err(e) = self.quiet_check(what, base, ms).await {
            panic!("{e}");
        }
    }

    async fn quiet_check(&self, what: &str, base: &Probe, ms: u64) -> Result<(), String> {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut n = 0;
        loop {
            let p = self.probe().await;
            n += 1;
            if p.report.frames_while_muted != 0 {
                return Err(format!(
                    "{what}: the daemon accepted frames while voice's last report said muted, sample {n}, now {p:?}"
                ));
            }
            if p.live || p.sent != base.sent {
                return Err(format!(
                    "{what}: voice went live or sent after the Mute: {} frames since, sample {n}, now {p:?}",
                    p.sent - base.sent
                ));
            }
            if Instant::now() >= end {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The session is relaying a press (it holds an Unmute for the test hook's delay).
    async fn relaying(&self, what: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !self.seen().pending {
            assert!(Instant::now() < end, "{what}: the press never reached the session");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// A live mic puts frames on the wire (so a quiet result is not vacuous).
    async fn flowing(&self, what: &str) {
        let a = self.probe().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let b = self.probe().await;
        assert!(b.live && b.sent >= a.sent + 10, "{what}: a live mic must send frames: {a:?} -> {b:?}");
    }

    async fn ready(&self) -> Probe {
        let end = Instant::now() + Duration::from_secs(30);
        while !tokio::task::block_in_place(|| self.sc().status().map(|s| s.voice.running).unwrap_or(false)) {
            assert!(Instant::now() < end, "voice never started");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let p = self.wait(20, "voice reporting", |p| p.running).await;
        assert!(!p.live, "voice must start muted: {p:?}");
        // ... and the session shows that report (what every front end reads).
        while !fe::has_report(&self.seen()) {
            assert!(Instant::now() < end, "the session never showed voice's report");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        p
    }

    async fn go_live(&self) {
        let seen = self.seen();
        self.press(&fe::cli_mic(true, &seen));
        self.wait(5, "voice reports a live mic", |p| p.live).await;
        self.flowing("go live").await;
    }

    fn voice_pid(&self) -> Option<u32> {
        tokio::task::block_in_place(|| self.sc().status().ok().and_then(|s| s.voice.pid))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let sc = self.sc();
        let vpid = sc.status().ok().and_then(|s| s.voice.pid);
        let _ = sc.call(&SessionRequest::Quit);
        std::thread::sleep(Duration::from_millis(400));
        self.kill_session();
        if let Some(p) = vpid {
            // SAFETY: SIGTERM to the voice client of the session this test started.
            unsafe { libc::kill(p as i32, libc::SIGTERM) };
            // A voice a test left stopped (SIGSTOP) must run to take the SIGTERM.
            unsafe { libc::kill(p as i32, libc::SIGCONT) };
        }
        for c in &mut self.others {
            let _ = c.kill();
            let _ = c.wait();
        }
        // The daemon goes with the test's runtime.
        drop(self.daemon.take());
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct Probe {
    running: bool,
    live: bool,
    deaf: bool,
    inc: u32,
    sent: u64,
    report: VoiceStatusJson,
}

/// The instant a Mute was acknowledged: voice must already report muted.
async fn acked_mute(r: &Room, what: &str) -> Probe {
    let p = r.probe().await;
    assert!(!p.live, "{what}: the Mute was acknowledged but voice reports a live mic: {p:?}");
    p
}

/// Same voice process, same stream: nothing was restarted.
fn same_voice(what: &str, pid0: Option<u32>, inc0: u32, r: &Room, p: &Probe) {
    assert_eq!(r.voice_pid(), pid0, "{what}: the voice process changed");
    assert_eq!(p.inc, inc0, "{what}: the voice incarnation changed");
}

/// One press on its own thread. `Ok(refused)`: the session's answer, with voice's refusal
/// bit; `Err`: the session said it could not confirm.
fn spawn_call(r: &Room, req: SessionRequest) -> std::thread::JoinHandle<Result<bool, String>> {
    let sock = r.socket.clone();
    std::thread::spawn(move || SessionClient::new(&sock).call(&req).map(|st| st.voice.refused).map_err(|e| e.to_string()))
}

/// An Unmute the test means to fail: refused by voice, or not confirmed; never applied.
fn never_applied(what: &str, t: std::thread::JoinHandle<Result<bool, String>>) {
    let r = tokio::task::block_in_place(|| t.join().unwrap());
    assert!(!matches!(r, Ok(false)), "{what}: the stale Unmute was answered as applied: {r:?}");
}

/// A Mute the test means to land: answered without a refusal.
fn accepted(what: &str, t: std::thread::JoinHandle<Result<bool, String>>) -> Result<bool, String> {
    let r = tokio::task::block_in_place(|| t.join().unwrap());
    assert!(matches!(r, Ok(false)), "{what}: the Mute was not accepted: {r:?}");
    r
}

macro_rules! rt_test {
    ($name:ident, $body:expr) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            $body.await
        }
    };
}

// ---- the cases -------------------------------------------------------------------------

// Positive control and the plain property: one Unmute, frames flow; one Mute, nothing from
// the instant of its acknowledgement.
rt_test!(control_a_mute_is_quiet_from_its_ack, async {
    let r = Room::start(&[]).await;
    let p0 = r.ready().await;
    let pid0 = r.voice_pid();
    r.go_live().await;
    let seen = r.seen();
    r.press(&fe::godot_mic(false, &seen));
    let base = acked_mute(&r, "control").await;
    r.quiet_from("control", &base, 2000).await;
    let p = r.probe().await;
    same_voice("control", pid0, p0.inc, &r, &p);
    assert!(p.report.frames > 0 && p.report.frames_while_muted == 0, "the daemon saw frames while voice said muted: {:?}", p.report);
});

// hole 2 (wiring-check D2): Unmute pressed first and Mute second, delivered in the other order.
rt_test!(hole2_two_presses_out_of_order_end_muted, async {
    let r = Room::start(&[]).await;
    r.ready().await;
    let seen = r.seen();
    let unmute = fe::godot_mic(true, &seen);
    let mute = fe::godot_mic(false, &seen);
    r.press(&mute);
    let base = acked_mute(&r, "hole 2").await;
    r.call(&unmute);
    r.quiet_from("hole 2", &base, 2500).await;
});

// hole 3 (wiring-check D3): an Unmute on its way to voice process P while P dies; Mute is
// pressed; another front end turns voice on and the session relaunches Q. Q never opens.
rt_test!(hole3_a_relaunch_during_a_retry_never_opens_the_new_voice, async {
    let r = Room::start(&fe::hold_unmute_env("1500")).await;
    let p0 = r.ready().await;
    let pid_p = r.voice_pid().expect("voice pid") as i32;
    let seen = r.seen();
    let t1 = spawn_call(&r, fe::godot_mic(true, &seen));
    r.relaying("hole 3: the Unmute is in flight").await;
    // SAFETY: killing the voice client this test's session started.
    unsafe { libc::kill(pid_p, libc::SIGKILL) };
    r.wait(5, "hole 3: P gone from the daemon", |p| !p.running).await;
    let t2 = spawn_call(&r, fe::godot_mic(false, &seen));
    let on = r.call(&SessionRequest::Voice { on: true });
    assert!(on.voice.running && on.voice.pid != Some(pid_p as u32), "no relaunch: {:?}", on.voice);
    let q = r.wait(10, "the new voice process holds the lease", |p| p.running && p.inc != p0.inc).await;
    assert!(!q.live, "Q started live: {q:?}");
    r.quiet_from("hole 3", &q, 3500).await;
    never_applied("hole 3", t1);
    let _ = tokio::task::block_in_place(|| t2.join());
});

// astra 1: `prim ui` clicks Unmute and its request is late; Godot presses Mute and voice
// acknowledges it; then the `prim ui` request arrives.
rt_test!(astra1_a_late_prim_ui_unmute_does_not_beat_a_godot_mute, async {
    let r = Room::start(&[]).await;
    r.ready().await;
    let seen = r.seen();
    let ui = fe::ui_mic_click(&seen); // shows muted: this click is an Unmute
    r.press(&fe::godot_mic(false, &seen));
    let base = acked_mute(&r, "astra 1").await;
    for q in &ui {
        r.call(q);
    }
    r.quiet_from("astra 1", &base, 2500).await;
});

// astra 1, second half: the Unmute half of a `prim ui` click lands; a Godot Mute is made;
// the rest of the `prim ui` click lands; then the Mute.
rt_test!(astra1b_the_rest_of_a_prim_ui_click_does_not_drop_a_later_mute, async {
    let r = Room::start(&[]).await;
    r.ready().await;
    let seen = r.seen();
    let ui = fe::ui_mic_click(&seen);
    r.press(&ui[0]);
    r.wait(5, "voice live from the prim ui click", |p| p.live).await;
    let seen = r.seen();
    let mute = fe::godot_mic(false, &seen);
    tokio::time::sleep(Duration::from_millis(5)).await;
    r.presses(&ui[1..]);
    r.press(&mute);
    let base = acked_mute(&r, "astra 1b").await;
    r.quiet_from("astra 1b", &base, 2500).await;
});

// astra 2: a CLI Unmute and a Godot Mute made at the same instant; the CLI one arrives first.
rt_test!(astra2_presses_made_at_the_same_instant_end_on_the_mute, async {
    let r = Room::start(&[]).await;
    r.ready().await;
    let seen = r.seen();
    let (cli_unmute, godot_mute) = fe::same_instant(&seen);
    r.press(&cli_unmute);
    r.press(&godot_mute);
    let base = acked_mute(&r, "astra 2").await;
    r.quiet_from("astra 2", &base, 2500).await;
});

// astra 3: voice is live; the session dies; Mute is pressed while it is down and delivered
// to the replacement session after it adopted the running (live) voice.
rt_test!(astra3_a_mute_pressed_while_the_session_is_down_still_mutes, async {
    let mut r = Room::start(&[]).await;
    let p0 = r.ready().await;
    let pid0 = r.voice_pid();
    r.go_live().await;
    let seen = r.seen();
    r.kill_session();
    let mute = fe::godot_mic_at(false, &seen, fe::now_seq());
    tokio::time::sleep(Duration::from_millis(50)).await;
    r.spawn_session();
    let end = Instant::now() + Duration::from_secs(10);
    while !tokio::task::block_in_place(|| r.sc().status().map(|s| s.voice.running).unwrap_or(false)) {
        assert!(Instant::now() < end, "the new session never adopted voice");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    r.press(&mute);
    let base = acked_mute(&r, "astra 3").await;
    r.quiet_from("astra 3", &base, 2500).await;
    same_voice("astra 3", pid0, p0.inc, &r, &r.probe().await);
});

// astra 4: an Unmute is on its way to the same voice process (held 1.5 s by a test hook)
// when Mute is pressed. From the instant of the Mute press the mic never opens.
rt_test!(astra4_an_unmute_in_flight_never_opens_the_mic_after_the_mute_press, async {
    let r = Room::start(&fe::hold_unmute_env("1500")).await;
    r.ready().await;
    let seen = r.seen();
    let t1 = spawn_call(&r, fe::godot_mic(true, &seen));
    r.relaying("astra 4: the Unmute is in flight").await;
    let base = r.probe().await;
    assert!(!base.live, "astra 4: live before the Mute press: {base:?}");
    let t2 = spawn_call(&r, fe::godot_mic(false, &seen));
    r.quiet_from("astra 4 (from the press)", &base, 3500).await;
    never_applied("astra 4", t1);
    accepted("astra 4", t2);
});

// astra 5: voice P was started by something else (no --incarnation); the session adopted it.
// An Unmute for P is in flight when P dies, Mute is pressed, and Q is relaunched.
rt_test!(astra5_an_unmute_for_an_adopted_process_never_reaches_its_successor, async {
    let mut r = Room::daemon_only(&fe::hold_unmute_env("1500")).await;
    r.spawn_voice_by_hand();
    r.wait(20, "hand-started voice reporting", |p| p.running).await;
    r.spawn_session();
    let p0 = r.ready().await;
    let pid_p = r.voice_pid().expect("adopted voice pid") as i32;
    let seen = r.seen();
    let t1 = spawn_call(&r, fe::godot_mic(true, &seen));
    r.relaying("astra 5: the Unmute is in flight").await;
    // Kill P and reap it (this test is its parent: an unreaped P would stay a zombie that
    // the session's liveness check still counts as running).
    let p = r.others.iter_mut().find(|c| c.id() as i32 == pid_p).expect("hand-started voice");
    let _ = p.kill();
    let _ = p.wait();
    r.wait(5, "astra 5: P gone from the daemon", |p| !p.running).await;
    let t2 = spawn_call(&r, fe::godot_mic(false, &seen));
    let end = Instant::now() + Duration::from_secs(5);
    let on = loop {
        let on = r.call(&SessionRequest::Voice { on: true });
        if (on.voice.running && on.voice.pid != Some(pid_p as u32)) || Instant::now() > end {
            break on;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(on.voice.running && on.voice.pid != Some(pid_p as u32), "no relaunch: {:?}", on.voice);
    let q = r.wait(10, "the new voice process holds the lease", |p| p.running && p.inc != p0.inc).await;
    assert!(!q.live, "Q started live: {q:?}");
    r.quiet_from("astra 5", &q, 3500).await;
    never_applied("astra 5", t1);
    let _ = tokio::task::block_in_place(|| t2.join());
});

// astra 6: `prim ctl voice unmute`, built from what it read before, arrives after a Godot
// Mute was acknowledged.
rt_test!(astra6_a_late_direct_unmute_does_not_open_the_mic, async {
    let r = Room::start(&[]).await;
    r.ready().await;
    let before = r.probe().await.report;
    let seen = r.seen();
    r.press(&fe::godot_mic(false, &seen));
    let base = acked_mute(&r, "astra 6").await;
    let reply = r.direct(|req| fe::direct_mic(req, true, &before)).await;
    eprintln!("astra 6: direct unmute answered {reply:?}");
    r.quiet_from("astra 6", &base, 2500).await;
});

// astra 6, reverse: a direct Mute is never undone by the session.
rt_test!(astra6b_a_direct_mute_is_not_undone, async {
    let r = Room::start(&[]).await;
    r.ready().await;
    r.go_live().await;
    let now = r.probe().await.report;
    let reply = r.direct(|req| fe::direct_mic(req, false, &now)).await;
    assert!(matches!(reply, ReplyJson::Voice { .. }), "direct mute: {reply:?}");
    let base = acked_mute(&r, "astra 6b").await;
    r.quiet_from("astra 6b", &base, 2500).await;
});

// astra 7: voice live from the menu; the CLI mutes; the menu (not yet refreshed) deafens.
rt_test!(astra7_deafen_never_reopens_a_muted_mic, async {
    let r = Room::start(&[]).await;
    let p0 = r.ready().await;
    let pid0 = r.voice_pid();
    let seen = r.seen();
    r.press(&fe::godot_mic(true, &seen));
    r.wait(5, "live from the menu", |p| p.live).await;
    let godot_seen = r.seen();
    r.press(&fe::cli_mic(false, &r.seen()));
    let base = acked_mute(&r, "astra 7").await;
    r.call(&fe::godot_deaf(true, &godot_seen));
    r.wait(5, "voice reports deaf", |p| p.deaf).await;
    r.quiet_from("astra 7", &base, 2500).await;
    same_voice("astra 7", pid0, p0.inc, &r, &r.probe().await);
});

// astra 7, safety variant: the tracker goes, voice mutes itself; a deafen-only request
// arrives right after. Then (liveness) an Unmute made from what is now on screen works.
rt_test!(astra7b_deafen_right_after_a_safety_mute_keeps_the_mic_muted, async {
    let mut r = Room::start(&[]).await;
    r.ready().await;
    let tracker = r.spawn_tracker();
    r.wait(10, "tracking lease held", |p| p.report.tracking_held).await;
    r.go_live().await;
    // SAFETY: the tracker this test started.
    unsafe { libc::kill(tracker as i32, libc::SIGKILL) };
    let base = r.wait(5, "voice's safety mute", |p| !p.live).await;
    r.call(&fe::cli_deaf(true, &r.seen()));
    r.quiet_from("astra 7b", &base, 2500).await;
    // What is now on screen: the session shows the safety mute (its once-a-second read).
    let end = Instant::now() + Duration::from_secs(5);
    while r.seen().mic {
        assert!(Instant::now() < end, "the session never showed the safety mute");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let seen = r.seen();
    r.call(&fe::godot_mic(true, &seen));
    r.wait(5, "an Unmute after the safety mute goes live", |p| p.live).await;
});

// Link loss (outside check, item A): voice is live and loses its link to the daemon (here
// it stalls past its lease, as on a suspend); Mute is pressed during the gap and the session
// gives up after its retry window. When voice comes back it must be muted and say so.
rt_test!(a_mute_pressed_while_voice_has_no_link_holds_when_voice_comes_back, async {
    let r = Room::start(&[]).await;
    let p0 = r.ready().await;
    let pid0 = r.voice_pid();
    r.go_live().await;
    let vpid = pid0.expect("voice pid") as i32;
    // SAFETY: stopping the voice client of the session this test started (Drop resumes it).
    unsafe { libc::kill(vpid, libc::SIGSTOP) };
    r.wait(10, "the daemon drops voice's lease", |p| !p.running).await;
    // Past the daemon's reconnect grace (4 s of `voice_reconnecting`, which the session
    // reports as "press again"): from here a Mute is answered `voice_not_running`, the
    // session retries it for 5 s and then accepts it as "nothing is sending". (Probed with
    // a direct Mute: one more lost Mute.)
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let now = r.probe().await.report;
        match r.direct(|req| fe::direct_mic(req, false, &now)).await {
            ReplyJson::Error { code } if code == "voice_not_running" => break,
            other => assert!(Instant::now() < end, "never voice_not_running: {other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let seen = r.seen();
    let t = spawn_call(&r, fe::godot_mic(false, &seen));
    accepted("link loss: the Mute during the gap (nothing is sending)", t);
    let base = r.probe().await;
    // SAFETY: as above.
    unsafe { libc::kill(vpid, libc::SIGCONT) };
    let back = r.wait(10, "voice back on the link", |p| p.running).await;
    assert!(!back.live, "voice came back live after a Mute was accepted: {back:?}");
    r.quiet_from("link loss", &base, 2500).await;
    let end = Instant::now() + Duration::from_secs(5);
    while r.seen().mic {
        assert!(Instant::now() < end, "the session never showed the mute: {:?}", r.seen());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    same_voice("link loss", pid0, p0.inc, &r, &r.probe().await);
});

// Outside check, item B: a refused Unmute from `prim ctl` is a failure the shell can see,
// and it prints what voice is doing now.
rt_test!(a_refused_ctl_unmute_exits_non_zero_and_shows_the_state, async {
    let r = Room::start(&[]).await;
    let base = r.ready().await;
    let sock = format!("--socket={}", r.socket.display());
    for args in [vec!["voice", "unmute", "1"], vec!["session", "mic", "on", "1"]] {
        let o = tokio::task::block_in_place(|| {
            std::process::Command::new(env!("CARGO_BIN_EXE_prim"))
                .arg("ctl")
                .arg(&sock)
                .args(&args)
                .output()
                .unwrap()
        });
        let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(!o.status.success(), "prim ctl {args:?}: a refused Unmute exited 0: {out}");
        assert!(out.contains("refused") && out.contains("muted"), "prim ctl {args:?}: say it was refused and show the state: {out}");
    }
    r.quiet_from("refused ctl unmute", &base, 500).await;
});

// The quiet check itself (re-check of a30e641): a voice built to put one frame on the wire
// right after it acknowledges a Mute (test fault). The frame can land before the test's
// first probe, inside the `sent` baseline, so only the daemon's muted-frame counter, read
// live and ordered after the ack, can see it. The check must fail.
rt_test!(the_quiet_check_catches_one_frame_right_after_the_ack, async {
    let r = Room::start(&[("PRIM_VOICE_TEST_FRAME_AFTER_MUTE_ACK", "1")]).await;
    r.ready().await;
    r.go_live().await;
    let seen = r.seen();
    r.press(&fe::godot_mic(false, &seen));
    let base = acked_mute(&r, "fault").await;
    let got = r.quiet_check("fault", &base, 1000).await;
    assert!(got.is_err(), "the quiet check missed a frame sent right after the Mute's ack: {:?}", r.probe().await);
    eprintln!("the quiet check caught it: {}", got.unwrap_err());
});

// The unsequenced path (old SetMic) cannot open the mic: an Unmute needs what the sender saw.
rt_test!(an_unmute_without_a_version_is_refused, async {
    let r = Room::start(&[]).await;
    let base = r.ready().await;
    let st = r.call(&fe::unmute_without_version());
    assert!(st.voice.refused && !st.voice.mic, "an unversioned Unmute must be refused: {:?}", st.voice);
    r.quiet_from("unversioned unmute", &base, 2000).await;
});

// Deafen orderings: an Undeafen made before a Deafen and delivered after it is refused.
rt_test!(a_stale_undeafen_is_refused_and_deafen_never_touches_the_mic, async {
    let r = Room::start(&[]).await;
    let p0 = r.ready().await;
    let pid0 = r.voice_pid();
    r.press(&fe::cli_deaf(true, &r.seen()));
    r.wait(5, "deaf", |p| p.deaf).await;
    let seen = r.seen();
    let undeafen = fe::godot_deaf(false, &seen);
    let deafen = fe::godot_deaf(true, &seen);
    r.press(&deafen);
    r.call(&undeafen);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = r.probe().await;
    assert!(p.deaf && !p.live, "the stale Undeafen must not land, nor open the mic: {p:?}");
    same_voice("deafen", pid0, p0.inc, &r, &p);
});

// Many writers, many presses: the voice process and its stream never change.
rt_test!(mute_and_deafen_from_every_writer_never_restart_voice, async {
    let r = Room::start(&[]).await;
    let p0 = r.ready().await;
    let pid0 = r.voice_pid();
    for i in 0..6 {
        let s = r.seen();
        r.call(&fe::godot_mic(i % 2 == 0, &s));
        let s = r.seen();
        r.call(&fe::cli_deaf(i % 2 == 0, &s));
        let s = r.seen();
        for q in fe::ui_mic_click(&s) {
            r.call(&q);
        }
        let now = r.probe().await.report;
        let _ = r.direct(|req| fe::direct_mic(req, false, &now)).await;
    }
    let s = r.seen();
    r.press(&fe::godot_mic(false, &s));
    let p = acked_mute(&r, "many writers").await;
    same_voice("many writers", pid0, p0.inc, &r, &p);
    let st = r.call(&SessionRequest::Status);
    assert_eq!(st.voice.starts, 1, "one start only: {:?}", st.voice);
});
