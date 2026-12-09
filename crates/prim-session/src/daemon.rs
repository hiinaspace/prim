//! The room daemon as a child of the session: start it, notice when it is up or gone,
//! stop it with a protocol request (not signals). The daemon is the session's child and
//! dies with it; the session never takes over, or stops, a daemon it did not start.

use std::path::Path;
use prim_sys::proc::Child;
use std::time::{Duration, Instant};

use prim_client::chat::clip;
use prim_client::client::Client;
use prim_client::paths;
use prim_client::transport::LocalTransport;
use prim_client::wire::{ReplyJson, Request};

use crate::procs;

#[derive(Clone, Debug)]
pub enum RoomKind {
    Found { name: String },
    Join(String),
    Resume(String),
}

enum Phase {
    None,
    Starting,
    Up,
    Failed(String),
}

pub struct Room {
    started_any: bool,
    phase: Phase,
    kind: &'static str,
    child: Option<Child>,
    started: Instant,
}

pub fn alive(sock: &Path) -> bool {
    prim_sys::ipc::alive(sock)
}

impl Room {
    pub fn new() -> Room {
        Room {
            started_any: false,
            phase: Phase::None,
            kind: "",
            child: None,
            started: Instant::now(),
        }
    }

    pub fn phase(&self) -> &'static str {
        match self.phase {
            Phase::None => "none",
            Phase::Starting => "starting",
            Phase::Up => "up",
            Phase::Failed(_) => "failed",
        }
    }
    pub fn error(&self) -> &str {
        match &self.phase {
            Phase::Failed(e) => e,
            _ => "",
        }
    }
    /// The daemon process this session started, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.id())
    }
    /// True once this session has started a room daemon (whatever became of it).
    pub fn ever_started(&self) -> bool {
        self.started_any
    }
    pub fn kind_name(&self) -> &'static str {
        self.kind
    }

    pub fn start(&mut self, kind: RoomKind, extra: Vec<String>, sock: &Path) -> Result<(), String> {
        if self.child.is_some() || matches!(self.phase, Phase::Starting) {
            return Err("a room is already running; leave it first".into());
        }
        if alive(sock) {
            // Not ours: a daemon started by hand, or by an older session that has since
            // died without it. The session never adopts or stops one.
            return Err("a room daemon this session did not start is answering on the room socket; stop it first".into());
        }
        let mut args: Vec<String> = vec!["room".into()];
        self.kind = match &kind {
            RoomKind::Found { name } => {
                args.push("found".into());
                let n = clip(name.trim(), 64);
                if !n.is_empty() {
                    args.push(format!("--meta={n}"));
                }
                "found"
            }
            RoomKind::Join(t) => {
                args.extend(["join".into(), t.clone()]);
                "join"
            }
            RoomKind::Resume(h) => {
                args.extend(["resume".into(), h.clone()]);
                "resume"
            }
        };
        args.push(format!("--socket={}", sock.display()));
        // The realtime voice lane exists on Linux only so far (W2 brings it to Windows).
        if cfg!(unix) {
            args.push(format!("--rt-socket={}", paths::rt_socket(sock).display()));
        }
        args.extend(extra);
        for var in ["PRIM_SESSION_DAEMON_ARGS", "PRIM_UI_DAEMON_ARGS"] {
            if let Ok(extra) = std::env::var(var) {
                args.extend(extra.split_whitespace().map(str::to_string));
                break;
            }
        }
        let child = procs::spawn_tied(&args, "room.log").map_err(|e| format!("spawn prim room: {e}"))?;
        self.child = Some(child);
        self.started_any = true;
        self.phase = Phase::Starting;
        self.started = Instant::now();
        Ok(())
    }

    /// Notice the daemon coming up, exiting, or never starting.
    pub fn poll(&mut self, sock: &Path) {
        if let Some(c) = &mut self.child {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                self.phase = if matches!(self.phase, Phase::Starting) {
                    Phase::Failed(format!("prim room exited ({st}): {}", procs::last_log_line("room.log")))
                } else {
                    Phase::None
                };
                return;
            }
        }
        if matches!(self.phase, Phase::Starting) {
            if alive(sock) {
                self.phase = Phase::Up;
            } else if self.started.elapsed() > Duration::from_secs(25) {
                self.abort();
                self.phase = Phase::Failed("prim room did not start in time".into());
            }
        }
    }

    pub fn abort(&mut self) {
        if let Some(mut c) = self.child.take() {
            procs::terminate(c.id() as i32);
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
        self.phase = Phase::None;
    }

    /// Ask the daemon we started to stop (the `Shutdown` request), waiting for the socket
    /// to go. Falls back to a terminate on the child. Does nothing to a daemon that is not
    /// ours.
    pub fn stop(&mut self, sock: &Path) {
        let Some(mut c) = self.child.take() else {
            self.phase = Phase::None;
            return;
        };
        // The command goes only to the process we started: the connection is refused unless
        // the kernel says that exact process serves the endpoint. A daemon that took the
        // name after ours exited is never sent anything.
        if c.try_wait().ok().flatten().is_none() && alive(sock) {
            let client = Client::start(LocalTransport::new(sock).expecting(c.id()));
            let deadline = Instant::now() + Duration::from_secs(2);
            while !client.is_connected() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if client.is_connected() {
                let _ = client.call(|req| Request::Shutdown { req }, Duration::from_secs(3));
            }
            drop(client);
            let deadline = Instant::now() + Duration::from_secs(5);
            while c.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        if c.try_wait().ok().flatten().is_none() {
            procs::terminate(c.id() as i32);
        }
        std::thread::spawn(move || {
            let _ = c.wait();
        });
        self.phase = Phase::None;
    }

    /// Tell the room we are leaving (so others see it), then stop the daemon.
    pub fn leave_and_stop(&mut self, sock: &Path) {
        if let Some(child) = self.child.as_mut() {
            if child.try_wait().ok().flatten().is_none() && alive(sock) {
                let c = Client::start(LocalTransport::new(sock).expecting(child.id()));
                let deadline = Instant::now() + Duration::from_secs(2);
                while !c.is_connected() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if c.is_connected() {
                    if let Ok(ReplyJson::Ok) = c.call(|req| Request::Leave { req }, Duration::from_secs(3)) {
                        // Give the goodbye a moment to go out before the daemon stops.
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        }
        self.stop(sock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A same-user process that is not our child owns the room endpoint. Quitting the session
    /// (stop) or leaving (leave_and_stop) must not send it a single byte, and the child we did
    /// start is still ended.
    fn foreign_server(name: &str) -> (std::path::PathBuf, Arc<AtomicUsize>) {
        let d = std::env::temp_dir().join(format!("prim-daemon-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let sock = d.join("room.sock");
        let l = prim_sys::ipc::bind(&sock).unwrap();
        let bytes = Arc::new(AtomicUsize::new(0));
        let n = bytes.clone();
        std::thread::spawn(move || {
            while let Ok((mut s, _)) = l.accept() {
                let n = n.clone();
                std::thread::spawn(move || {
                    let mut b = [0u8; 256];
                    while let Ok(k) = s.read(&mut b) {
                        if k == 0 {
                            break;
                        }
                        n.fetch_add(k, Ordering::SeqCst);
                    }
                });
            }
        });
        (sock, bytes)
    }

    /// The helper is tied to this test process (it dies with it), and `stop` ends it; no guard
    /// by pid is kept, because `Room` reaps the child and the pid could then be recycled.
    fn sleeper() -> Child {
        let s = prim_sys::proc::Spawn::new(std::env::current_exe().unwrap())
            .args(["--exact", "daemon::tests::sleep_role", "--nocapture"])
            .env("PRIM_DAEMON_TEST_SLEEP", "1");
        prim_sys::proc::spawn_tied(s).unwrap()
    }

    #[test]
    fn sleep_role() {
        if std::env::var_os("PRIM_DAEMON_TEST_SLEEP").is_some() {
            std::thread::sleep(Duration::from_secs(120));
        }
    }

    fn gone(pid: u32) -> bool {
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            if prim_sys::proc::start_token(pid).is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn room_with(child: Child) -> (Room, u32) {
        let id = child.id();
        let mut r = Room::new();
        r.child = Some(child);
        (r, id)
    }

    #[test]
    fn stop_sends_nothing_to_a_daemon_it_did_not_start() {
        let (sock, bytes) = foreign_server("stop");
        let c = sleeper();
        let (mut room, pid) = room_with(c);
        room.stop(&sock);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(bytes.load(Ordering::SeqCst), 0, "the shutdown went to a process that is not our child");
        assert!(gone(pid), "the child we started was not ended");
    }

    #[test]
    fn leave_and_stop_sends_nothing_to_a_daemon_it_did_not_start() {
        let (sock, bytes) = foreign_server("leave");
        let c = sleeper();
        let (mut room, pid) = room_with(c);
        room.leave_and_stop(&sock);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(bytes.load(Ordering::SeqCst), 0, "leave/shutdown went to a process that is not our child");
        assert!(gone(pid), "the child we started was not ended");
    }

    #[test]
    fn stop_does_not_message_the_endpoint_when_the_child_is_already_gone() {
        let (sock, bytes) = foreign_server("gone");
        let mut c = sleeper();
        c.kill().unwrap();
        let _ = c.wait();
        let (mut room, _) = room_with(c);
        room.stop(&sock);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(bytes.load(Ordering::SeqCst), 0);
    }
}
