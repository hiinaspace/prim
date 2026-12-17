//! A session started with `--solo` keeps you in a private room of your own: the room exists
//! before anyone asks for one, it listens on loopback only and talks to nobody until the first
//! invite, a video loads and plays in it with nobody else there, and leaving it, or a join that
//! fails, puts you back in one. Real processes: the session, its room daemon, `prim watch` with
//! a real mpv (`--vo=null --ao=null`). Nothing here uses the internet, a sound server or the
//! desktop's bus; every process dies with the test (parent-death signal, re-checked).

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::net::IpAddr;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use prim_client::session::{SessionClient, SessionRequest, SessionStatus};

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

/// A port the daemon will bind and peers will dial, so it must be known in advance. The daemon
/// binds UDP, so probe UDP (a TCP probe says nothing about who holds the UDP port). Another process
/// could still take it between the probe and the daemon's bind; where a test does not need the
/// number it passes port 0 instead.
fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The child dies with this test process, even when no destructor runs.
fn die_with_parent(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: getpid is async-signal-safe.
    let parent = unsafe { libc::getpid() };
    // SAFETY: only async-signal-safe calls between fork and exec.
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

/// A process this test started: killed and reaped when the test ends.
struct Reaped(Child);
impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
        || Command::new(tool).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
}

struct Solo {
    dir: tempfile::TempDir,
    sock: PathBuf,
    session: Child,
}

impl Drop for Solo {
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

impl Solo {
    /// A `--solo` session whose room daemon gets `daemon_args` (the test's network is loopback).
    fn start(dir: tempfile::TempDir, daemon_args: &str) -> Solo {
        Self::start_with(dir, daemon_args, &[], Stdio::null())
    }

    /// As `start`, with extra environment and a place for the session's stderr.
    fn start_with(dir: tempfile::TempDir, daemon_args: &str, env: &[(&str, &str)], stderr: Stdio) -> Solo {
        let sock = dir.path().join("run/room.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dir.path().join("xdg")).unwrap();
        // The test never reads or writes the user's own configuration, cache or data.
        for d in ["home", "config", "cache", "data"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let mut cmd = Command::new(PRIM);
        cmd.args(["session", "--no-voice", "--solo", "--socket"])
            .arg(&sock)
            .env("PRIM_BIN", PRIM)
            .env("PRIM_SESSION_DAEMON_ARGS", daemon_args)
            .env("XDG_STATE_HOME", dir.path().join("state"))
            .env("XDG_RUNTIME_DIR", dir.path().join("xdg"))
            .env("HOME", dir.path().join("home"))
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env("XDG_CACHE_HOME", dir.path().join("cache"))
            .env("XDG_DATA_HOME", dir.path().join("data"))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr);
        die_with_parent(&mut cmd);
        let session = cmd.spawn().unwrap();
        let s = Solo { dir, sock, session };
        wait_for(15, "the session answers", || s.client().status().ok());
        s
    }

    fn client(&self) -> SessionClient {
        let mut c = SessionClient::new(&self.sock);
        c.timeout = Duration::from_secs(30);
        c
    }

    fn status(&self) -> SessionStatus {
        self.client().status().expect("session status")
    }

    /// The solo room is up; its daemon's pid.
    fn wait_room(&self) -> u32 {
        wait_for(25, "the solo room is up", || {
            let st = self.client().status().ok()?;
            (st.room == "up" && st.kind == "found").then_some(st.room_pid?)
        })
    }

    fn ctl(&self, args: &[&str]) -> std::process::Output {
        Command::new(PRIM)
            .arg("ctl")
            .arg(format!("--socket={}", self.sock.display()))
            .args(args)
            .env("XDG_STATE_HOME", self.dir.path().join("state"))
            .env("XDG_RUNTIME_DIR", self.dir.path().join("xdg"))
            .output()
            .unwrap()
    }

    fn ctl_text(&self, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.ctl(args).stdout).to_string()
    }

    /// The current room's id (hex), as `prim ctl status` prints it.
    fn room_id(&self) -> String {
        self.ctl_text(&["status"]).lines().find_map(|l| l.strip_prefix("room ")?.split_whitespace().next().map(str::to_string)).unwrap_or_default()
    }

    fn me(&self) -> String {
        self.ctl_text(&["status"]).lines().find_map(|l| l.strip_prefix("me ")).unwrap_or("").trim().to_string()
    }

    fn members_online(&self) -> usize {
        self.ctl_text(&["status"]).lines().filter(|l| l.starts_with("member ") && l.contains("online=true")).count()
    }

    /// A solo room that is not the one with member key `old`.
    fn wait_new_room(&self, old: &str) -> String {
        wait_for(30, "a new solo room is up", || {
            let st = self.client().status().ok()?;
            if !(st.room == "up" && st.kind == "found") {
                return None;
            }
            let me = self.me();
            (!me.is_empty() && me != old).then_some(me)
        })
    }

    fn invite(&self) -> String {
        let o = self.ctl(&["invite"]);
        assert!(o.status.success(), "invite failed");
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// ---- sockets, from /proc -----------------------------------------------------------------

#[derive(Debug)]
struct Sock {
    proto: &'static str,
    local: (IpAddr, u16),
    remote: (IpAddr, u16),
}

fn parse_addr(s: &str) -> Option<(IpAddr, u16)> {
    let (ip, port) = s.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = match ip.len() {
        8 => IpAddr::from(u32::from_str_radix(ip, 16).ok()?.swap_bytes().to_be_bytes()),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                let w = u32::from_str_radix(&ip[i * 8..i * 8 + 8], 16).ok()?;
                b[i * 4..i * 4 + 4].copy_from_slice(&w.swap_bytes().to_be_bytes());
            }
            IpAddr::from(b)
        }
        _ => return None,
    };
    Some((ip, port))
}

/// Every internet-domain socket the process holds (by the inodes of its fds).
fn inet_sockets(pid: u32) -> Vec<Sock> {
    let mut inodes = std::collections::HashSet::new();
    for e in std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten() {
        if let Ok(l) = std::fs::read_link(e.path()) {
            if let Some(i) = l.to_string_lossy().strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')) {
                inodes.insert(i.to_string());
            }
        }
    }
    let mut out = vec![];
    for (file, proto) in [("tcp", "tcp"), ("tcp6", "tcp"), ("udp", "udp"), ("udp6", "udp")] {
        let Ok(t) = std::fs::read_to_string(format!("/proc/{pid}/net/{file}")) else { continue };
        for l in t.lines().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() > 9 && inodes.contains(f[9]) {
                if let (Some(local), Some(remote)) = (parse_addr(f[1]), parse_addr(f[2])) {
                    out.push(Sock { proto, local, remote });
                }
            }
        }
    }
    out
}

fn is_loopback(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback(),
        IpAddr::V6(a) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v| v.is_loopback()),
    }
}

// ---- the tests ---------------------------------------------------------------------------

/// The room exists before anyone asks for one: a session started `--solo` founds it by itself, with
/// one member, and says so.
#[test]
fn a_solo_session_has_a_room_of_one_before_anyone_asks() {
    let s = Solo::start(tmp(), "--relay=none");
    let st = s.status();
    assert!(st.solo, "the session does not say it is solo");
    assert!(matches!(st.room.as_str(), "starting" | "up"), "no room at start: {st:?}");
    s.wait_room();
    wait_for(10, "one online member", || (s.members_online() == 1).then_some(()));
    assert!(!s.me().is_empty());
    // Asking to host, as an older front end does, is the room already there, not a second room.
    let st = s.client().call(&SessionRequest::Create { name: "x".into(), args: vec![] }).unwrap();
    assert_eq!((st.room.as_str(), st.kind.as_str()), ("up", "found"));
    assert_eq!(st.room_pid, Some(s.status().room_pid.unwrap()));
}

/// An idle session is quiet: nothing the session itself does while nobody asks for anything (its
/// watchers of the room) may look like a client that cannot keep up. Bug: the watcher's probe
/// connected and hung up at once, and the daemon, finding the queue of that gone client closed,
/// logged "not keeping up; detaching it" twice a second for the whole session.
#[test]
fn an_idle_session_detaches_no_client() {
    let s = Solo::start(tmp(), "--relay=none");
    s.wait_room();
    std::thread::sleep(Duration::from_secs(10));
    let log = std::fs::read_to_string(s.dir.path().join("state/prim/session/room.log")).unwrap_or_default();
    let n = log.matches("not keeping up").count();
    assert_eq!(n, 0, "the daemon detached clients while idle ({n} times):\n{log}");
}

/// Before an invite the room listens on loopback only and holds no connection to anything (on its
/// default configuration it would also home on a relay and publish its address: that is covered
/// where the relay can be a listener of the test's own, `prim-room` tests/closed.rs); the first
/// invite opens it, at the address it was configured with (loopback here, so nothing reaches past
/// the machine), which the session learns from the daemon.
#[test]
fn the_solo_room_is_closed_to_the_network_until_the_first_invite() {
    let port = free_port();
    let s = Solo::start(tmp(), &format!("--relay=none --bind=127.0.0.1:{port}"));
    let pid = s.wait_room();
    // Sampled over the whole window: a probe socket can come and go between two looks.
    let end = Instant::now() + Duration::from_secs(2);
    let mut seen = 0;
    while Instant::now() < end {
        for k in inet_sockets(pid) {
            seen += 1;
            assert!(is_loopback(&k.local.0), "bound beyond loopback before any invite: {k:?}");
            assert!(k.remote.0.is_unspecified(), "connected out before any invite: {k:?}");
            assert_ne!(k.local.1, port, "listening on the configured address before any invite: {k:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(seen > 0, "the daemon holds no network socket at all: the probe sees nothing");
    assert!(s.status().solo);
    let _token = s.invite();
    // Open: the endpoint now holds its configured address, and the session says the room is no
    // longer the disposable one.
    wait_for(10, "the endpoint is open at its configured address", || {
        inet_sockets(pid).iter().any(|k| k.proto == "udp" && k.local == ("127.0.0.1".parse().unwrap(), port)).then_some(())
    });
    wait_for(10, "the session learns the room was promoted", || (!s.status().solo).then_some(()));
    for k in inet_sockets(pid) {
        assert!(is_loopback(&k.local.0), "opened beyond the configured loopback address: {k:?}");
    }
}

/// Invite, then join from a second client: the room that was alone takes a second member.
#[test]
fn invite_then_join_from_a_second_client_works() {
    let port = free_port();
    let s = Solo::start(tmp(), &format!("--relay=none --bind=127.0.0.1:{port}"));
    s.wait_room();
    let me = s.me();
    let token = s.invite();
    let dir = s.dir.path().join("joiner");
    std::fs::create_dir_all(&dir).unwrap();
    let mut j = Command::new(PRIM);
    j.args(["room", "join", &token, "--relay=none", "--bind=127.0.0.1:0"])
        .arg(format!("--peer-addr={me}=127.0.0.1:{port}"))
        .arg(format!("--socket={}", dir.join("room.sock").display()))
        .arg(format!("--state-dir={}", dir.join("state").display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    die_with_parent(&mut j);
    let _joiner = Reaped(j.spawn().unwrap());
    wait_for(40, "two online members", || (s.members_online() >= 2).then_some(()));
}

/// Leaving puts you back in a room of your own, a new one.
#[test]
fn leaving_returns_to_a_new_solo_room() {
    let s = Solo::start(tmp(), "--relay=none");
    s.wait_room();
    let old = s.me();
    s.client().call(&SessionRequest::Leave).unwrap();
    let new = s.wait_new_room(&old);
    assert_ne!(new, old);
}

/// A join whose token is no invite is refused before anything is given up: you stay in the very
/// room you were in (same member, same daemon), and are told why.
#[test]
fn a_malformed_invite_costs_nothing() {
    let s = Solo::start(tmp(), "--relay=none");
    let pid = s.wait_room();
    let old = s.me();
    let r = s.client().call(&SessionRequest::Join { token: "prim1notaninvite".into(), args: vec![] });
    assert!(r.is_err(), "a join with a bad token claimed success");
    let r = s.client().call(&SessionRequest::Resume { room: "ffffffffffffffffffffffffffffffff".into(), args: vec![] });
    assert!(r.is_err(), "resuming a room that is not saved claimed success");
    let st = s.status();
    assert_eq!((st.room.as_str(), st.kind.as_str(), st.room_pid, st.solo), ("up", "found", Some(pid), true), "{st:?}");
    assert_eq!(s.me(), old, "the room was replaced by a malformed invite");
}

/// Joining a room (a pending join counts) makes the room you are in an ordinary one: the session
/// is still solo (it will put you back in a room of your own) but `solo` is the CURRENT room's
/// property and is false. A second Join, a Resume or a Create does not touch it: no implicit leave.
#[test]
fn in_a_real_room_nothing_is_replaced_by_a_later_request() {
    let dir = tmp();
    let (token, _founder) = one_shot_invite(&dir, free_port());
    let s = Solo::start(dir, "--relay=none");
    s.wait_room();
    let st = s.client().call(&SessionRequest::Join { token, args: vec![] }).unwrap();
    assert_eq!(st.kind, "join");
    assert!(!st.solo && st.solo_mode, "{st:?}");
    let pid = st.room_pid;
    for req in [
        SessionRequest::Join { token: "prim1notaninvite".into(), args: vec![] },
        SessionRequest::Resume { room: "ffffffffffffffffffffffffffffffff".into(), args: vec![] },
        SessionRequest::Create { name: "x".into(), args: vec![] },
    ] {
        assert!(s.client().call(&req).is_err(), "{req:?} was taken in a real room");
        let st = s.status();
        assert_eq!((st.kind.as_str(), st.room_pid, st.solo), ("join", pid, false), "{req:?} disturbed the room: {st:?}");
    }
}

/// A founder with `--bind` whose one invite is returned, with the founder alive. The token is
/// valid until it is used.
fn one_shot_invite(dir: &tempfile::TempDir, port: u16) -> (String, Reaped) {
    let fdir = dir.path().join("founder");
    std::fs::create_dir_all(&fdir).unwrap();
    let fsock = fdir.join("room.sock");
    let mut f = Command::new(PRIM);
    f.args(["room", "found", "--relay=none"])
        .arg(format!("--bind=127.0.0.1:{port}"))
        .arg(format!("--socket={}", fsock.display()))
        .arg(format!("--state-dir={}", fdir.join("state").display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    die_with_parent(&mut f);
    let founder = Reaped(f.spawn().unwrap());
    wait_for(20, "the founder answers", || fsock.exists().then_some(()));
    let token = wait_for(20, "an invite", || {
        let o = Command::new(PRIM).arg("ctl").arg(format!("--socket={}", fsock.display())).arg("invite").output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    });
    (token, founder)
}

/// The inviter refuses the join (the invite is used up). With NO window attached (as when it is
/// hidden to the tray) the session itself puts you back in a room of your own, and records why.
#[test]
fn a_refused_join_returns_to_a_solo_room_with_no_window() {
    let dir = tmp();
    let port = free_port();
    let (token, _founder) = one_shot_invite(&dir, port);
    let fsock = dir.path().join("founder/room.sock");
    // Use the invite up with a plain joiner.
    let jdir = dir.path().join("joiner");
    std::fs::create_dir_all(&jdir).unwrap();
    let key = String::from_utf8_lossy(&Command::new(PRIM).arg("ctl").arg(format!("--socket={}", fsock.display())).arg("status").output().unwrap().stdout)
        .lines()
        .find_map(|l| l.strip_prefix("me ").map(|k| k.trim().to_string()))
        .unwrap();
    let mut j = Command::new(PRIM);
    j.args(["room", "join", &token, "--relay=none", "--bind=127.0.0.1:0"])
        .arg(format!("--peer-addr={key}=127.0.0.1:{port}"))
        .arg(format!("--socket={}", jdir.join("room.sock").display()))
        .arg(format!("--state-dir={}", jdir.join("state").display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    die_with_parent(&mut j);
    let _joiner = Reaped(j.spawn().unwrap());
    wait_for(40, "the first joiner is in", || {
        let o = Command::new(PRIM).arg("ctl").arg(format!("--socket={}", fsock.display())).arg("status").output().ok()?;
        (String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.starts_with("member ") && l.contains("online=true")).count() >= 2).then_some(())
    });

    let s = Solo::start(dir, "--relay=none");
    s.wait_room();
    let old = s.me();
    let peer = format!("--peer-addr={key}=127.0.0.1:{port}");
    s.client().call(&SessionRequest::Join { token, args: vec![peer] }).unwrap();
    // Nobody looks at the window: the session decides.
    let new = wait_for(40, "back in a room of one", || {
        let st = s.client().status().ok()?;
        if !(st.room == "up" && st.kind == "found" && st.solo) {
            return None;
        }
        let me = s.me();
        (!me.is_empty() && me != old).then_some(me)
    });
    assert_ne!(new, old);
    assert!(!s.status().refusal.is_empty(), "the session did not record why the join was refused");
}

/// A join that is waiting on a room nobody answers for is cancelled: the solo room comes back.
#[test]
fn cancelling_a_join_returns_to_a_solo_room() {
    let dir = tmp();
    // A founder that issues one invite and then goes away: the joiner has nobody to reach.
    let fdir = dir.path().join("founder");
    std::fs::create_dir_all(&fdir).unwrap();
    let fsock = fdir.join("room.sock");
    let mut f = Command::new(PRIM);
    f.args(["room", "found", "--relay=none", "--bind=127.0.0.1:0"])
        .arg(format!("--socket={}", fsock.display()))
        .arg(format!("--state-dir={}", fdir.join("state").display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    die_with_parent(&mut f);
    let mut founder = Reaped(f.spawn().unwrap());
    wait_for(20, "the founder answers", || fsock.exists().then_some(()));
    let token = wait_for(20, "an invite", || {
        let o = Command::new(PRIM).arg("ctl").arg(format!("--socket={}", fsock.display())).arg("invite").output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    });
    let _ = founder.0.kill();
    let _ = founder.0.wait();

    let s = Solo::start(dir, "--relay=none");
    s.wait_room();
    let old = s.me();
    let st = s.client().call(&SessionRequest::Join { token, args: vec![] }).unwrap();
    assert_eq!(st.kind, "join");
    s.client().call(&SessionRequest::Cancel).unwrap();
    s.wait_new_room(&old);
}

/// Whatever stops the implicit room from being founded (here the program that runs it is missing),
/// the session retries on one backoff (0.4 s doubling to 5 s), not on every supervision tick.
#[test]
fn founding_that_keeps_failing_backs_off() {
    let dir = tmp();
    let log = dir.path().join("session.err");
    let err = std::fs::File::create(&log).unwrap();
    let missing = dir.path().join("no-such-prim");
    let s = Solo::start_with(dir, "--relay=none", &[("PRIM_BIN", missing.to_str().unwrap())], Stdio::from(err));
    std::thread::sleep(Duration::from_secs(7));
    let n = std::fs::read_to_string(&log).unwrap().matches("could not found a solo room").count();
    drop(s);
    // 7 s: attempts at 0, 0.4, 1.2, 2.8, 6.0 s. Every 250 ms tick would be about 28.
    assert!((3..=7).contains(&n), "{n} founding attempts in 7 s");
}

/// Each launch gets a fresh room, and launches do not pile rooms up on disk.
#[test]
fn a_restart_is_a_fresh_room_and_leaves_nothing_behind() {
    let dir = tmp();
    let state = dir.path().join("state");
    let dir_of_runtime = dir.path().join("xdg");
    // Something that is not this session's, with the shape of a solo directory: never touched.
    let neighbour = dir_of_runtime.join("prim/solo-0123456789abcdef");
    std::fs::create_dir_all(&neighbour).unwrap();
    std::fs::write(neighbour.join("keep"), b"x").unwrap();
    let first;
    {
        let s = Solo::start(dir, "--relay=none");
        s.wait_room();
        first = s.me();
        // The room's state is in the runtime dir, which the OS cleans; nothing in the state home.
        let solo_dir = dir_of_runtime.join("prim");
        let mine = |d: &Path| std::fs::read_dir(d).map(|r| r.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("solo-")).count()).unwrap_or(0);
        assert_eq!(mine(&solo_dir), 2, "the neighbour and this session's room");
        assert!(!state.join("prim/solo").exists(), "solo state went to the state home");
        // Quit and start again in the same state directory.
        s.client().call(&SessionRequest::Quit).unwrap();
        let mut s = s;
        for _ in 0..100 {
            if matches!(s.session.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(mine(&solo_dir), 1, "the room's state outlived its session (or a neighbour went)");
        assert!(neighbour.join("keep").exists(), "a directory the session did not make was removed");
        // Same directories, new session.
        let dir = std::mem::replace(&mut s.dir, tmp());
        drop(s);
        let s2 = Solo::start(dir, "--relay=none");
        s2.wait_room();
        assert_ne!(s2.me(), first, "the old room came back");
        assert_eq!(mine(&solo_dir), 2, "one neighbour and this session's room");
        assert!(neighbour.join("keep").exists());
        assert!(!state.join("prim/rooms").exists(), "a room was left in the rooms directory");
    }
}

// ---- playback, alone ----------------------------------------------------------------------

struct Ipc {
    r: BufReader<UnixStream>,
    w: UnixStream,
    id: u64,
}

impl Ipc {
    fn connect(p: &Path) -> Ipc {
        wait_for(20, "mpv ipc", || (p.exists() && UnixStream::connect(p).is_ok()).then_some(()));
        let s = UnixStream::connect(p).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        Ipc { r: BufReader::new(s.try_clone().unwrap()), w: s, id: 1000 }
    }
    fn get(&mut self, prop: &str) -> Option<serde_json::Value> {
        self.id += 1;
        let line = format!("{}\n", serde_json::json!({"command": ["get_property", prop], "request_id": self.id}));
        self.w.write_all(line.as_bytes()).ok()?;
        loop {
            let mut l = String::new();
            self.r.read_line(&mut l).ok()?;
            let v: serde_json::Value = serde_json::from_str(&l).ok()?;
            if v["request_id"] == self.id {
                return (v["error"] == "success").then(|| v["data"].clone());
            }
        }
    }
}

/// S's acceptance case: Load a video in a session with nobody else, with no host or join step, and
/// it plays. The load goes through the same co-watch machine and room daemon the window uses;
/// the player is mpv with no output. The room has one member the whole time.
#[test]
fn a_video_loaded_alone_plays_with_no_host_or_join_step() {
    if !have("mpv") || !have("ffmpeg") {
        eprintln!("SKIP: needs mpv and ffmpeg");
        return;
    }
    let s = Solo::start(tmp(), "--relay=none");
    s.wait_room();
    let media = s.dir.path().join("t.mp4");
    let mut ff = Command::new("ffmpeg");
    ff.args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=25"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440", "-t", "30"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&media)
        .stdin(Stdio::null());
    die_with_parent(&mut ff); // it dies with the test, even when the test is killed
    let mut ff = Reaped(ff.spawn().unwrap());
    assert!(ff.0.wait().unwrap().success());
    let ipc_path = s.dir.path().join("mpv.sock");
    let mut w = Command::new(PRIM);
    w.arg("watch")
        .arg(format!("--socket={}", s.sock.display()))
        .arg(format!("--ipc={}", ipc_path.display()))
        .arg(&media)
        .env("PRIM_WATCH_MPV_ARGS", "--vo=null --ao=null")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    die_with_parent(&mut w);
    let _watch = Reaped(w.spawn().unwrap());
    let mut ipc = Ipc::connect(&ipc_path);
    let first = wait_for(40, "the video is playing", || {
        let paused = ipc.get("pause")?.as_bool()?;
        let pos = ipc.get("time-pos")?.as_f64()?;
        (!paused && pos > 0.2).then_some(pos)
    });
    std::thread::sleep(Duration::from_secs(2));
    let later = ipc.get("time-pos").and_then(|v| v.as_f64()).expect("a position");
    assert!(later > first + 1.0, "the video is not advancing: {first} then {later}");
    assert_eq!(s.members_online(), 1, "the room was not alone");
}

/// The first invite makes the room an ordinary one: it is kept in the rooms directory (the runtime
/// directory the solo room started in is gone), a later Join is refused like any join in a room
/// ("leave it first") and costs nothing, and after the session quits `resume` brings the same room
/// back with the same keyholder authority.
#[test]
fn an_invited_room_is_kept_joins_are_refused_and_it_resumes() {
    let dir = tmp();
    let (other, _founder) = one_shot_invite(&dir, free_port());
    let state = dir.path().join("state");
    let runtime = dir.path().join("xdg/prim");
    let port = free_port();
    let args = format!("--relay=none --bind=127.0.0.1:{port}");
    let mut s = Solo::start(dir, &args);
    let pid = s.wait_room();
    let (id, me) = (s.room_id(), s.me());
    assert!(!id.is_empty() && s.status().solo);
    let solo_dirs = |d: &Path| std::fs::read_dir(d).map(|r| r.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("solo-")).count()).unwrap_or(0);
    assert_eq!(solo_dirs(&runtime), 1);
    assert!(!state.join("prim/rooms").exists());

    let token = s.invite();
    wait_for(10, "the session learns the room was promoted", || (!s.status().solo).then_some(()));
    assert!(state.join("prim/rooms").join(&id).join("room.bin").is_file(), "the invited room is not in the rooms directory");
    assert_eq!(solo_dirs(&runtime), 0, "the unused runtime directory was left");

    // As in any room: a valid Join is refused, and nothing is disturbed.
    let e = s.client().call(&SessionRequest::Join { token: other, args: vec![] }).unwrap_err().to_string();
    assert!(e.contains("leave it first"), "{e}");
    let st = s.status();
    assert_eq!((st.room.as_str(), st.kind.as_str(), st.room_pid, st.solo), ("up", "found", Some(pid), false), "{st:?}");
    assert_eq!((s.room_id(), s.me()), (id.clone(), me.clone()));
    assert!(!token.is_empty());

    // Quit; the saved room is the one that was invited.
    s.client().call(&SessionRequest::Quit).unwrap();
    for _ in 0..100 {
        if matches!(s.session.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(state.join("prim/rooms").join(&id).join("room.bin").is_file(), "quitting lost the invited room");
    let dir = std::mem::replace(&mut s.dir, tmp());
    drop(s);
    let s2 = Solo::start(dir, &args);
    s2.wait_room();
    assert_ne!(s2.me(), me, "a fresh solo room is a different member");
    s2.client().call(&SessionRequest::Resume { room: id.clone(), args: vec![] }).unwrap();
    wait_for(30, "the invited room is back", || (s2.room_id() == id).then_some(()));
    assert_eq!(s2.me(), me, "the resumed room is another member");
    let line = format!("member {me} keyholder=true");
    wait_for(10, "the resumed member is keyholder", || s2.ctl_text(&["status"]).contains(&line).then_some(()));
    assert!(!s2.status().solo, "a resumed room is an ordinary room");
}
