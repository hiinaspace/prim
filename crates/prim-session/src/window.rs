//! The room window, as the session sees it (round T1).
//!
//! The session is the app root (S, 2026-12-06): the window client (Godot) is its child when
//! the session started it, and dies with it. The client may also be one the session did not
//! start (`tools/run-client`, a pair window): then it is known only by its reports.
//!
//! What the window should be doing is decided by the pure transition function in `lifecycle`;
//! this type holds the process and the clocks and performs the window's own effects (start,
//! kill, the hide grace). Closing the window with a live tray *ends* the engine (S, 2026-12-08):
//! the session keeps the room, voice and the tray, and Show starts a new engine that rejoins.
//!
//! - a client the session started that is gone (exited, crashed, was killed) is simply gone: the
//!   call goes on, nothing starts by itself, and Show starts a new one;
//! - a client it did not start that has not reported for [`SEEN_FOR`] is gone too.

use std::time::{Duration, Instant};

pub use prim_client::session::ClientLaunch;
use prim_client::session::WindowStatus;
use prim_sys::proc::Child;

use crate::lifecycle::{step, Effect, Event, Life, Proc, Want};
use crate::procs;

/// How long after its last report a client we did not start still counts as running.
pub const SEEN_FOR: Duration = Duration::from_secs(3);

/// How long a window that asked to hide may take to exit by itself before the session ends it.
pub const HIDE_GRACE: Duration = Duration::from_secs(5);

pub struct Window {
    launch: Option<ClientLaunch>,
    /// The room socket this session serves: the window it starts must use the same one.
    room_socket: std::path::PathBuf,
    child: Option<Child>,
    life: Life,
    visible: bool,
    seen: Option<Instant>,
    /// When the window process that asked to hide was told to go, and which process it was.
    hide_at: Option<(Instant, u32)>,
    /// A room is up or starting in this session (told to the window it starts).
    room_up: bool,
}

impl Window {
    pub fn new(launch: Option<ClientLaunch>, room_socket: std::path::PathBuf) -> Window {
        Window { launch, room_socket, child: None, life: Life::new(), visible: false, seen: None, hide_at: None, room_up: false }
    }

    /// Is `pid` the window process this session started?
    pub fn is_child(&self, pid: u32) -> bool {
        self.child.as_ref().is_some_and(|c| c.id() == pid)
    }

    /// Was `pid` the window process that was just hidden (it may still be on its way out)?
    pub fn is_hidden_window(&self, pid: u32) -> bool {
        self.hide_at.is_some_and(|(_, p)| p == pid)
    }

    pub fn set_room_up(&mut self, up: bool) {
        self.room_up = up;
    }

    pub fn can_launch(&self) -> bool {
        self.launch.is_some()
    }

    pub fn set_launch(&mut self, launch: Option<ClientLaunch>) {
        if launch.is_some() {
            self.launch = launch;
        }
    }

    pub fn life(&self) -> Life {
        self.life
    }

    pub fn client_alive(&self) -> bool {
        self.child.is_some() || (self.life.proc == Proc::Foreign && self.seen.is_some_and(|t| t.elapsed() < SEEN_FOR))
    }

    pub fn status(&self) -> WindowStatus {
        WindowStatus {
            want_visible: self.life.want != Want::Hidden,
            visible: self.visible && self.client_alive(),
            client_alive: self.client_alive(),
            client_pid: self.child.as_ref().map(|c| c.id()),
            can_launch: self.launch.is_some(),
            raise_seq: self.life.raise_seq,
            quitting: false,
        }
    }

    /// Feed one event through the transition function and perform the window's own effects.
    /// What is left (leave the room, stop everything, an error for the caller) is for the caller.
    pub fn apply(&mut self, ev: Event) -> Applied {
        let mut out = Applied::default();
        let mut queue = vec![ev];
        while let Some(ev) = queue.pop() {
            let (life, effects) = step(self.life, ev);
            self.life = life;
            for fx in effects {
                match fx {
                    Effect::SpawnWindow => {
                        if let Err(e) = self.spawn() {
                            out.error = Some(e);
                            queue.push(Event::SpawnFailed { unreachable: ev == Event::TrayLost });
                        }
                    }
                    Effect::KillWindow => self.kill(),
                    Effect::ArmHideGrace => {
                        self.visible = false;
                        if let Some(c) = &self.child {
                            self.hide_at = Some((Instant::now(), c.id()));
                        }
                    }
                    Effect::Reject(m) => out.error = Some(m.to_string()),
                    Effect::LeaveRoom | Effect::StopAll => out.rest.push(fx),
                }
            }
        }
        out
    }

    fn spawn(&mut self) -> Result<(), String> {
        let Some(l) = &self.launch else {
            return Err("no window is running, and this session was not told how to start one (start Prim with `prim play`)".into());
        };
        let child = procs::spawn_client(&l.exe, &l.args, l.cwd.as_deref(), &self.room_socket, self.room_up).map_err(|e| format!("could not start the window: {e}"))?;
        self.child = Some(child);
        self.hide_at = None;
        self.visible = false; // until it says so
        self.seen = None;
        Ok(())
    }

    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.visible = false;
    }

    /// Notice what happened to the window without being told: the process ended, a foreign client
    /// went quiet, the grace after a hide ran out, the tray appeared or went. The bool is true when
    /// the window's process was found to have ended just now (a crash, or the exit after a hide).
    pub fn poll(&mut self, tray_live: bool) -> (bool, Applied) {
        let mut out = Applied::default();
        let mut died = false;
        if let Some(c) = &mut self.child {
            if matches!(c.try_wait(), Ok(Some(_)) | Err(_)) {
                self.child = None;
                self.visible = false;
                self.seen = None;
                died = true;
                out.merge(self.apply(Event::Exited));
            }
        }
        if self.life.proc == Proc::Foreign && !self.seen.is_some_and(|t| t.elapsed() < SEEN_FOR) {
            self.visible = false;
            out.merge(self.apply(Event::ForeignGone));
        }
        if self.life.want == Want::Hidden && self.child.is_some() && self.hide_at.is_some_and(|(t, _)| t.elapsed() > HIDE_GRACE) {
            out.merge(self.apply(Event::HideGrace));
        }
        out.merge(self.sync_tray(tray_live));
        (died, out)
    }

    /// Make the lifecycle's idea of the tray match the real one.
    pub fn sync_tray(&mut self, live: bool) -> Applied {
        if live == self.life.tray {
            return Applied::default();
        }
        self.apply(if live { Event::TrayUp } else { Event::TrayLost })
    }

    /// A client's report (and proof of life). `peer` is the process that sent it, when known.
    pub fn report(&mut self, visible: bool, peer: Option<u32>) -> Applied {
        let from_hidden_window = peer.is_some_and(|p| self.is_hidden_window(p));
        let out = self.apply(Event::Reported { from_hidden_window });
        if self.life.want != Want::Hidden {
            self.visible = visible;
            self.seen = Some(Instant::now());
        }
        out
    }

    /// End the window process this session started (Quit). One we did not start is left to its own
    /// end: the session is going away and it will find out.
    pub fn stop(&mut self) {
        self.kill();
    }
}

/// What is left of a lifecycle step for the session itself to do.
#[derive(Default)]
pub struct Applied {
    pub rest: Vec<Effect>,
    pub error: Option<String>,
}

impl Applied {
    pub fn merge(&mut self, o: Applied) {
        self.rest.extend(o.rest);
        if self.error.is_none() {
            self.error = o.error;
        }
    }
}
