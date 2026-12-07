//! `prim ctl --expect-pid PID`: a command meant for a process this program started and checked
//! is refused, before a byte is sent, if another process serves the endpoint.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use prim_client::session::SessionClient;

const PRIM: &str = env!("CARGO_BIN_EXE_prim");

/// Kills and reaps its child when the test ends, however it ends.
struct Reaped(Child);
impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ctl(sock: &std::path::Path, state: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(PRIM)
        .arg("ctl")
        .arg(format!("--socket={}", sock.display()))
        .args(args)
        .env("XDG_STATE_HOME", state)
        .env("LOCALAPPDATA", state)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn a_quit_bound_to_another_pid_is_refused_and_the_session_stays_up() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let state = dir.path().join("state");
    let session = Command::new(PRIM)
        .args(["session", "--socket"])
        .arg(&sock)
        .env("XDG_STATE_HOME", &state)
        .env("LOCALAPPDATA", &state)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = session.id();
    let _session = Reaped(session);
    let sc = SessionClient::new(&sock);
    let end = Instant::now() + Duration::from_secs(20);
    while sc.status().is_err() {
        assert!(Instant::now() < end, "the session did not come up");
        std::thread::sleep(Duration::from_millis(100));
    }
    // Another pid: refused, and the session was not told to quit.
    let wrong = (pid + 1).to_string();
    let out = ctl(&sock, &state, &["--expect-pid", &wrong, "session", "quit"]);
    assert!(!out.status.success(), "a quit for another pid was accepted");
    std::thread::sleep(Duration::from_millis(500));
    assert!(sc.status().is_ok(), "the session was quit by a command bound to another pid");
    // The right pid: served, and the quit works.
    let right = pid.to_string();
    let out = ctl(&sock, &state, &["--expect-pid", &right, "session", "status"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = ctl(&sock, &state, &["--expect-pid", &right, "session", "quit"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let end = Instant::now() + Duration::from_secs(15);
    while sc.status().is_ok() {
        assert!(Instant::now() < end, "the session did not stop on a bound quit");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Every `ctl` subcommand binds its connection, not only `session`: chat and voice used to
/// return before `--expect-pid` was read. A listener in this test records every byte any
/// connection sends it; this process is the pid that serves it.
#[cfg(unix)]
#[test]
fn chat_and_voice_bound_to_another_pid_are_refused_and_deliver_nothing() {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("run/room.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let state = dir.path().join("state");
    let listener = UnixListener::bind(&sock).unwrap();
    let received = Arc::new(AtomicUsize::new(0));
    let r = received.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { break };
            let r = r.clone();
            std::thread::spawn(move || {
                c.set_read_timeout(Some(Duration::from_secs(3))).ok();
                let mut buf = [0u8; 4096];
                while let Ok(n) = c.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    r.fetch_add(n, Ordering::SeqCst);
                }
            });
        }
    });
    let cmds: [&[&str]; 4] = [
        &["chat", "send", "hi"],
        &["chat", "tail", "--timeout", "1"],
        &["voice", "deafen"],
        &["voice", "mute"],
    ];
    // Control: bound to the right pid, the listener does see bytes, so a zero below means
    // refused before a byte was sent, not "this command never writes".
    let me = std::process::id().to_string();
    let _ = ctl(&sock, &state, &["--expect-pid", &me, "chat", "send", "hi"]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(received.load(Ordering::SeqCst) > 0, "the listener saw nothing from a correctly bound chat send");
    received.store(0, Ordering::SeqCst);

    let wrong = (std::process::id() + 1).to_string();
    for cmd in cmds {
        let mut args = vec!["--expect-pid", wrong.as_str()];
        args.extend_from_slice(cmd);
        let out = ctl(&sock, &state, &args);
        assert!(!out.status.success(), "{cmd:?} for another pid was accepted");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("delivered"),
            "{cmd:?} reported a delivery"
        );
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(received.load(Ordering::SeqCst), 0, "bytes reached a server that was not the expected process");
}
