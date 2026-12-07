//! Round GW oracle (ported to `prim-client` in round A1): the client layer every front
//! end uses (the Godot client, the dev window, `prim ctl`), against real daemons over
//! loopback iroh. No window is opened; `prim_client::room::Handle` is the same code Godot
//! reads every frame, and voice runs under a real `prim session` process. Voice uses the private test sinks (a tone "microphone", a null
//! output): never real speakers or a real microphone.

// Linux-only for now: these drive unix sockets, signals and /proc (Windows round W2).
#![cfg(unix)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prim_room::daemon::{Daemon, DaemonOpts, Start};
use prim_room::local::{Client, ReplyJson, Request};
use prim_room::transport::iroh::{IrohConfig, IrohTransport, PeerAddrs, RelaySetting};
use prim_client::chat::Clients;
use prim_client::room::{send_chat_once, Cmd, Delivery, Handle, Model, Presence, RoomOpts};
use prim_client::session::{SessionClient, SessionRequest};
use prim_client::transport::LocalTransport;
use room_core::api::Timing;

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

/// The blocking waits of `Handle`, usable from async tests without stalling the runtime.
trait WaitAsync {
    async fn wait_for_a(&self, secs: u64, what: &str, f: impl FnMut(&Model) -> bool) -> Result<(), String>;
    async fn wait_until_a(&self, secs: u64, what: &str, f: impl FnMut() -> bool) -> Result<(), String>;
}
impl WaitAsync for Handle {
    async fn wait_for_a(&self, secs: u64, what: &str, f: impl FnMut(&Model) -> bool) -> Result<(), String> {
        tokio::task::block_in_place(|| self.wait_for(secs, what, f))
    }
    async fn wait_until_a(&self, secs: u64, what: &str, f: impl FnMut() -> bool) -> Result<(), String> {
        tokio::task::block_in_place(|| self.wait_until(secs, what, f))
    }
}

struct Node {
    daemon: Daemon,
    socket: PathBuf,
    win: Handle,
}

struct Fleet {
    dir: tempfile::TempDir,
    addrs: PeerAddrs,
}

impl Fleet {
    fn new() -> Fleet {
        // The session spawns the real `prim` binary for voice.
        std::env::set_var("PRIM_BIN", env!("CARGO_BIN_EXE_prim"));
        std::env::set_var("PRIM_SESSION_VOICE_TEST", "1");
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("XDG_STATE_HOME", dir.path().join("xdg-state"));
        Fleet {
            dir,
            addrs: Arc::new(Mutex::new(Default::default())),
        }
    }

    async fn start(&self, name: &str, start: Start) -> Node {
        let root = self.dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let socket = root.join("room.sock");
        let opts = DaemonOpts {
            state_dir: Some(root.join("state")),
            socket: Some(socket.clone()),
            rt_socket: Some(root.join("rt.sock")),
            timing: Timing {
                presence_interval_ms: 200,
                presence_expiry_ms: 800,
                coordinator_liveness_ms: 1_000,
                rejoin_grace_ms: 1_000,
                hello_timeout_ms: 2_000,
                redial_ms: 200,
            },
            persist_debounce: Duration::from_millis(50),
            ..Default::default()
        };
        let addrs = self.addrs.clone();
        let daemon = Daemon::start(opts, start, move |id| async move {
            let cfg = IrohConfig {
                relay: RelaySetting::Disabled,
                bind: Some("127.0.0.1:0".parse::<SocketAddr>().unwrap()),
                peer_addrs: addrs.clone(),
                dial_timeout: Duration::from_secs(5),
                ..Default::default()
            };
            let t = IrohTransport::bind(id.secret(), cfg)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            addrs.lock().unwrap().insert(id.key(), t.bound_sockets());
            Ok(t)
        })
        .await
        .unwrap();
        let win = Handle::attach(
            LocalTransport::new(&socket),
            RoomOpts {
                chat: true,
                default_name: Some(name.to_string()),
                ..Default::default()
            },
        );
        Node {
            daemon,
            socket,
            win,
        }
    }

    async fn found(&self, name: &str) -> Node {
        self.start(name, Start::Found { meta: name.as_bytes().to_vec() })
            .await
    }

    /// Mint an invite through the window layer and join with it.
    async fn join(&self, name: &str, via: &Node) -> Node {
        let before = via.win.lock().invite.as_ref().map(|i| i.0).unwrap_or(0);
        via.win.send(Cmd::Invite);
        via.win
            .wait_for_a(5, "invite", |m| m.invite.as_ref().is_some_and(|i| i.0 > before))
            .await
            .unwrap();
        let token = via.win.lock().invite.clone().unwrap().1;
        self.start(name, Start::Join(token)).await
    }
}

fn online_names(h: &Handle) -> Vec<String> {
    let mut v: Vec<String> = h
        .lock()
        .members()
        .iter()
        .filter(|m| m.presence == Presence::Online)
        .map(|m| m.name.clone())
        .collect();
    v.sort();
    v
}

fn lines(h: &Handle) -> Vec<(String, String)> {
    let m = h.lock();
    m.chat
        .iter()
        .filter_map(|l| Some((m.name_of(l.from.as_ref()?), l.text.clone())))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn roster_chat_voice_and_non_members() {
    let f = Fleet::new();
    let a = f.found("alice").await;
    // Founding gives the window a room with only you in it.
    a.win.wait_for_a(5, "alice alone", |m| m.in_room()).await.unwrap();
    a.win
        .wait_for_a(5, "alice named", |m| m.members().iter().any(|r| r.is_me && r.name == "alice"))
        .await
        .unwrap();
    assert_eq!(online_names(&a.win), ["alice"]);

    // Create + invite + join: both rosters converge, with names and a route.
    let b = f.join("bob", &a).await;
    for (who, h) in [("alice", &a.win), ("bob", &b.win)] {
        h.wait_until_a(15, &format!("{who} sees both"), || online_names(h) == ["alice", "bob"])
            .await
            .unwrap();
    }
    a.win
        .wait_for_a(10, "route to bob", |m| {
            m.members().iter().any(|r| r.name == "bob" && r.route.as_ref().is_some_and(|rt| rt.path != ""))
        })
        .await
        .unwrap();
    assert!(a.win.lock().members().iter().any(|r| r.is_me && r.keyholder), "opener is a keyholder");
    assert!(b.win.lock().members().iter().all(|r| !r.keyholder || r.name == "alice"));

    // Chat both ways, with delivery results.
    a.win.chat("test");
    b.win.wait_until_a(5, "bob gets test", || lines(&b.win).contains(&("alice".into(), "test".into()))).await.unwrap();
    b.win.chat("something's not working");
    a.win
        .wait_until_a(5, "alice gets reply", || lines(&a.win).contains(&("bob".into(), "something's not working".into())))
        .await
        .unwrap();
    a.win
        .wait_for_a(5, "delivery receipt", |m| {
            m.chat.iter().any(|l| {
                l.text == "test"
                    && matches!(&l.delivery, Some(Delivery::Done { ok: 1, total: 1, failed }) if failed.is_empty())
            })
        })
        .await
        .unwrap();

    // `prim ctl chat send` reaches the other member and this machine's own window.
    let (ok, total, failed) = tokio::task::block_in_place(|| send_chat_once(LocalTransport::new(&a.socket), "from a script", Duration::from_secs(5))).unwrap();
    assert_eq!((ok, total, failed.len()), (1, 1, 0));
    b.win.wait_until_a(5, "script line at bob", || lines(&b.win).contains(&("alice".into(), "from a script".into()))).await.unwrap();
    a.win.wait_until_a(5, "script line at own window", || lines(&a.win).contains(&("alice".into(), "from a script".into()))).await.unwrap();

    // A late joiner sees nothing from before it joined.
    let c = f.join("carol", &a).await;
    c.win.wait_until_a(15, "carol sees roster", || online_names(&c.win).len() == 3).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        lines(&c.win).iter().all(|(_, t)| t != "test" && t != "from a script"),
        "late joiner got history: {:?}",
        lines(&c.win)
    );
    c.win.chat("hi from carol");
    for h in [&a.win, &b.win] {
        h.wait_until_a(5, "carol's line", || lines(h).contains(&("carol".into(), "hi from carol".into()))).await.unwrap();
    }

    // A stranger with a room of their own cannot post into ours.
    let d = f.found("mallory").await;
    d.win.wait_for_a(5, "mallory in own room", |m| m.in_room()).await.unwrap();
    d.win.chat("let me in");
    tokio::time::sleep(Duration::from_millis(800)).await;
    for h in [&a.win, &b.win, &c.win] {
        assert!(lines(h).iter().all(|(_, t)| t != "let me in"), "non-member chat delivered");
    }

    // A removed member's chat is not delivered either.
    let c_key = c.win.lock().me().unwrap().to_string();
    let mut ctl = Client::connect(&a.socket).await.unwrap();
    match ctl.call(|req| Request::Revoke { req, subject: c_key.clone() }).await.unwrap() {
        ReplyJson::Ok => {}
        other => panic!("revoke: {other:?}"),
    }
    a.win
        .wait_until_a(10, "carol gone from alice's roster", || !online_names(&a.win).contains(&"carol".to_string()))
        .await
        .unwrap();
    c.win.chat("still here?");
    tokio::time::sleep(Duration::from_millis(800)).await;
    for h in [&a.win, &b.win] {
        assert!(lines(h).iter().all(|(_, t)| t != "still here?"), "removed member's chat delivered");
    }

    // Voice: a real `prim session` starts its own room daemon (a session never adopts a
    // daemon it did not start) and joins this room as "dana" through an invite from alice,
    // then runs voice for it. Starting voice sets the member indicator; mic and stop
    // change/clear it.
    let before = a.win.lock().invite.as_ref().map(|i| i.0).unwrap_or(0);
    a.win.send(Cmd::Invite);
    a.win.wait_for_a(5, "invite for dana", |m| m.invite.as_ref().is_some_and(|i| i.0 > before)).await.unwrap();
    let token = a.win.lock().invite.clone().unwrap().1;
    let dana_sock = f.dir.path().join("dana/room.sock");
    std::fs::create_dir_all(dana_sock.parent().unwrap()).unwrap();
    let mut session = std::process::Command::new(env!("CARGO_BIN_EXE_prim"))
        .args(["session", "--socket"])
        .arg(&dana_sock)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(Reaped)
        .unwrap();
    let sc = SessionClient::new(&dana_sock);
    let mut tries = 0;
    let st = loop {
        match tokio::task::block_in_place(|| sc.status()) {
            Ok(st) => break st,
            Err(e) if tries > 100 => panic!("session did not come up: {e}"),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    };
    assert_eq!(st.room, "none", "a new session adopted a daemon it did not start");
    let mut join_args = vec![
        "--relay=none".to_string(),
        "--bind=127.0.0.1:0".to_string(),
        format!("--state-dir={}", f.dir.path().join("dana/state").display()),
    ];
    for (key, addrs) in f.addrs.lock().unwrap().iter() {
        for addr in addrs {
            join_args.push(format!("--peer-addr={}={addr}", key.hex()));
        }
    }
    let st = tokio::task::block_in_place(|| sc.call(&SessionRequest::Join { token, args: join_args })).expect("the session joins the room");
    assert_eq!(st.kind, "join");
    let dana = Handle::attach(
        LocalTransport::new(&dana_sock),
        RoomOpts { chat: true, default_name: Some("dana".into()), ..Default::default() },
    );
    dana.wait_for_a(15, "dana in the room", |m| m.in_room()).await.unwrap();
    b.win.wait_until_a(15, "bob sees dana", || online_names(&b.win).contains(&"dana".to_string())).await.unwrap();
    let call = |r: SessionRequest| tokio::task::block_in_place(|| sc.call(&r)).unwrap();
    let voice_of = |h: &Handle, name: &str| h.lock().members().into_iter().find(|r| r.name == name).and_then(|r| r.voice);
    call(SessionRequest::Voice { on: true });
    b.win.wait_until_a(10, "dana listening, mic muted", || voice_of(&b.win, "dana") == Some((true, false))).await.unwrap();
    dana.wait_until_a(5, "lease visible in status", || dana.lock().voice_lease_held()).await.unwrap();
    let st = call(SessionRequest::SetMic { on: true });
    assert!(st.voice.mic && !st.voice.deaf);
    b.win.wait_until_a(10, "dana mic live", || voice_of(&b.win, "dana") == Some((true, true))).await.unwrap();
    // Deafen is carried by the window's own `clients` key.
    dana.send(Cmd::SetClients(Clients { deaf: true, ..Default::default() }));
    b.win.wait_for_a(5, "dana deafened", |m| m.members().iter().any(|r| r.name == "dana" && r.clients.deaf)).await.unwrap();
    // Muting again replaces the client; the indicator must follow (live -> muted).
    call(SessionRequest::SetMic { on: false });
    b.win.wait_until_a(10, "dana muted again", || voice_of(&b.win, "dana") == Some((true, false))).await.unwrap();
    call(SessionRequest::Voice { on: false });
    b.win
        .wait_until_a(10, "dana voice cleared", || voice_of(&b.win, "dana").is_none_or(|(l, m)| !l && !m))
        .await
        .unwrap();
    dana.wait_until_a(5, "lease released in status", || !dana.lock().voice_lease_held()).await.unwrap();

    // The lease expires when the client is frozen; the client reconnects itself.
    call(SessionRequest::Voice { on: true });
    b.win.wait_until_a(10, "voice back", || voice_of(&b.win, "dana") == Some((true, false))).await.unwrap();
    let st2 = call(SessionRequest::Status);
    let pid = st2.voice.pid.expect("voice pid") as i32;
    let starts = st2.voice.starts;
    // SAFETY: signalling the voice client this test's session started.
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    // The lease must really expire while the process is frozen (TTL 2 s): watch the
    // daemon's holder go away, so a pass cannot mean "the freeze was too short to matter".
    let mut expired = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        expired |= !dana.lock().voice_lease_held();
    }
    assert!(expired, "the frozen client's lease never expired");
    unsafe { libc::kill(pid, libc::SIGCONT) };
    // Round VC: a lost lease no longer ends the client. It reconnects inside the same
    // process (same pid), so the session must not relaunch it.
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let now = call(SessionRequest::Status);
    assert!(
        now.voice.running && now.voice.state == "running" && now.voice.pid == Some(pid as u32) && now.voice.starts == starts,
        "voice should have reconnected in place after lease expiry: {:?}",
        now.voice
    );
    // ... and the same process took the lease again.
    dana.wait_until_a(5, "lease held again", || dana.lock().voice_lease_held()).await.unwrap();
    b.win.wait_until_a(10, "voice listening again", || voice_of(&b.win, "dana") == Some((true, false))).await.unwrap();
    call(SessionRequest::Quit);
    let _ = session.wait();
    drop(dana);

    for n in [a, b, c, d] {
        n.daemon.shutdown().await;
    }
}
