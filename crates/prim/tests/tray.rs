//! Round T1: the session owns the tray and the room window, checked from the outside with real
//! processes and a private D-Bus session. Nothing here opens a window or touches the desktop:
//! the bus is a `dbus-daemon` of its own, the StatusNotifierWatcher and the "tray host" that
//! clicks the menu are played by this test (zbus), the window client is a `sleep`, and voice is
//! the private tone source into a null sink.
//!
//! What S judges by: Quit in the tray ends every Prim process; closing the window with a tray
//! leaves voice running; with no tray there is nothing to hide into; killing the window does not
//! end the call, and killing the session takes the window with it.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prim_client::session::{SessionClient, SessionRequest, SessionStatus};
use zbus::zvariant::{OwnedValue, Value};

const PRIM: &str = env!("CARGO_BIN_EXE_prim");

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
        Ok(s) => s.rsplit(')').next().is_some_and(|t| t.trim_start().starts_with('Z')),
    }
}

/// Every descendant of `root` (children, their children ...), from `/proc`.
fn descendants(root: u32) -> Vec<u32> {
    let mut parent: HashMap<u32, u32> = HashMap::new();
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let Some(rest) = stat.rsplit(')').next() else { continue };
        if let Some(ppid) = rest.split_whitespace().nth(1).and_then(|p| p.parse().ok()) {
            parent.insert(pid, ppid);
        }
    }
    let mut out = vec![];
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (&c, &pp) in &parent {
            if pp == p && !out.contains(&c) {
                out.push(c);
                frontier.push(c);
            }
        }
    }
    out
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Make `cmd`'s child die with this test process, even when the runner is killed and no destructor
/// runs (a timeout, a SIGKILL): a parent-death SIGKILL, with a re-check that the parent is still
/// the one that started it (it may have died before the signal was armed). `Drop` below still
/// does the orderly part.
fn die_with_parent(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: getpid is async-signal-safe.
    let parent = unsafe { libc::getpid() };
    // SAFETY: only async-signal-safe calls (prctl, getppid, _exit) between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}

/// A process this test started: killed and reaped when the test ends, however it ends.
struct Reaped(Child);
impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A `dbus-daemon` of our own: a private session bus, never the desktop's.
struct Bus {
    _daemon: Reaped,
    address: String,
}

impl Bus {
    fn start(dir: &Path) -> Bus {
        let sock = dir.join("bus.sock");
        let conf = dir.join("bus.conf");
        std::fs::write(
            &conf,
            format!(
                "<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
                sock.display()
            ),
        )
        .unwrap();
        let exe = std::env::var("PRIM_TEST_DBUS_DAEMON").unwrap_or_else(|_| "dbus-daemon".into());
        let mut cmd = Command::new(&exe);
        // A bare container has no /etc/passwd and dbus-daemon refuses to run without its user.
        if !Path::new("/etc/passwd").exists() {
            // The dev shell has libnss_wrapper next to its bin (a bare container has no /etc/passwd:
            // dbus-daemon refuses to run without its user, so hand it a passwd of our own).
            let lib = std::env::var_os("PATH").and_then(|p| {
                std::env::split_paths(&p).map(|d| d.join("../lib/libnss_wrapper.so")).find(|f| f.exists())
            });
            if let Some(lib) = lib {
                let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
                std::fs::write(dir.join("passwd"), format!("prim:x:{uid}:{gid}::{}:/bin/sh\n", dir.display())).unwrap();
                std::fs::write(dir.join("group"), format!("prim:x:{gid}:\n")).unwrap();
                cmd.env("LD_PRELOAD", lib)
                    .env("NSS_WRAPPER_PASSWD", dir.join("passwd"))
                    .env("NSS_WRAPPER_GROUP", dir.join("group"));
            }
        }
        die_with_parent(&mut cmd);
        let child = cmd
            .arg(format!("--config-file={}", conf.display()))
            .arg("--nofork")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("these tests need `dbus-daemon` ({exe}: {e}); the dev shell has it"));
        // Guard first: a panic while waiting must not leave the daemon behind.
        let daemon = Reaped(child);
        wait_for(10, "the private bus socket", || sock.exists().then_some(()));
        Bus { _daemon: daemon, address: format!("unix:path={}", sock.display()) }
    }
}

// ---- a StatusNotifierWatcher and a tray host, played by the test -----------------------------

struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(&self, service: &str) {
        self.items.lock().unwrap().push(service.to_string());
    }
    async fn register_status_notifier_host(&self, _service: &str) {}
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().unwrap().clone()
    }
}

/// The desktop's tray, as far as Prim can tell: a watcher that records who registered, and a
/// host that reads the item's menu and clicks it.
struct Desktop {
    rt: tokio::runtime::Runtime,
    conn: Option<zbus::Connection>,
    items: Arc<Mutex<Vec<String>>>,
    address: String,
}

impl Desktop {
    fn start(bus: &Bus) -> Desktop {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let items = Arc::new(Mutex::new(vec![]));
        let mut d = Desktop { rt, conn: None, items, address: bus.address.clone() };
        d.bring_up_watcher();
        d
    }

    fn bring_up_watcher(&mut self) {
        let items = self.items.clone();
        let addr = self.address.clone();
        self.conn = Some(self.rt.block_on(async move {
            zbus::connection::Builder::address(addr.as_str())
                .unwrap()
                .name("org.kde.StatusNotifierWatcher")
                .unwrap()
                .serve_at("/StatusNotifierWatcher", Watcher { items })
                .unwrap()
                .build()
                .await
                .expect("the fake watcher connects")
        }));
    }

    /// The desktop's bar goes away (or crashes): the watcher's name is gone.
    fn kill_watcher(&mut self) {
        let c = self.conn.take();
        self.items.lock().unwrap().clear();
        drop(c);
    }

    fn registered(&self) -> Vec<String> {
        self.items.lock().unwrap().clone()
    }

    /// The labels and ids of the item's menu.
    fn menu(&self, item: &str) -> Vec<(i32, String)> {
        let conn = self.conn.clone().expect("a watcher");
        let (bus_name, _) = split_item(item);
        self.rt.block_on(async move {
            let p = zbus::Proxy::new(&conn, bus_name, "/MenuBar", "com.canonical.dbusmenu").await.unwrap();
            let props: Vec<(i32, HashMap<String, OwnedValue>)> =
                p.call("GetGroupProperties", &(Vec::<i32>::new(), Vec::<String>::new())).await.expect("the menu answers");
            props
                .into_iter()
                .filter_map(|(id, m)| {
                    let l: String = m.get("label")?.try_clone().ok()?.try_into().ok()?;
                    Some((id, l))
                })
                .collect()
        })
    }

    /// Click the menu entry with this label, as a bar does.
    fn click(&self, item: &str, label: &str) {
        let id = self.menu(item).into_iter().find(|(_, l)| l == label).unwrap_or_else(|| panic!("no menu entry {label:?}")).0;
        let conn = self.conn.clone().unwrap();
        let (bus_name, _) = split_item(item);
        self.rt.block_on(async move {
            let p = zbus::Proxy::new(&conn, bus_name, "/MenuBar", "com.canonical.dbusmenu").await.unwrap();
            let _: () = p.call("Event", &(id, "clicked", Value::from(0i32), 0u32)).await.expect("the click is taken");
        });
    }

    /// A left click on the icon itself.
    fn activate(&self, item: &str) {
        let conn = self.conn.clone().unwrap();
        let (bus_name, _) = split_item(item);
        self.rt.block_on(async move {
            let p = zbus::Proxy::new(&conn, bus_name, "/StatusNotifierItem", "org.kde.StatusNotifierItem").await.unwrap();
            let _: () = p.call("Activate", &(0i32, 0i32)).await.expect("the activate is taken");
        });
    }
}

fn split_item(item: &str) -> (String, String) {
    match item.split_once('/') {
        Some((n, p)) if !n.is_empty() => (n.to_string(), format!("/{p}")),
        _ => (item.to_string(), "/StatusNotifierItem".into()),
    }
}

// ---- the session ------------------------------------------------------------------------------

struct Rig {
    dir: tempfile::TempDir,
    sock: PathBuf,
    session: Child,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if matches!(self.session.try_wait(), Ok(None)) {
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
}

impl Rig {
    /// A session on `bus` (None: no bus at all), a one-person room, voice on, and a window
    /// client that is a `sleep` (what matters is that it is the session's child).
    fn start(dir: tempfile::TempDir, bus: Option<&Bus>) -> Rig {
        Rig::start_with(dir, bus, &["--client=sleep", "--client-arg=600"])
    }

    fn start_with(dir: tempfile::TempDir, bus: Option<&Bus>, client: &[&str]) -> Rig {
        Rig::start_inner(dir, bus, client, false)
    }

    /// As `start_with`, but the session enforces who may ask to hide: only its own window process
    /// (the other tests let any caller, so they can play the window from the test).
    fn start_strict(dir: tempfile::TempDir, bus: Option<&Bus>, client: &[&str]) -> Rig {
        Rig::start_inner(dir, bus, client, true)
    }

    fn start_inner(dir: tempfile::TempDir, bus: Option<&Bus>, client: &[&str], strict: bool) -> Rig {
        let sock = dir.path().join("run/room.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
        let mut cmd = Command::new(PRIM);
        cmd.args(["session", "--socket"])
            .arg(&sock)
            .args(client)
            .env("PRIM_BIN", PRIM)
            .env("PRIM_SESSION_VOICE_TEST", "1")
            .env("PRIM_SESSION_HIDE_FROM_ANY", if strict { "0" } else { "1" })
            .env("PRIM_SESSION_TRAY_PRIVATE_BUS", "1")
            .env("XDG_STATE_HOME", dir.path().join("state"))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            // Without this a session with no bus would find the desktop's at $XDG_RUNTIME_DIR/bus.
            .env("XDG_RUNTIME_DIR", dir.path().join("xdg"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(b) = bus {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", &b.address);
        }
        die_with_parent(&mut cmd);
        let session = cmd.spawn().unwrap();
        let rig = Rig { dir, sock, session };
        wait_for(15, "the session answers", || rig.client().status().ok());
        let port = free_port();
        let st = rig
            .client()
            .call(&SessionRequest::Create {
                name: "tray".into(),
                args: vec![
                    "--relay=none".into(),
                    format!("--bind=127.0.0.1:{port}"),
                    format!("--state-dir={}", rig.dir.path().join("room-state").display()),
                ],
            })
            .expect("a room is created");
        assert_eq!(st.room, "up");
        rig.client().call(&SessionRequest::Voice { on: true }).unwrap();
        wait_for(30, "voice is running with its audio open", || {
            let v = rig.client().status().ok()?.voice;
            (v.running && v.audio_open && v.state == "running").then_some(())
        });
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
    fn pid(&self) -> u32 {
        self.session.id()
    }
    fn wait_tray(&self, live: bool) {
        wait_for(15, "the tray state", || (self.status().tray_live == live).then_some(()));
    }
    fn show(&self) -> SessionStatus {
        self.client().call(&SessionRequest::ShowWindow { launch: None }).expect("show")
    }
    /// The window client this session started, once there is one.
    fn wait_client(&self) -> u32 {
        wait_for(15, "the session starts its window client", || self.status().window.client_pid)
    }
    fn voice_stream_is_up(&self, voice_pid: u32, starts: u32) {
        let v = self.status().voice;
        assert!(v.running && v.audio_open, "voice stopped: {v:?}");
        assert_eq!(v.pid, Some(voice_pid), "voice was replaced");
        assert_eq!(v.starts, starts, "voice was restarted");
        assert_eq!(v.state, "running");
    }
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// The tray shows up and offers Show, Mute, Deafen and Quit.
#[test]
fn the_session_puts_a_tray_icon_on_the_bus_with_show_mute_deafen_and_quit() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    let item = wait_for(10, "the item registers with the watcher", || desk.registered().into_iter().next());
    let labels: Vec<String> = desk.menu(&item).into_iter().map(|(_, l)| l).collect();
    for want in ["Show Prim", "Mute", "Deafen", "Quit Prim"] {
        assert!(labels.iter().any(|l| l == want), "{want:?} missing from {labels:?}");
    }
}

/// Quit from the tray menu ends every Prim process: the session, the room daemon, voice and the
/// window client (a process-tree assertion, taken before the click).
#[test]
fn tray_quit_leaves_no_prim_process() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    rig.show(); // starts the window client
    rig.wait_client();
    let item = wait_for(10, "the item registers", || desk.registered().into_iter().next());
    let tree = descendants(rig.pid());
    assert!(tree.len() >= 3, "expected the room daemon, voice and the window under the session, saw {tree:?}");
    desk.click(&item, "Quit Prim");
    let mut rig = rig;
    wait_for(20, "the session exits after Quit", || rig.session.try_wait().ok().flatten());
    for pid in tree {
        wait_for(10, &format!("pid {pid} (a Prim process) is gone after Quit"), || pid_dead(pid).then_some(()));
    }
    assert!(!rig.sock.with_file_name("session.sock").exists(), "the session socket is left behind");
}

/// Closing the window with a tray ends the engine (S, 2026-12-08); voice runs on untouched (same
/// process, same stream, no restart), the session and room stay, and nothing starts a window again
/// by itself.
#[test]
fn closing_the_window_with_a_tray_ends_the_engine_and_leaves_voice_running() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let _desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    rig.show();
    let client = rig.wait_client();
    let v = rig.status().voice;
    let (vp, starts) = (v.pid.unwrap(), v.starts);
    let room_pid = rig.status().room_pid;
    rig.call(SessionRequest::WindowReport { visible: true });
    // What the window does when it is closed with a tray: it tells the session (the stub here does
    // not exit by itself, so the session ends it after its grace).
    let st = rig.call(SessionRequest::HideWindow);
    assert!(st.tray_live && !st.window.want_visible, "the hide is not in effect: {st:?}");
    wait_for(20, "the window process is ended", || pid_dead(client).then_some(()));
    let st = rig.status();
    assert!(!st.window.want_visible && !st.window.client_alive && st.window.client_pid.is_none(), "{:?}", st.window);
    std::thread::sleep(Duration::from_secs(3));
    assert!(rig.status().window.client_pid.is_none(), "a window was started without anyone asking");
    assert_eq!((rig.status().pid, rig.status().room_pid, rig.status().room.as_str()), (rig.pid(), room_pid, "up"));
    rig.voice_stream_is_up(vp, starts);
    assert!(rig.status().voice.mic_level.is_some(), "the microphone stream stopped delivering");
}

/// Show (menu entry, or a click on the icon) starts a new window when none runs, raises the one
/// that runs, and never starts two.
#[test]
fn tray_show_starts_a_window_when_none_runs_and_never_two() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    let item = wait_for(10, "the item registers", || desk.registered().into_iter().next());
    rig.show();
    let first = rig.wait_client();
    rig.call(SessionRequest::HideWindow);
    wait_for(20, "the first window is ended", || pid_dead(first).then_some(()));
    desk.click(&item, "Show Prim");
    let second = wait_for(10, "Show starts a new window", || rig.status().window.client_pid);
    assert_ne!(first, second);
    assert!(rig.status().window.want_visible);
    // A second Show while one runs raises it: same process, a new raise count.
    let seq = rig.status().window.raise_seq;
    desk.click(&item, "Show Prim");
    wait_for(10, "the running window is asked to raise", || (rig.status().window.raise_seq > seq).then_some(()));
    assert_eq!(rig.status().window.client_pid, Some(second), "a Show on a running window started another");
    // Two Shows at once start one window.
    rig.call(SessionRequest::HideWindow);
    wait_for(20, "the second window is ended", || pid_dead(second).then_some(()));
    let (a, b) = (rig.client(), rig.client());
    let t1 = std::thread::spawn(move || a.call(&SessionRequest::ShowWindow { launch: None }));
    let t2 = std::thread::spawn(move || b.call(&SessionRequest::ShowWindow { launch: None }));
    let _ = (t1.join(), t2.join());
    let third = rig.wait_client();
    assert_ne!(third, second);
    assert_eq!(descendants(rig.pid()).iter().filter(|p| **p == third).count(), 1);
    let kids = descendants(rig.pid());
    let sleeps: Vec<_> = kids.iter().filter(|p| std::fs::read_to_string(format!("/proc/{p}/cmdline")).is_ok_and(|c| c.starts_with("sleep"))).collect();
    assert_eq!(sleeps.len(), 1, "two windows are running: {sleeps:?}");
    // The window process dies on its own; a click on the icon starts a new one.
    unsafe { libc::kill(third as i32, libc::SIGKILL) };
    wait_for(10, "the session notices the window is gone", || rig.status().window.client_pid.is_none().then_some(()));
    desk.activate(&item);
    let fourth = wait_for(10, "a click starts a new window", || rig.status().window.client_pid);
    assert_ne!(third, fourth);
}

/// A session started with a window program, with no tray and no window up: nothing can be seen or
/// clicked, so an ordinary unmute is refused by voice itself (the level rule), whatever order things
/// happened in. With a window process up there is a surface and the same unmute holds.
#[test]
fn an_unmute_with_no_tray_and_no_window_is_refused_and_with_a_window_it_holds() {
    let dir = tmp();
    let rig = Rig::start(dir, None);
    assert!(!rig.status().tray_live);
    rig.call(SessionRequest::SetMic { on: true });
    std::thread::sleep(Duration::from_secs(2));
    assert!(!rig.status().voice.mic, "the mic opened with no tray and no window");
    rig.show();
    rig.wait_client();
    rig.call(SessionRequest::SetMic { on: true });
    wait_for(10, "the unmute holds with a window up", || rig.status().voice.mic.then_some(()));
}

/// The tray's Mute and Deafen are the same switches the window has.
#[test]
fn tray_mute_and_deafen_change_the_voice_state() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    let item = wait_for(10, "the item registers", || desk.registered().into_iter().next());
    rig.call(SessionRequest::SetMic { on: true });
    wait_for(10, "mic live", || rig.status().voice.mic.then_some(()));
    // The tray learns the state from the session within a moment; Mute is a toggle.
    std::thread::sleep(Duration::from_secs(1));
    desk.click(&item, "Mute");
    wait_for(10, "the tray muted the mic", || (!rig.status().voice.mic).then_some(()));
    std::thread::sleep(Duration::from_secs(1));
    desk.click(&item, "Deafen");
    wait_for(10, "the tray deafened", || rig.status().voice.deaf.then_some(()));
}

/// No tray host on the desktop: the session says so, which is what makes closing the window quit.
/// The quit itself is the window's `Leave` then `Quit`; it ends everything.
#[test]
fn with_no_tray_host_the_session_says_so_and_leave_then_quit_ends_everything() {
    let dir = tmp();
    let bus = Bus::start(dir.path()); // a bus, but nobody serves the watcher
    let mut rig = Rig::start(dir, Some(&bus));
    std::thread::sleep(Duration::from_secs(3));
    assert!(!rig.status().tray_live, "a tray is live with no watcher");
    rig.show();
    rig.wait_client();
    let tree = descendants(rig.pid());
    rig.call(SessionRequest::Leave);
    rig.call(SessionRequest::Quit);
    wait_for(20, "the session exits", || rig.session.try_wait().ok().flatten());
    for pid in tree {
        wait_for(10, &format!("pid {pid} is gone"), || pid_dead(pid).then_some(()));
    }
}

/// No bus at all (a bare VT, an ssh login): same answer, and nothing hangs.
#[test]
fn with_no_session_bus_there_is_no_tray() {
    let rig = Rig::start(tmp(), None);
    std::thread::sleep(Duration::from_secs(2));
    assert!(!rig.status().tray_live);
}

/// The bar goes away while the window is hidden: nothing is left to click, so the window comes
/// back by itself, and `tray_live` goes false so a close then quits.
#[test]
fn when_the_tray_host_goes_away_the_hidden_window_is_started_again() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let mut desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    rig.show();
    let first = rig.wait_client();
    rig.call(SessionRequest::HideWindow);
    wait_for(20, "the window is ended", || pid_dead(first).then_some(()));
    assert!(!rig.status().window.want_visible);
    desk.kill_watcher();
    wait_for(15, "tray_live goes false", || (!rig.status().tray_live).then_some(()));
    // Nothing is left to click, so a window is started again (the lost-tray rule: show, not quit).
    let back = wait_for(10, "a window is started again", || rig.status().window.client_pid);
    assert_ne!(back, first);
    assert!(rig.status().window.want_visible);
    // And the icon returns with the bar.
    desk.bring_up_watcher();
    rig.wait_tray(true);
}

/// Godot (the window) killed hard: the call goes on. The session, the room daemon and voice
/// are the same processes with the stream still up, and a Show starts a fresh window.
#[test]
fn killing_the_window_hard_leaves_the_session_and_voice_running() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let _desk = Desktop::start(&bus);
    let rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    rig.show();
    let client = rig.wait_client();
    let before = rig.status();
    let (vp, starts, room_pid) = (before.voice.pid.unwrap(), before.voice.starts, before.room_pid);
    unsafe { libc::kill(client as i32, libc::SIGKILL) };
    wait_for(10, "the window is gone", || pid_dead(client).then_some(()));
    std::thread::sleep(Duration::from_secs(2));
    let after = rig.status();
    assert_eq!(after.pid, rig.pid());
    assert_eq!(after.room, "up");
    assert_eq!(after.room_pid, room_pid, "the room daemon was replaced");
    rig.voice_stream_is_up(vp, starts);
    assert!(!after.window.client_alive);
    rig.show();
    assert_ne!(rig.wait_client(), client);
}

/// The session killed hard takes the window client with it (and, as before, voice and the room).
#[test]
fn killing_the_session_takes_the_window_with_it() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let _desk = Desktop::start(&bus);
    let mut rig = Rig::start(dir, Some(&bus));
    rig.show();
    rig.wait_client();
    let tree = descendants(rig.pid());
    assert!(tree.len() >= 3, "{tree:?}");
    rig.session.kill().unwrap();
    let _ = rig.session.wait();
    for pid in tree {
        wait_for(15, &format!("pid {pid} outlived its session"), || pid_dead(pid).then_some(()));
    }
}

// ---- review round: the session decides, nothing is left behind ----------------------------------

/// A close the session cannot hide (no icon is live) is a quit: the reply says there is no tray
/// (the window's close then quits as well), and the session leaves the room and ends everything.
#[test]
fn a_close_with_no_live_icon_quits_everything() {
    let mut rig = Rig::start(tmp(), None);
    rig.show();
    rig.wait_client();
    let tree = descendants(rig.pid());
    let st = rig.call(SessionRequest::HideWindow);
    assert!(!st.tray_live);
    assert!(st.window.want_visible, "a window was marked hidden with no icon to bring it back");
    wait_for(30, "the session ends on its own", || rig.session.try_wait().ok().flatten());
    for pid in tree {
        wait_for(10, &format!("pid {pid} is gone"), || pid_dead(pid).then_some(()));
    }
}

/// With no tray, a window that ends by itself leaves nothing to control the session (or its live
/// microphone): the session leaves the room and quits.
#[test]
fn a_window_that_ends_with_no_tray_quits_everything() {
    let mut rig = Rig::start_with(tmp(), None, &["--client=sh", "--client-arg=-c", "--client-arg=sleep 2"]);
    rig.show();
    rig.wait_client();
    let tree = descendants(rig.pid());
    wait_for(30, "the session ends on its own", || rig.session.try_wait().ok().flatten());
    for pid in tree {
        wait_for(10, &format!("pid {pid} is gone"), || pid_dead(pid).then_some(()));
    }
}

/// Closed to the tray, the tray host dies: one window is started again. If that one ends too while
/// the tray is still gone, nothing can control the session: it quits, and nothing is left running.
#[test]
fn a_recovery_window_that_ends_with_the_tray_still_gone_quits_everything() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let mut desk = Desktop::start(&bus);
    let mut rig = Rig::start(dir, Some(&bus));
    rig.wait_tray(true);
    rig.show();
    let first = rig.wait_client();
    rig.call(SessionRequest::HideWindow);
    wait_for(20, "the window is ended", || pid_dead(first).then_some(()));
    desk.kill_watcher();
    let recovery = wait_for(20, "a window is started again", || rig.status().window.client_pid);
    assert_ne!(recovery, first);
    let tree = descendants(rig.pid());
    unsafe { libc::kill(recovery as i32, libc::SIGKILL) };
    wait_for(30, "the session ends on its own", || rig.session.try_wait().ok().flatten());
    for pid in tree {
        wait_for(10, &format!("pid {pid} is gone"), || pid_dead(pid).then_some(()));
    }
}

/// Quit with no tray does not wait on the window's process surviving a slow Leave: one request
/// answered at once, and the session then ends everything on its own.
#[test]
fn leave_quit_is_answered_at_once_and_ends_everything_by_itself() {
    let mut rig = Rig::start(tmp(), None);
    rig.show();
    rig.wait_client();
    let tree = descendants(rig.pid());
    let t = Instant::now();
    rig.call(SessionRequest::LeaveQuit);
    assert!(t.elapsed() < Duration::from_secs(3), "the request waited for the shutdown");
    wait_for(30, "the session ends on its own", || rig.session.try_wait().ok().flatten());
    for pid in tree {
        wait_for(10, &format!("pid {pid} is gone"), || pid_dead(pid).then_some(()));
    }
}

/// The window the session starts serves the session's room socket (`prim open --socket X`).
#[test]
fn the_window_is_started_on_the_sessions_own_socket() {
    let dir = tmp();
    let out = dir.path().join("sock-seen");
    let script = format!("echo \"$PRIM_SOCKET\" > {}; exec sleep 600", out.display());
    let rig = Rig::start_with(dir, None, &["--client=sh", "--client-arg=-c", &format!("--client-arg={script}")]);
    rig.show();
    rig.wait_client();
    let seen = wait_for(10, "the window reports its socket", || std::fs::read_to_string(&out).ok().filter(|s| !s.is_empty()));
    assert_eq!(seen.trim(), rig.sock.display().to_string());
}

/// Processes whose command line mentions `needle` (a path unique to one test).
fn procs_mentioning(needle: &str) -> Vec<u32> {
    let mut out = vec![];
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid == std::process::id() {
            continue;
        }
        if let Ok(c) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            if String::from_utf8_lossy(&c).contains(needle) && !pid_dead(pid) {
                out.push(pid);
            }
        }
    }
    out
}

/// Kernel start time of a process: with the pid, its identity (a reused pid has another).
fn start_time(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    Some(stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.to_string())
}

/// The processes holding the session lock file under `dir`, found without asking them
/// (`/proc/locks` names the holder by pid and inode).
fn lock_holders(dir: &Path) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    let mut inodes = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n == "session.sock.lock") {
                inodes.extend(std::fs::metadata(&p).map(|m| m.ino()));
            }
        }
    }
    let locks = std::fs::read_to_string("/proc/locks").unwrap_or_default();
    locks
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let ino: u64 = w.get(5)?.rsplit(':').next()?.parse().ok()?;
            inodes.contains(&ino).then(|| w.get(4)?.parse().ok()).flatten()
        })
        .collect()
}

/// Ends the detached sessions a test started, whatever happens: only a pid recorded with its
/// start time, and only while it is still that process. The session's children die with it.
struct Sweep {
    dir: PathBuf,
    seen: std::cell::RefCell<Vec<(u32, String)>>,
}
impl Sweep {
    fn new(dir: &Path) -> Sweep {
        Sweep { dir: dir.to_path_buf(), seen: Default::default() }
    }
    /// Record what holds a session lock now (call while the session is known to be up).
    fn note(&self) {
        for pid in lock_holders(&self.dir) {
            if let Some(t) = start_time(pid) {
                if !self.seen.borrow().iter().any(|(p, _)| *p == pid) {
                    self.seen.borrow_mut().push((pid, t));
                }
            }
        }
    }
}
impl Drop for Sweep {
    fn drop(&mut self) {
        self.note();
        for (pid, t) in self.seen.borrow().iter() {
            if start_time(*pid).as_deref() == Some(t) {
                unsafe { libc::kill(*pid as i32, libc::SIGKILL) };
            }
        }
    }
}

fn open_cmd(dir: &Path, sock: &Path, with_client: bool) -> Command {
    let mut c = Command::new(PRIM);
    c.arg("open").arg("--socket").arg(sock);
    if with_client {
        c.args(["--client=sleep", "--client-arg=600"]);
    }
    c.env("PRIM_BIN", PRIM)
        .env("PRIM_SESSION_VOICE_TEST", "1")
        // `prim open` starts the session detached: tie it to this runner, so a killed runner leaves
        // nothing (the session ends when the runner does; its children are tied to the session).
        .env("PRIM_SESSION_TEST_DIE_WITH", format!("{}:{}", std::process::id(), prim_sys::proc::own_start_token().unwrap_or_default()))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_RUNTIME_DIR", dir.join("xdg"))
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// `prim open` with nothing running and no window program: it fails and leaves no session behind.
#[test]
fn a_bare_open_on_a_cold_start_leaves_nothing_running() {
    let dir = tmp();
    std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let _sweep = Sweep::new(dir.path());
    let st = open_cmd(dir.path(), &sock, false).status().unwrap();
    assert!(!st.success(), "a bare cold open claimed success");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(procs_mentioning(&dir.path().display().to_string()), Vec::<u32>::new(), "something was left running");
}

/// Two cold opens at once: one session, one window, and the loser's session process is gone.
#[test]
fn racing_cold_opens_make_one_session_and_one_window() {
    let dir = tmp();
    std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let needle = dir.path().display().to_string();
    let sweep = Sweep::new(dir.path());
    let mut a = open_cmd(dir.path(), &sock, true).spawn().unwrap();
    let mut b = open_cmd(dir.path(), &sock, true).spawn().unwrap();
    assert!(a.wait().unwrap().success() && b.wait().unwrap().success());
    sweep.note();
    // The losing supervisor must be gone promptly: wait for exactly one `prim session` to remain.
    let sessions = |n: &str| procs_mentioning(n).into_iter().filter(|p| {
        std::fs::read(format!("/proc/{p}/cmdline")).map(|c| String::from_utf8_lossy(&c).contains("\0session\0")).unwrap_or(false)
    }).count();
    wait_for(10, "exactly one session process", || (sessions(&needle) == 1).then_some(()));
    let c = SessionClient::new(&sock);
    let st = c.status().expect("the winner answers");
    let tree = descendants(st.pid);
    let windows = tree.iter().filter(|p| {
        std::fs::read(format!("/proc/{p}/cmdline")).map(|c| String::from_utf8_lossy(&c).starts_with("sleep\0600")).unwrap_or(false)
    }).count();
    assert_eq!(windows, 1, "expected one window, saw {tree:?}");
    let _ = c.call(&SessionRequest::Quit);
}

/// A failed `prim open` quits only a session that still has no window: one that another caller
/// has just given a window to stays up (check and quit are one request inside the session).
#[test]
fn quit_if_windowless_spares_a_session_with_a_window_and_ends_one_without() {
    let mut rig = Rig::start(tmp(), None);
    rig.show();
    rig.wait_client();
    rig.call(SessionRequest::QuitIfWindowless);
    std::thread::sleep(Duration::from_secs(1));
    assert!(rig.session.try_wait().unwrap().is_none(), "a session with a window was quit");
    assert!(SessionClient::new(&rig.sock).status().is_ok());
    // Without a window it ends.
    let mut bare = Rig::start_with(tmp(), None, &[]);
    bare.call(SessionRequest::QuitIfWindowless);
    wait_for(20, "a windowless session ends", || bare.session.try_wait().ok().flatten());
}

/// `prim open --socket run/room.sock` (relative) with the window started in another directory:
/// the window must be told the same socket the supervisor serves.
#[test]
fn a_relative_socket_reaches_the_window_as_an_absolute_one() {
    let dir = tmp();
    std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
    std::fs::create_dir_all(dir.path().join("run")).unwrap();
    std::fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
    let sweep = Sweep::new(dir.path());
    let out = dir.path().join("sock-seen");
    let script = format!("echo \"$PRIM_SOCKET\" > {}; exec sleep 600", out.display());
    let st = open_cmd(dir.path(), Path::new("run/room.sock"), false)
        .args(["--client=sh", "--client-arg=-c"])
        .arg(format!("--client-arg={script}"))
        .arg(format!("--client-cwd={}", dir.path().join("elsewhere").display()))
        .current_dir(dir.path())
        .status()
        .unwrap();
    sweep.note();
    assert!(st.success());
    let seen = wait_for(10, "the window reports its socket", || std::fs::read_to_string(&out).ok().filter(|s| !s.is_empty()));
    assert_eq!(seen.trim(), dir.path().join("run/room.sock").display().to_string());
}

/// A window the session did not start learns that Prim is quitting from the status it polls: the
/// session says so for a moment after Quit, and restarts nothing in that time.
#[test]
fn a_quitting_session_says_so_for_a_moment_and_restarts_nothing() {
    let mut rig = Rig::start(tmp(), None);
    let st = rig.call(SessionRequest::Quit);
    assert!(st.window.quitting, "the reply to Quit does not say quitting");
    std::thread::sleep(Duration::from_millis(800));
    let st = rig.client().status().expect("still answering during the linger");
    assert!(st.window.quitting);
    assert_ne!(st.room, "up", "the room was brought back while quitting");
    assert!(!st.voice.running, "voice was brought back while quitting");
    wait_for(20, "the session ends", || rig.session.try_wait().ok().flatten());
}


/// Who may hide the window: the kernel-reported process the session started, nobody else. A second
/// engine that inherited a window's environment (or `prim ctl`, or any other process) asking to hide
/// is told no, and that engine just exits (see `hide_window` in room_session.gd): only the window the
/// session started can move the session.
#[test]
fn hide_is_refused_from_any_process_but_the_window_the_session_started() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let _desk = Desktop::start(&bus);
    let rig = Rig::start_strict(dir, Some(&bus), &["--client=sleep", "--client-arg=600"]);
    rig.wait_tray(true);
    rig.show();
    rig.wait_client();
    rig.call(SessionRequest::WindowReport { visible: true });
    // From this test process, which is not the window: an error, not a status it could read as leave.
    let r = rig.client().call(&SessionRequest::HideWindow);
    assert!(r.is_err(), "a hide from a process that is not the window got a success reply: {r:?}");
    assert!(rig.status().window.want_visible, "a hide from a process that is not the window was accepted");
}

/// ... and accepted from the window process itself: here the window is `prim ctl session hide`
/// exec'd as the session's own child, so the peer the session sees is exactly its child.
#[test]
fn hide_is_accepted_from_the_window_the_session_started() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let _desk = Desktop::start(&bus);
    let script = "exec \"$PRIM_BIN\" ctl --socket \"$PRIM_SOCKET\" session hide";
    let rig = Rig::start_strict(dir, Some(&bus), &["--client=sh", "--client-arg=-c", &format!("--client-arg={script}")]);
    rig.wait_tray(true);
    rig.show();
    wait_for(15, "the window process asked to hide and was heard", || (!rig.status().window.want_visible).then_some(()));
    // It exited by itself after asking: expected, so nothing starts another.
    std::thread::sleep(Duration::from_secs(3));
    let w = rig.status().window;
    assert!(w.client_pid.is_none() && !w.want_visible, "{w:?}");
}

/// `prim open --wait` starts the session as its own child. If that session dies before the window
/// is shown, the launcher fails: it never starts a detached replacement and waits on nothing.
#[test]
fn a_wait_launcher_whose_session_dies_first_fails_and_starts_no_other() {
    let dir = tmp();
    std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let sweep = Sweep::new(dir.path());
    let mut open = open_cmd(dir.path(), &sock, true)
        .arg("--wait")
        .env("PRIM_OPEN_TEST_KILL_SESSION", "1")
        .spawn()
        .unwrap();
    let mut code = None;
    for _ in 0..200 {
        if let Some(st) = open.try_wait().unwrap() {
            code = Some(st);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    sweep.note();
    if code.is_none() {
        let _ = open.kill();
        let _ = open.wait();
    }
    let code = code.expect("the launcher is still waiting on a session that is gone");
    assert!(!code.success(), "the launcher reported success with no session");
    std::thread::sleep(Duration::from_secs(2));
    assert!(lock_holders(dir.path()).is_empty(), "a session was started to replace the dead one");
    assert!(!SessionClient::new(&sock).alive(), "something answers on the socket");
}


/// Plain `prim open` (a desktop entry, the friend build) is a tray app: its launcher exits and the
/// session stays; a second `prim open` shows the same window and starts nothing new.
#[test]
fn plain_open_leaves_the_session_up_and_a_second_open_raises_the_same_window() {
    let dir = tmp();
    std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let sweep = Sweep::new(dir.path());
    let st = open_cmd(dir.path(), &sock, true).status().unwrap();
    sweep.note();
    assert!(st.success(), "the first open failed");
    let sc = SessionClient::new(&sock);
    let first = sc.status().expect("the session outlives the launcher");
    let window = wait_for(15, "the window starts", || sc.status().ok().and_then(|s| s.window.client_pid));
    let holders = lock_holders(dir.path());
    assert_eq!(holders.len(), 1, "one session");
    let st = open_cmd(dir.path(), &sock, false).status().unwrap(); // no --client: it must not need one
    assert!(st.success(), "the second open failed");
    let again = sc.status().unwrap();
    assert_eq!(again.pid, first.pid, "a second session answers");
    assert_eq!(again.window.client_pid, Some(window), "the window was replaced, not raised");
    assert!(again.window.raise_seq > first.window.raise_seq, "the window was not asked to come forward");
    assert_eq!(lock_holders(dir.path()), holders, "something new started");
}

/// A `--solo` session has its room before anyone asks for one. The room belongs to the session, not
/// to the window: closing the window to the tray keeps it (same daemon), and the tray's Show starts
/// a new window into the same room, told that a room is up so it never shows a host/join screen.
#[test]
fn solo_room_at_start_survives_close_to_tray_and_show_starts_a_window_into_it() {
    let dir = tmp();
    let bus = Bus::start(dir.path());
    let _desk = Desktop::start(&bus);
    // The rig's own "Create" finds the room already there and waits for it (it does not found a second).
    let rig = Rig::start_with(dir, Some(&bus), &["--client=sleep", "--client-arg=600", "--solo"]);
    rig.wait_tray(true);
    let st = rig.status();
    assert!(st.solo && st.room == "up" && st.kind == "found", "no solo room at start: {st:?}");
    assert!(!rig.dir.path().join("room-state").exists(), "a second room was founded by the Create");
    let room_pid = st.room_pid.expect("the solo room's daemon");
    rig.show();
    let client = rig.wait_client();
    rig.call(SessionRequest::WindowReport { visible: true });
    let st = rig.call(SessionRequest::HideWindow);
    assert!(st.tray_live && !st.window.want_visible, "the hide is not in effect: {st:?}");
    wait_for(20, "the window process is ended", || pid_dead(client).then_some(()));
    let st = rig.status();
    assert_eq!((st.room.as_str(), st.room_pid), ("up", Some(room_pid)), "closing the window disturbed the solo room");
    rig.show();
    let again = rig.wait_client();
    assert_ne!(again, client);
    let st = rig.status();
    assert_eq!((st.room.as_str(), st.room_pid), ("up", Some(room_pid)), "Show replaced the solo room");
}
