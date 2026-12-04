//! Wiring fix 3 oracle (Rust half): the person's last press is what voice does, whatever
//! order the requests reach `prim session` in and whatever happens to the voice process
//! meanwhile.
//!
//! Real processes: one room daemon (in this test), a real `prim session` (spawned), and the
//! real voice client it starts (tone "microphone", null output: never real devices).
//! The assertions read **voice's own report** (`VoiceStatus` from the daemon: what the
//! voice process reported, never the session's belief) and the **encoded frames** voice
//! puts on the wire (`rt.sent`, the `VoiceOut` packets the daemon accepted from the voice
//! holder; a muted voice client encodes nothing).
//!
//! The Godot half (menu -> RoomSession -> PrimClient -> session) is
//! `client/net/voice_press_test.gd`, driven by `tools/test-voice-press.py`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prim_client::session::{SessionClient, SessionRequest, SessionStatus};
use prim_room::daemon::{Daemon, DaemonOpts, Start};
use prim_room::local::{Client, ReplyJson, Request};
use prim_room::transport::iroh::{IrohConfig, IrohTransport, PeerAddrs, RelaySetting};

/// What a front end sends for one press, given the whole desired state after it and the
/// sequence the press was given where it happened (as `room_session.gd` sends it through
/// `PrimClient.session_request("set_voice", ...)`).
fn press(mic: bool, deaf: bool, seq: u64) -> SessionRequest {
    SessionRequest::SetVoice { mic: Some(mic), deaf: Some(deaf), seq: Some(seq) }
}

/// CLOCK_MONOTONIC microseconds: where a press happens, this is its sequence.
fn now_seq() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is a valid out pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
}

struct Room {
    _dir: tempfile::TempDir,
    daemon: Option<Daemon>,
    socket: PathBuf,
    session: std::process::Child,
}

impl Room {
    /// A founded room with a `prim session` attached to it (voice starts muted).
    async fn start(extra_env: &[(&str, &str)]) -> Room {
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
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_prim"));
        cmd.args(["session", "--socket"])
            .arg(&socket)
            .env("PRIM_BIN", env!("CARGO_BIN_EXE_prim"))
            .env("PRIM_SESSION_VOICE_TEST", "1")
            .env("XDG_STATE_HOME", dir.path().join("xdg-state"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let session = cmd.spawn().unwrap();
        Room { _dir: dir, daemon: Some(daemon), socket, session }
    }

    fn sc(&self) -> SessionClient {
        SessionClient::new(&self.socket)
    }

    /// One request on its own connection, as `PrimClient.session_request` sends each one.
    fn call(&self, r: &SessionRequest) -> SessionStatus {
        self.sc().call(r).unwrap_or_else(|e| panic!("{r:?}: {e}"))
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
        Probe { running: v.voice_running && v.reported, live: v.voice_running && v.reported && !v.muted, inc: v.incarnation, sent }
    }

    async fn wait(&self, secs: u64, what: &str, mut f: impl FnMut(&Probe) -> bool) -> Probe {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let p = self.probe().await;
            if f(&p) {
                return p;
            }
            assert!(Instant::now() < end, "timed out waiting for {what}: {p:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Sample voice for `ms`: was its report ever live, and how many frames went out.
    async fn watch(&self, ms: u64) -> Watch {
        let first = self.probe().await;
        let end = Instant::now() + Duration::from_millis(ms);
        let mut live = 0;
        let mut last = first;
        while Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(50)).await;
            last = self.probe().await;
            live += last.live as u32;
        }
        Watch { live_samples: live + first.live as u32, frames: last.sent - first.sent }
    }

    async fn ready(&self) -> Probe {
        let end = Instant::now() + Duration::from_secs(30);
        while !self.sc().status().map(|s| s.voice.running).unwrap_or(false) {
            assert!(Instant::now() < end, "voice never started");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.wait(20, "voice reporting", |p| p.running).await
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let sc = self.sc();
        let vpid = sc.status().ok().and_then(|s| s.voice.pid);
        let _ = sc.call(&SessionRequest::Quit);
        std::thread::sleep(Duration::from_millis(400));
        let _ = self.session.kill();
        let _ = self.session.wait();
        if let Some(p) = vpid {
            // SAFETY: SIGTERM to the voice client of the session this test started.
            unsafe { libc::kill(p as i32, libc::SIGTERM) };
        }
        // The daemon goes with the test's runtime.
        drop(self.daemon.take());
    }
}

#[derive(Debug, Clone, Copy)]
struct Probe {
    running: bool,
    live: bool,
    inc: u32,
    sent: u64,
}

#[derive(Debug)]
struct Watch {
    live_samples: u32,
    frames: u64,
}

/// A muted voice client may still emit the tail of its fade and an end marker.
const MUTED_FRAMES: u64 = 3;

/// The oracle can see a live mic (so "muted" passes below are not vacuous): one press, the
/// report goes live and frames flow; one more, it goes quiet.
async fn positive_control(r: &Room) {
    tokio::task::block_in_place(|| r.call(&press(true, false, now_seq())));
    r.wait(5, "voice reports a live mic", |p| p.live).await;
    let w = r.watch(1000).await;
    assert!(w.frames >= 20, "a live tone mic must put frames on the wire: {w:?}");
    tokio::task::block_in_place(|| r.call(&press(false, false, now_seq())));
    r.wait(5, "voice reports muted", |p| p.running && !p.live).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let w = r.watch(1000).await;
    assert!(w.live_samples == 0 && w.frames <= MUTED_FRAMES, "muted voice sends nothing: {w:?}");
}

/// Hole 2 (wiring-check D2): Godot sends every request on its own thread and connection, so
/// two presses can reach the session in the opposite order. Here they do, deterministically:
/// Unmute is pressed first and Mute second, and Mute is delivered (and answered) first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_presses_delivered_out_of_order_end_on_the_last_press() {
    let r = Room::start(&[]).await;
    r.ready().await;
    positive_control(&r).await;
    let s = now_seq();
    let unmute = press(true, false, s);
    let mute = press(false, false, s + 1);
    tokio::task::block_in_place(|| {
        r.call(&mute);
        r.call(&unmute);
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let w = r.watch(2000).await;
    assert!(
        w.live_samples == 0 && w.frames <= MUTED_FRAMES,
        "the last press was Mute, but voice went live: {w:?} (voice now {:?})",
        r.probe().await
    );
}

/// Hole 3 (wiring-check D3): a send planned for voice process P is still on its way when P
/// dies; the person presses Mute; another front end turns voice on, which relaunches Q. Q
/// must never receive P's unmute: it starts muted and stays muted, by its own report and
/// on the wire. The session holds each planned send for 1.5 s (test hook) so Q holds the
/// lease before P's send goes out, every run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relaunch_during_a_retry_never_opens_the_new_voice() {
    let r = Room::start(&[("PRIM_SESSION_TEST_SEND_DELAY_MS", "1500")]).await;
    let p0 = r.ready().await;
    let st = tokio::task::block_in_place(|| r.call(&SessionRequest::Status));
    let pid_p = st.voice.pid.expect("voice pid") as i32;
    let sock = r.socket.clone();
    let unmute = press(true, false, now_seq());
    let t1 = std::thread::spawn(move || SessionClient::new(&sock).call(&unmute).map(|_| ()).map_err(|e| e.to_string()));
    // The supervisor has planned the unmute for P and is holding it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    // SAFETY: killing the voice client this test's session started.
    unsafe { libc::kill(pid_p, libc::SIGKILL) };
    let sock = r.socket.clone();
    let mute = press(false, false, now_seq());
    let t2 = std::thread::spawn(move || SessionClient::new(&sock).call(&mute).map(|_| ()).map_err(|e| e.to_string()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Another front end (prim ctl, later the tray) turns voice on: the session relaunches.
    let on = tokio::task::block_in_place(|| r.call(&SessionRequest::Voice { on: true }));
    assert!(on.voice.running && on.voice.pid != Some(pid_p as u32), "no relaunch: {:?}", on.voice);
    let q = r.wait(10, "the new voice process holds the lease", |p| p.running && p.inc != p0.inc).await;
    let w = r.watch(3500).await;
    let _ = (t1.join(), t2.join());
    assert!(
        w.live_samples == 0 && w.frames <= MUTED_FRAMES,
        "the relaunched voice went live after the last press was Mute: {w:?} (Q {q:?}, now {:?})",
        r.probe().await
    );
}
