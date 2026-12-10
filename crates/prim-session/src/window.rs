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

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub use prim_client::session::ClientLaunch;
use prim_client::session::WindowStatus;
use prim_sys::proc::Child;

use crate::lifecycle::{step, Effect, Event, Life, Proc, Want};
use crate::procs;
use crate::tray::{self, TrayQueue};

/// How long after its last report a client we did not start still counts as running.
pub const SEEN_FOR: Duration = Duration::from_secs(3);

/// How long a session may run with no window process, no live tray and no say from a foreign
/// client before it quits (Rule 1 at startup). A product launch (`prim open`) starts its window in
/// the same breath as the session, and a cold engine takes seconds to load, not tens: this is a
/// generous margin over that, so only a session whose launcher died before asking for a window ends.
pub const STARTUP_DEADLINE: Duration = Duration::from_secs(30);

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
    /// What the tray reported, in order; applied here and nowhere else.
    tray_q: TrayQueue,
    /// The newest tray report already applied (older ones are stale).
    tray_hw: u64,
    born: Instant,
    startup_done: bool,
}

impl Window {
    /// `foreign_ok`: the launch mode says windows are not this session's to keep (see `lifecycle`).
    pub fn new(launch: Option<ClientLaunch>, room_socket: std::path::PathBuf, foreign_ok: bool) -> Window {
        Window {
            launch,
            room_socket,
            child: None,
            life: Life { foreign_ok, ..Life::new() },
            visible: false,
            seen: None,
            hide_at: None,
            room_up: false,
            tray_q: Default::default(),
            tray_hw: 0,
            born: Instant::now(),
            startup_done: false,
        }
    }

    /// Where the tray reports to.
    pub fn tray_queue(&self) -> TrayQueue {
        self.tray_q.clone()
    }

    /// Is there a control surface right now: a live tray, or a window process. What voice is told.
    /// A session whose launch mode says its windows and its operator are elsewhere (`foreign_ok`:
    /// started with no window program, for `prim play`, run-client, pair, tests and scripts) has
    /// its surface outside by that same choice: the mode, never a report, is what says so.
    pub fn surface(&self) -> bool {
        self.life.tray || self.life.proc != Proc::Gone || self.child.is_some() || self.life.foreign_ok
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
    /// The tray's pending reports are applied first, in order, so no event is ever judged against
    /// a tray state that is already known to be out of date. Every effect of every step ends up
    /// either performed here or in the result (which cannot be ignored).
    pub fn apply(&mut self, ev: Event) -> Applied {
        self.run(Some(ev))
    }

    /// Apply what the tray reported, with no other event.
    pub fn apply_pending(&mut self) -> Applied {
        self.run(None)
    }

    #[must_use]
    fn run(&mut self, ev: Option<Event>) -> Applied {
        let mut out = Applied::default();
        let mut queue: VecDeque<Event> = VecDeque::new();
        for (seq, live) in tray::take(&self.tray_q) {
            if seq <= self.tray_hw {
                continue;
            }
            self.tray_hw = seq;
            queue.push_back(if live { Event::TrayUp } else { Event::TrayLost });
        }
        queue.extend(ev);
        while let Some(ev) = queue.pop_front() {
            let (life, effects) = step(self.life, ev);
            self.life = life;
            for fx in effects {
                match fx {
                    Effect::SpawnWindow => {
                        if let Err(e) = self.spawn() {
                            out.error = Some(e);
                            // The failure is the very next thing the lifecycle hears.
                            queue.push_front(Event::SpawnFailed { unreachable: ev == Event::TrayLost });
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

    /// Notice what happened to the window without being told: the tray appeared or went (applied
    /// first, so a process exit is judged against the tray as it is now), the process ended, a
    /// foreign client went quiet, the grace after a hide ran out, the startup deadline passed. The
    /// bool is true when the window's process was found to have ended just now (a crash, or the exit
    /// after a hide).
    pub fn poll(&mut self) -> (bool, Applied) {
        let mut out = self.run(None);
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
        if !self.startup_done && self.born.elapsed() >= STARTUP_DEADLINE {
            self.startup_done = true;
            out.merge(self.apply(Event::StartupDeadline));
        }
        (died, out)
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

/// What is left of a lifecycle step for the session itself to do. Dropping it unread would lose a
/// leave or a stop, so it must be used.
#[must_use]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::{Life, Proc, Want};

    fn window(launch: Option<ClientLaunch>) -> Window {
        Window::new(launch, std::path::PathBuf::from("/nonexistent/room.sock"), false)
    }

    /// A launch that cannot start (there is no such program).
    fn broken() -> Option<ClientLaunch> {
        Some(ClientLaunch { exe: "/nonexistent/prim-window".into(), args: vec![], cwd: None })
    }

    /// The close arrives with the tray up and hides the window; the tray is then found lost, so the
    /// recovery window is wanted; it cannot start. The leave and the stop must come out of the call
    /// that saw it, not be dropped (they once were, in `hide_window`'s tray sync).
    #[test]
    fn a_tray_lost_during_a_hide_whose_recovery_cannot_start_still_leaves_and_stops() {
        let mut w = window(broken());
        w.life = Life { tray: true, want: Want::Shown, proc: Proc::Mine, ..Life::new() };
        let first = w.apply(Event::Close);
        assert!(first.rest.is_empty(), "a hide with a live tray touches nothing else");
        assert_eq!(w.life.want, Want::Hidden);
        // The tray goes while hidden; the repeated close is what finds it.
        tray::push(&w.tray_q, tray::next_seq(), false);
        let out = w.apply(Event::Close);
        assert!(out.rest.contains(&Effect::LeaveRoom), "the room is left: {:?}", out.rest);
        assert!(out.rest.contains(&Effect::StopAll), "everything is stopped: {:?}", out.rest);
        assert!(w.life.quit);
    }

    #[test]
    fn an_exit_is_judged_against_the_tray_as_it_is_now() {
        let mut w = window(broken());
        w.life = Life { tray: false, want: Want::Shown, proc: Proc::Mine, ..Life::new() };
        // The window ended, and the tray came up first (its report is still queued): a hide, not a quit.
        tray::push(&w.tray_q, tray::next_seq(), true);
        let out = w.apply(Event::Exited);
        assert!(w.life.tray, "the queued tray report was applied before the exit");
        assert!(!w.life.quit && out.rest.is_empty(), "{:?}", out.rest);
    }

    #[test]
    fn a_tray_report_older_than_one_already_applied_is_ignored() {
        let mut w = window(None);
        let (old, new) = (tray::next_seq(), tray::next_seq());
        // The newer report (lost) is pushed first and applied; the older one (up) arrives late.
        tray::push(&w.tray_q, new, false);
        let _ = w.apply_pending();
        tray::push(&w.tray_q, old, true);
        let _ = w.apply_pending();
        assert!(!w.life.tray, "a stale up cannot revive a tray that was reported lost later");
    }

    #[test]
    fn a_tray_up_reported_only_after_registration_loses_to_an_offline_during_it() {
        let mut w = window(None);
        let n0 = tray::next_seq();
        tray::push(&w.tray_q, tray::next_seq(), false); // the offline callback, during spawn
        tray::push(&w.tray_q, n0, true); // spawn returned Ok afterwards
        let _ = w.apply_pending();
        assert!(!w.life.tray);
    }

    /// What voice is told: a product session has a surface only while a tray or a window process
    /// exists; a session whose launch mode puts its windows elsewhere has it by that mode alone.
    #[test]
    fn the_surface_is_a_tray_or_a_window_process_or_a_foreign_launch_mode() {
        let mut w = window(broken());
        assert!(!w.surface(), "a product session with nothing up has none");
        w.life.tray = true;
        assert!(w.surface());
        w.life = Life { proc: Proc::Mine, ..Life::new() };
        assert!(w.surface());
        w.life = Life { proc: Proc::Foreign, ..Life::new() };
        assert!(w.surface());
        assert!(Window::new(None, "/nonexistent/room.sock".into(), true).surface());
        // A client's report cannot make a launch mode: reporting changes the process, not `foreign_ok`.
        let mut r = window(None);
        let _ = r.report(true, None);
        assert!(!r.life.foreign_ok);
    }

    #[test]
    fn the_startup_deadline_ends_a_session_that_never_had_a_surface() {
        let mut w = window(broken());
        w.born -= STARTUP_DEADLINE + Duration::from_secs(1);
        let (_, out) = w.poll();
        assert!(out.rest.contains(&Effect::StopAll), "{:?}", out.rest);
        // A foreign launch mode is exempt.
        let mut f = Window::new(None, "/nonexistent/room.sock".into(), true);
        f.born -= STARTUP_DEADLINE + Duration::from_secs(1);
        let (_, out) = f.poll();
        assert!(out.rest.is_empty() && !f.life.quit);
    }
}
