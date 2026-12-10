//! The room daemon as a child of the session: start it, notice when it is up or gone,
//! stop it with a protocol request (not signals). The daemon is the session's child and
//! dies with it; the session never takes over, or stops, a daemon it did not start.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
    /// Set by the watcher of a join (see `watch_refusal`) when the inviter refused us, with why.
    refused: Arc<Mutex<Option<(String, Instant)>>>,
    watch_stop: Option<Arc<AtomicBool>>,
    /// Set from the daemon's own status (`promoted`): the room it runs has been invited from and
    /// is kept like any room. Whoever sent the Invite, this is where the session learns of it.
    promoted: Arc<AtomicBool>,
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
            refused: Arc::new(Mutex::new(None)),
            watch_stop: None,
            promoted: Arc::new(AtomicBool::new(false)),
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
    pub fn kind_name(&self) -> &'static str {
        self.kind
    }
    /// Why the inviter refused the join this room is making, once it has said so.
    pub fn refused(&self) -> Option<String> {
        self.refused.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.0.clone())
    }
    /// How long ago it said so.
    pub fn refused_for(&self) -> Duration {
        self.refused.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(Duration::ZERO, |r| r.1.elapsed())
    }
    fn stop_watch(&mut self) {
        if let Some(f) = self.watch_stop.take() {
            f.store(true, Ordering::SeqCst);
        }
        *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.promoted.store(false, Ordering::SeqCst);
    }

    /// The daemon has said (in its status) that its room was invited from and is persisted.
    pub fn promoted(&self) -> bool {
        self.promoted.load(Ordering::SeqCst)
    }

    /// Ask the daemon now, not at the watcher's next poll: a request that is about to replace the
    /// implicit room must not race a promotion the watcher has not seen yet.
    pub fn sync_promoted(&self, sock: &Path) -> bool {
        if self.promoted() {
            return true;
        }
        let Some(pid) = self.pid() else { return false };
        if !alive(sock) {
            return false;
        }
        if ask_promoted(sock, pid) == Some(true) {
            self.promoted.store(true, Ordering::SeqCst);
            return true;
        }
        false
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
        let (kind_name, head) = mode_args(&kind);
        self.kind = kind_name;
        let mut args: Vec<String> = vec!["room".into()];
        args.extend(head);
        args.push(format!("--socket={}", sock.display()));
        // The realtime voice lane exists on Linux only so far (W2 brings it to Windows).
        if cfg!(unix) {
            args.push(format!("--rt-socket={}", paths::rt_socket(sock).display()));
        }
        args.extend(tail_args(extra));
        let child = procs::spawn_tied(&args, "room.log").map_err(|e| format!("spawn prim room: {e}"))?;
        self.stop_watch();
        if self.kind == "join" {
            let stop = Arc::new(AtomicBool::new(false));
            self.watch_stop = Some(stop.clone());
            watch_refusal(sock.to_path_buf(), child.id(), stop, self.refused.clone());
        }
        if self.kind == "found" {
            let stop = Arc::new(AtomicBool::new(false));
            self.watch_stop = Some(stop.clone());
            watch_promotion(sock.to_path_buf(), child.id(), stop, self.promoted.clone());
        }
        self.child = Some(child);
        self.phase = Phase::Starting;
        self.started = Instant::now();
        Ok(())
    }

    /// Notice the daemon coming up, exiting, or never starting.
    pub fn poll(&mut self, sock: &Path) {
        if let Some(c) = &mut self.child {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                if let Some(f) = self.watch_stop.take() {
                    f.store(true, Ordering::SeqCst);
                }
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
        self.stop_watch();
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
        self.stop_watch();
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

/// The mode and target part of the room daemon's command line (after `prim room`).
fn mode_args(kind: &RoomKind) -> (&'static str, Vec<String>) {
    match kind {
        RoomKind::Found { name } => {
            let mut a = vec!["found".to_string()];
            let n = clip(name.trim(), 64);
            if !n.is_empty() {
                a.push(format!("--meta={n}"));
            }
            ("found", a)
        }
        RoomKind::Join(t) => ("join", vec!["join".into(), t.clone()]),
        RoomKind::Resume(h) => ("resume", vec!["resume".into(), h.clone()]),
    }
}

/// The caller's extra arguments, then the ones the environment appends.
fn tail_args(extra: Vec<String>) -> Vec<String> {
    tail_args_from(extra, |v| std::env::var(v).ok())
}

fn tail_args_from(extra: Vec<String>, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut a = extra;
    for var in ["PRIM_SESSION_DAEMON_ARGS", "PRIM_UI_DAEMON_ARGS"] {
        if let Some(extra) = env(var) {
            a.extend(extra.split_whitespace().map(str::to_string));
            break;
        }
    }
    a
}

/// What the room daemon would say about this start before it creates anything, asked of the
/// daemon's own parser and preflight on the same argument list it will be given (the caller's
/// extras and the environment's included).
pub(crate) fn preflight(kind: &RoomKind, extra: &[String]) -> Result<(), String> {
    preflight_with(kind, extra, |v| std::env::var(v).ok())
}

pub(crate) fn preflight_with(kind: &RoomKind, extra: &[String], env: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    let mut a = mode_args(kind).1;
    a.extend(tail_args_from(extra.to_vec(), env));
    prim_room::daemon::preflight_args(a).map_err(|e| e.to_string())
}

/// One read of the daemon's status: has its room been promoted (invited from, persisted)? `None`
/// when it cannot be asked.
fn ask_promoted(sock: &Path, pid: u32) -> Option<bool> {
    let c = Client::start(LocalTransport::new(sock).expecting(pid));
    let until = Instant::now() + Duration::from_secs(1);
    while !c.is_connected() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !c.is_connected() {
        return None;
    }
    match c.call(|req| Request::Status { req }, Duration::from_secs(2)) {
        Ok(ReplyJson::Status { status }) => prim_client::wire::StatusJson::from_value(&status).map(|st| st.promoted),
        _ => None,
    }
}

/// While the room is one this session founded, read the daemon's status until it says the room
/// was promoted, so the session stops treating it as disposable.
fn watch_promotion(sock: std::path::PathBuf, pid: u32, stop: Arc<AtomicBool>, out: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new().name("promote-watch".into()).spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
            // No separate `alive` probe first: a bare connect-and-leave is one more client the
            // daemon attaches and detaches each beat, and `ask_promoted` finds out by itself.
            if ask_promoted(&sock, pid) == Some(true) {
                if !stop.load(Ordering::SeqCst) {
                    out.store(true, Ordering::SeqCst);
                }
                return;
            }
        }
    });
}

/// While a join is pending, ask the daemon we started for its status until it says the inviter
/// refused (or the join went through, or the daemon is gone), so the supervisor can return to the
/// implicit room without any window. The daemon reports the refusal in its status; this is the
/// same read the window makes.
fn watch_refusal(sock: std::path::PathBuf, pid: u32, stop: Arc<AtomicBool>, out: Arc<Mutex<Option<(String, Instant)>>>) {
    let _ = std::thread::Builder::new().name("join-watch".into()).spawn(move || {
        let pause = || std::thread::sleep(Duration::from_millis(300));
        while !stop.load(Ordering::SeqCst) {
            pause();
            let c = Client::start(LocalTransport::new(&sock).expecting(pid));
            let until = Instant::now() + Duration::from_secs(1);
            while !c.is_connected() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            while c.is_connected() && !stop.load(Ordering::SeqCst) {
                if let Ok(ReplyJson::Status { status }) = c.call(|req| Request::Status { req }, Duration::from_secs(2)) {
                    if let Some(st) = prim_client::wire::StatusJson::from_value(&status) {
                        if st.join == "refused" {
                            let why = st.join_refused.unwrap_or_else(|| "refused".into());
                            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((why, Instant::now()));
                            return;
                        }
                        if st.room.is_some() && st.join != "pending" {
                            return; // in: nothing left to watch
                        }
                    }
                }
                pause();
            }
        }
    });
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
