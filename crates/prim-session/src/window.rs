//! The room window, as the session sees it (round T1).
//!
//! The session is the app root (S, 2026-12-06): the window client (Godot) is its child when
//! the session started it, and dies with it. The client may also be one the session did not
//! start (`tools/run-client`, a test): then it is known only by its reports. Either way the
//! protocol is the same:
//!
//! - the session holds what it *wants* (`want_visible`): Show sets it, Hide clears it;
//! - the client asks about it about 5 times a second while hidden (`WindowReport`) and
//!   shows or hides itself to match; every report is also proof that it is alive;
//! - a client that is gone (the child exited, or no report for [`SEEN_FOR`]) is simply gone:
//!   the call goes on, and Show starts a new one when the session was told how.

use std::time::{Duration, Instant};

pub use prim_client::session::ClientLaunch;
use prim_client::session::WindowStatus;
use prim_sys::proc::Child;

use crate::procs;

/// How long after its last report a client we did not start still counts as running.
pub const SEEN_FOR: Duration = Duration::from_secs(3);

pub struct Window {
    launch: Option<ClientLaunch>,
    /// The room socket this session serves: the window it starts must use the same one.
    room_socket: std::path::PathBuf,
    child: Option<Child>,
    want_visible: bool,
    visible: bool,
    seen: Option<Instant>,
    raise_seq: u32,
}

impl Window {
    pub fn new(launch: Option<ClientLaunch>, room_socket: std::path::PathBuf) -> Window {
        // A window is wanted until somebody hides it.
        Window { launch, room_socket, child: None, want_visible: true, visible: false, seen: None, raise_seq: 0 }
    }

    /// Is `pid` the window process this session started?
    pub fn is_child(&self, pid: u32) -> bool {
        self.child.as_ref().is_some_and(|c| c.id() == pid)
    }

    pub fn client_alive(&self) -> bool {
        self.child.is_some() || self.seen.is_some_and(|t| t.elapsed() < SEEN_FOR)
    }

    pub fn status(&self) -> WindowStatus {
        WindowStatus {
            want_visible: self.want_visible,
            visible: self.visible && self.client_alive(),
            client_alive: self.client_alive(),
            client_pid: self.child.as_ref().map(|c| c.id()),
            can_launch: self.launch.is_some(),
            raise_seq: self.raise_seq,
            quitting: false,
        }
    }

    /// Notice a client child that exited (crashed, was killed, or was closed from outside).
    /// True when the window's process was found to have ended just now.
    pub fn poll(&mut self) -> bool {
        if let Some(c) = &mut self.child {
            if matches!(c.try_wait(), Ok(Some(_)) | Err(_)) {
                self.child = None;
                self.visible = false;
                self.seen = None;
                return true;
            }
        }
        false
    }

    /// Show the window: start the client if none runs, else ask it to come back (or to the
    /// front, when it is showing already).
    pub fn show(&mut self, launch: Option<ClientLaunch>) -> Result<(), String> {
        self.poll();
        self.want_visible = true;
        if self.client_alive() {
            self.raise_seq = self.raise_seq.wrapping_add(1);
            return Ok(());
        }
        if launch.is_some() {
            self.launch = launch;
        }
        let Some(l) = &self.launch else {
            return Err("no window is running, and this session was not told how to start one (start Prim with `prim play`)".into());
        };
        let child = procs::spawn_client(&l.exe, &l.args, l.cwd.as_deref(), &self.room_socket).map_err(|e| format!("could not start the window: {e}"))?;
        self.child = Some(child);
        self.visible = false; // until it says so
        self.seen = None;
        Ok(())
    }

    pub fn hide(&mut self) {
        self.want_visible = false;
    }

    /// The client's own report (and proof of life).
    pub fn report(&mut self, visible: bool) {
        self.visible = visible;
        self.seen = Some(Instant::now());
    }

    /// End the client this session started (Quit). One we did not start is left to its own
    /// end: the session is going away and it will find out.
    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.visible = false;
    }
}
