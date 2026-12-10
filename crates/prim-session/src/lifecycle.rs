//! The window's lifecycle as a pure transition function (round T1, S's decision of 2026-12-08:
//! closing the window with a live tray ends the engine; the session, the room and voice run on;
//! Show starts a new engine that rejoins the same session).
//!
//! `step(Life, Event) -> (Life, Vec<Effect>)` does no I/O. [`crate::Control`] feeds it events (a
//! tray click, a request on the socket, a process that ended, a clock tick) and performs the
//! effects it returns (spawn or kill the window process, leave the room, stop everything). The
//! rules live here and nowhere else; the property tests at the bottom run arbitrary event
//! orders against the invariants listed on [`check`].
//!
//! What the session knows about the window process:
//! - `Proc::Mine`: the process this session started and holds (it dies with the session);
//! - `Proc::Foreign`: a client the session did not start (`tools/run-client`, a pair window)
//!   that reports in. It is known only by its reports, can never be hidden or killed by the
//!   session, and its own close ends only itself (`--keep-session`) or the session (`LeaveQuit`).
//!
//! What it wants (`Want`):
//! - `Shown`: a window should be up (so a process is running or being started);
//! - `Hidden`: the window was closed with a live tray: no process is wanted, the tray's Show
//!   (or `prim open`) starts one. Reachable only while the tray is live, and never with a foreign
//!   client;
//! - `Idle`: nothing wanted yet or any more (before the first Show; the window crashed or was
//!   killed). The session keeps running and does not start one by itself.
//!
//! The session never stays alive with no control surface (a window process, running or being
//! started, or a live tray icon). Once it has had one, the state "no window and no live tray" is
//! left by quitting (leave the room, stop everything), after at most one recovery attempt: a tray
//! that goes away with no window up starts one; if that window ends or cannot start while the
//! tray is still gone, the session quits. A session that never had one quits at its startup
//! deadline. The one exception is a launch mode that says windows come from elsewhere
//! (`Life::foreign_ok`: `--keep-session`, run-client, pair, or no window program at all): there a
//! foreign client going quiet, or no window ever, leaves the session as it was. No report from a
//! window can establish that exception.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proc {
    /// No window process is known.
    Gone,
    /// The process this session started (running, or just started).
    Mine,
    /// A client the session did not start, alive by its reports.
    Foreign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Idle,
    Shown,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Life {
    /// A tray icon is live right now.
    pub tray: bool,
    pub want: Want,
    pub proc: Proc,
    /// The session is quitting (absorbing).
    pub quit: bool,
    /// Counts Show requests that found a window up (a window that sees it change raises itself).
    pub raise_seq: u32,
    /// The launch mode says windows are not this session's to keep (see the module docs). Set once
    /// at start from how the session was started, never by anything a client reports.
    pub foreign_ok: bool,
}

impl Life {
    pub const fn new() -> Life {
        Life { tray: false, want: Want::Idle, proc: Proc::Gone, quit: false, raise_seq: 0, foreign_ok: false }
    }
}

impl Default for Life {
    fn default() -> Life {
        Life::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The tray's Show, a click on the icon, `prim open`. `can_launch`: the session knows how to
    /// start a window (it was told with `--client`, or this request carries it).
    Show { can_launch: bool },
    /// The window's own close request, from the process the session accepts it from. With a live
    /// tray it is a hide (the engine exits); without one it is a quit.
    Close,
    /// The window process the session started ended: a crash, a kill, or the exit after a hide.
    Exited,
    /// A client reports it is alive. `from_hidden_window`: the caller is the process that was
    /// hidden (a report already in flight when it exited), which proves nothing.
    Reported { from_hidden_window: bool },
    /// A client the session did not start has been silent too long.
    ForeignGone,
    TrayUp,
    TrayLost,
    /// The grace after a hide ran out and the process is still there.
    HideGrace,
    /// Starting the window failed. `unreachable`: it was the replacement for a hidden window
    /// whose tray went away, so nothing at all is left to click.
    SpawnFailed { unreachable: bool },
    /// The session has run for its startup deadline: it must have a control surface by now.
    StartupDeadline,
    /// Stop everything (the tray's Quit after the room was left, `prim ctl session quit`).
    Quit,
    /// Leave the room, then stop everything (what a person means by Quit).
    LeaveQuit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Start the window process (and, once started, it is `Proc::Mine`).
    SpawnWindow,
    /// Kill the window process the session holds, and wait for it.
    KillWindow,
    /// Start the hide grace clock: the window is expected to exit by itself.
    ArmHideGrace,
    /// Leave the room (so friends see it) and stop voice.
    LeaveRoom,
    /// Stop the window, voice, the room daemon; the session ends.
    StopAll,
    /// Answer the caller with an error.
    Reject(&'static str),
}

/// Which deliberate defect `step_with` carries (tests only; production always runs `None`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Mut {
    None,
    /// Show spawns even though a window process exists.
    DoubleSpawn,
    /// A tray that goes away does not bring a hidden window back.
    TrayLostKeepsHidden,
    /// A close with no tray hides instead of quitting.
    CloseWithoutTrayHides,
    /// A hidden window's exit starts a new one.
    RespawnOnExit,
    /// Quit forgets the window process.
    QuitKeepsWindow,
    /// A close with a tray quits instead of hiding.
    CloseWithTrayQuits,
    /// A stale report from the hidden window brings it back as a visible one.
    StaleReportRevives,
    /// Show after Quit still starts a window.
    ShowAfterQuit,
    /// A session that never had a control surface waits for one forever.
    StartupDeadlineIgnored,
    /// A foreign client that goes quiet leaves a session that is not in a foreign launch mode.
    ForeignGoneKeeps,
    /// A window ending with no tray leaves the session running with nothing to control it.
    ExitedWithoutTrayKeeps,
    /// A window that cannot start with no tray leaves the session running with nothing.
    SpawnFailedWithoutTrayKeeps,
    /// A tray lost with no window and nothing hidden does nothing.
    TrayLostWithoutWindowKeeps,
}

#[must_use]
pub fn step(s: Life, e: Event) -> (Life, Vec<Effect>) {
    step_with(Mut::None, s, e)
}

pub(crate) fn step_with(m: Mut, mut s: Life, e: Event) -> (Life, Vec<Effect>) {
    use Effect::*;
    let mut fx = vec![];
    if s.quit {
        // Winding down: nothing starts, nothing is asked for twice.
        match e {
            Event::Exited => s.proc = if s.proc == Proc::Mine { Proc::Gone } else { s.proc },
            Event::TrayUp => s.tray = true,
            Event::TrayLost => s.tray = false,
            Event::Show { can_launch: true } if m == Mut::ShowAfterQuit => {
                s.proc = Proc::Mine;
                fx.push(SpawnWindow);
            }
            Event::Show { .. } | Event::Close => fx.push(Reject("Prim is quitting")),
            _ => {}
        }
        return (s, fx);
    }
    match e {
        Event::Show { can_launch } => {
            if s.proc == Proc::Mine && s.want == Want::Hidden && can_launch {
                // Shown again while the engine that was closed is still on its way out: that one is
                // going to exit, so it is replaced, not raised.
                s.want = Want::Shown;
                fx.push(KillWindow);
                fx.push(SpawnWindow);
            } else if s.proc != Proc::Gone && m != Mut::DoubleSpawn {
                s.want = Want::Shown;
                s.raise_seq = s.raise_seq.wrapping_add(1);
            } else if can_launch {
                s.want = Want::Shown;
                s.proc = Proc::Mine;
                fx.push(SpawnWindow);
            } else {
                fx.push(Reject(
                    "no window is running, and this session was not told how to start one (start Prim with `prim play`)",
                ));
            }
        }
        Event::Close => {
            let hide = s.tray && m != Mut::CloseWithTrayQuits || !s.tray && m == Mut::CloseWithoutTrayHides;
            if hide {
                if s.proc == Proc::Mine {
                    s.want = Want::Hidden;
                    fx.push(ArmHideGrace);
                } else {
                    fx.push(Reject("hide refused: that is not a window this session started"));
                }
            } else {
                // No tray (or a tray the window cannot be got back from): a live microphone with
                // nothing visible must never be left behind, so closing is quitting.
                quit(&mut s, &mut fx, true, m);
            }
        }
        Event::Exited => {
            if s.proc == Proc::Mine {
                s.proc = Proc::Gone;
                if s.want == Want::Hidden && m == Mut::RespawnOnExit {
                    s.proc = Proc::Mine;
                    fx.push(SpawnWindow);
                } else if !s.tray && m != Mut::ExitedWithoutTrayKeeps {
                    // The window ended and no icon is left to bring one back: nothing could
                    // control this session (or its microphone) any more.
                    quit(&mut s, &mut fx, true, m);
                } else if s.want == Want::Shown {
                    // A window that was wanted shown ended by itself (crashed, was killed, or an
                    // XR window closed) while the icon stays: the call goes on, nothing starts by
                    // itself, and Show starts a new one.
                    s.want = Want::Idle;
                }
            }
        }
        Event::Reported { from_hidden_window } => {
            let stale = s.want == Want::Hidden && (from_hidden_window || s.proc == Proc::Mine) && m != Mut::StaleReportRevives;
            if !stale && s.proc == Proc::Gone {
                s.proc = Proc::Foreign;
                s.want = Want::Shown;
            } else if m == Mut::StaleReportRevives && s.want == Want::Hidden {
                s.want = Want::Shown;
            }
        }
        Event::ForeignGone => {
            if s.proc == Proc::Foreign {
                s.proc = Proc::Gone;
                if s.want == Want::Shown {
                    s.want = Want::Idle;
                }
                if !s.tray && !s.foreign_ok && m != Mut::ForeignGoneKeeps {
                    quit(&mut s, &mut fx, true, m);
                }
            }
        }
        Event::StartupDeadline => {
            if !s.tray && s.proc == Proc::Gone && !s.foreign_ok && m != Mut::StartupDeadlineIgnored {
                quit(&mut s, &mut fx, true, m);
            }
        }
        Event::TrayUp => s.tray = true,
        Event::TrayLost => {
            let was = s.tray;
            s.tray = false;
            // No window up and no icon: nothing could be clicked. One recovery attempt: show the
            // window again (not quit), so the person finds Prim where they left it and the icon
            // returns with the tray host. If that window ends or cannot start, the session quits.
            let hidden = s.want == Want::Hidden && m != Mut::TrayLostKeepsHidden;
            let bare = was && s.proc == Proc::Gone && m != Mut::TrayLostWithoutWindowKeeps;
            if hidden || bare {
                s.want = Want::Shown;
                if s.proc == Proc::Mine {
                    fx.push(KillWindow);
                }
                s.proc = Proc::Mine;
                fx.push(SpawnWindow);
            }
        }
        Event::HideGrace => {
            if s.want == Want::Hidden && s.proc == Proc::Mine {
                s.proc = Proc::Gone;
                fx.push(KillWindow);
            }
        }
        Event::SpawnFailed { unreachable } => {
            if s.proc == Proc::Mine {
                s.proc = Proc::Gone;
            }
            if s.want == Want::Shown && s.proc == Proc::Gone {
                s.want = Want::Idle;
            }
            // With no tray and no window nothing is left to control the session (whatever the
            // failed start was for), so it quits.
            let _ = unreachable;
            if !s.tray && s.proc == Proc::Gone && m != Mut::SpawnFailedWithoutTrayKeeps {
                quit(&mut s, &mut fx, true, m);
            }
        }
        Event::Quit => quit(&mut s, &mut fx, false, m),
        Event::LeaveQuit => quit(&mut s, &mut fx, true, m),
    }
    (s, fx)
}

fn quit(s: &mut Life, fx: &mut Vec<Effect>, leave: bool, m: Mut) {
    s.quit = true;
    s.want = Want::Idle;
    if m != Mut::QuitKeepsWindow {
        s.proc = Proc::Gone;
    } else if s.proc == Proc::Foreign {
        s.proc = Proc::Gone; // never held by the session; only its own reports said so
    }
    if leave {
        fx.push(Effect::LeaveRoom);
    }
    fx.push(Effect::StopAll);
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The world the effects act on: how many window processes of the session's exist.
    #[derive(Clone, Copy, Debug, Default)]
    struct World {
        procs: u32,
        stopped: bool,
    }

    fn event() -> impl Strategy<Value = Event> {
        prop_oneof![
            any::<bool>().prop_map(|can_launch| Event::Show { can_launch }),
            Just(Event::Show { can_launch: true }),
            Just(Event::Close),
            Just(Event::Exited),
            any::<bool>().prop_map(|from_hidden_window| Event::Reported { from_hidden_window }),
            Just(Event::ForeignGone),
            Just(Event::TrayUp),
            Just(Event::TrayLost),
            Just(Event::HideGrace),
            any::<bool>().prop_map(|unreachable| Event::SpawnFailed { unreachable }),
            Just(Event::StartupDeadline),
            Just(Event::Quit),
            Just(Event::LeaveQuit),
        ]
    }

    /// Run `events` through `f`, with a world to apply effects to, and check every invariant after
    /// each step. The invariants:
    ///
    /// 1. at most one window process of the session's exists; `Proc::Mine` is exactly "one exists";
    /// 2. Spawn only starts one when none exists, and never after quit;
    /// 3. after Quit or LeaveQuit nothing is wanted or running, and quit is absorbing;
    /// 4. `Hidden` implies a live tray and a process the session started or none (never foreign);
    /// 5. `Shown` implies a window process is running or being started;
    /// 6. a close with no tray quits everything (leaves the room first); a close with a live tray
    ///    and a session window hides it and touches neither room, voice nor session;
    /// 7. a window process ending starts nothing and asks for nothing;
    /// 8. a tray that goes away under a hidden window shows it again (a window exists after);
    /// 9. a report from the window that was hidden changes nothing;
    /// 10. liveness: once the session has a control surface (a live tray or a window process), a
    ///     state with neither and no quit is unreachable: the step that would produce it quits.
    ///     The exemption is the launch mode (`foreign_ok`): a foreign client going quiet, or no
    ///     window ever, leaves the session as it was. The pre-state is "has a surface", except that
    ///     `StartupDeadline` also covers a session that never had one: it quits (unless exempt).
    fn check(f: fn(Life, Event) -> (Life, Vec<Effect>), events: &[Event]) -> Result<(), String> {
        check_from(f, Life::new(), events)
    }

    fn check_from(f: fn(Life, Event) -> (Life, Vec<Effect>), start: Life, events: &[Event]) -> Result<(), String> {
        let (mut s, mut w) = (start, World::default());
        for (i, &e) in events.iter().enumerate() {
            let (s0, w0) = (s, w);
            let ctx = move |what: &str| format!("step {i} {e:?}: {what} (before {s0:?}, world {w0:?})");
            // A process that does not exist cannot end by itself.
            // (A start that failed is a process that never was: the same as one that ended.)
            let ends = matches!(e, Event::Exited | Event::SpawnFailed { .. });
            if ends && w.procs == 0 {
                continue;
            }
            let (n, fx) = f(s, e);
            if ends {
                w.procs = 0;
            }
            let was_quit = s.quit;
            for &x in &fx {
                match x {
                    Effect::SpawnWindow => {
                        if w.procs != 0 {
                            return Err(ctx("spawned a second window process"));
                        }
                        if was_quit {
                            return Err(ctx("spawned a window after quit"));
                        }
                        w.procs += 1;
                    }
                    Effect::KillWindow => w.procs = 0,
                    Effect::StopAll => {
                        w.procs = 0;
                        w.stopped = true;
                    }
                    Effect::ArmHideGrace | Effect::LeaveRoom | Effect::Reject(_) => {}
                }
            }
            if w.procs > 1 {
                return Err(ctx("more than one window process"));
            }
            if (n.proc == Proc::Mine) != (w.procs == 1) {
                return Err(ctx("Proc::Mine and the world disagree"));
            }
            if was_quit && !n.quit {
                return Err(ctx("quit is not absorbing"));
            }
            if n.quit && (n.proc != Proc::Gone || n.want != Want::Idle || w.procs != 0) {
                return Err(ctx("quit left a window wanted or running"));
            }
            if !n.quit && !n.tray && n.proc == Proc::Gone && (s.tray || s.proc != Proc::Gone) && !(e == Event::ForeignGone && s.foreign_ok) && !(e == Event::StartupDeadline && s.foreign_ok) {
                return Err(ctx("the session was left running with no window and no live tray"));
            }
            if n.want == Want::Hidden && (!n.tray || n.proc == Proc::Foreign) {
                return Err(ctx("hidden without a live tray, or with a foreign client"));
            }
            if n.want == Want::Shown && n.proc == Proc::Gone {
                return Err(ctx("a window is wanted shown but none runs or starts"));
            }
            if e == Event::StartupDeadline && !s.quit && !s.tray && s.proc == Proc::Gone && !s.foreign_ok && !n.quit {
                return Err(ctx("a session with no control surface at its startup deadline did not quit"));
            }
            match e {
                Event::Close if !was_quit => {
                    if !s.tray {
                        if !(n.quit && fx.contains(&Effect::LeaveRoom) && fx.contains(&Effect::StopAll)) {
                            return Err(ctx("a close with no tray did not leave and quit"));
                        }
                    } else if s.proc == Proc::Mine {
                        if n.want != Want::Hidden || n.quit || fx.iter().any(|x| matches!(x, Effect::LeaveRoom | Effect::StopAll)) {
                            return Err(ctx("a close with a tray did not just hide"));
                        }
                    }
                }
                Event::Exited if s.proc == Proc::Mine && s.tray => {
                    if !fx.is_empty() {
                        return Err(ctx("a window ending under a live tray caused an effect"));
                    }
                }
                Event::Exited if s.proc == Proc::Mine && !s.tray => {
                    if !(n.quit && fx.contains(&Effect::LeaveRoom) && fx.contains(&Effect::StopAll)) {
                        return Err(ctx("a window ending with no tray did not leave and quit"));
                    }
                }
                Event::TrayLost if (s.want == Want::Hidden || s.proc == Proc::Gone) && s.tray && !s.quit => {
                    if n.want != Want::Shown || n.proc != Proc::Mine {
                        return Err(ctx("a lost tray left the hidden window hidden"));
                    }
                }
                Event::Reported { from_hidden_window: true } if s.want == Want::Hidden && !s.quit => {
                    if n != s {
                        return Err(ctx("a stale report changed the state"));
                    }
                }
                _ => {}
            }
            s = n;
        }
        Ok(())
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]
        #[test]
        fn the_invariants_hold_over_any_event_order(events in proptest::collection::vec(event(), 0..60), foreign_ok in any::<bool>()) {
            check_from(step, Life { foreign_ok, ..Life::new() }, &events).map_err(TestCaseError::fail)?;
        }
    }

    /// Each deliberate defect is caught by some sequence: the invariants are not vacuous.
    #[test]
    fn every_mutant_is_caught() {
        use Event::*;
        // One short story per mutant, enough to reach the defect; the property test above finds
        // them without a story. Each fn pointer carries one defect.
        let stories: [(&str, fn(Life, Event) -> (Life, Vec<Effect>), Vec<Event>); 13] = [
            ("DoubleSpawn", |s, e| step_with(Mut::DoubleSpawn, s, e), vec![Show { can_launch: true }, Show { can_launch: true }]),
            ("TrayLostKeepsHidden", |s, e| step_with(Mut::TrayLostKeepsHidden, s, e), vec![TrayUp, Show { can_launch: true }, Close, TrayLost]),
            ("CloseWithoutTrayHides", |s, e| step_with(Mut::CloseWithoutTrayHides, s, e), vec![Show { can_launch: true }, Close]),
            ("RespawnOnExit", |s, e| step_with(Mut::RespawnOnExit, s, e), vec![TrayUp, Show { can_launch: true }, Close, Exited]),
            ("QuitKeepsWindow", |s, e| step_with(Mut::QuitKeepsWindow, s, e), vec![Show { can_launch: true }, Quit]),
            ("CloseWithTrayQuits", |s, e| step_with(Mut::CloseWithTrayQuits, s, e), vec![TrayUp, Show { can_launch: true }, Close]),
            (
                "StaleReportRevives",
                |s, e| step_with(Mut::StaleReportRevives, s, e),
                vec![TrayUp, Show { can_launch: true }, Close, Exited, Reported { from_hidden_window: true }],
            ),
            ("ShowAfterQuit", |s, e| step_with(Mut::ShowAfterQuit, s, e), vec![Quit, Show { can_launch: true }]),
            ("StartupDeadlineIgnored", |s, e| step_with(Mut::StartupDeadlineIgnored, s, e), vec![StartupDeadline]),
            (
                "ForeignGoneKeeps",
                |s, e| step_with(Mut::ForeignGoneKeeps, s, e),
                vec![Reported { from_hidden_window: false }, ForeignGone],
            ),
            // The outside check's story: the recovery window ends before it maps a window.
            (
                "ExitedWithoutTrayKeeps",
                |s, e| step_with(Mut::ExitedWithoutTrayKeeps, s, e),
                vec![TrayUp, Show { can_launch: true }, Close, Exited, TrayLost, Exited],
            ),
            (
                "SpawnFailedWithoutTrayKeeps",
                |s, e| step_with(Mut::SpawnFailedWithoutTrayKeeps, s, e),
                vec![TrayUp, Show { can_launch: true }, Close, TrayLost, SpawnFailed { unreachable: false }],
            ),
            (
                "TrayLostWithoutWindowKeeps",
                |s, e| step_with(Mut::TrayLostWithoutWindowKeeps, s, e),
                vec![TrayUp, Show { can_launch: true }, Exited, TrayLost],
            ),
        ];
        for (name, f, story) in stories {
            assert!(check(step, &story).is_ok(), "{name}: the real step fails its own story");
            assert!(check(f, &story).is_err(), "{name}: the invariants did not catch this defect");
        }
    }

    #[test]
    fn hide_then_show_starts_exactly_one_window_and_double_show_does_not_double() {
        let t = Event::Show { can_launch: true };
        let (s, _) = step(Life::new(), Event::TrayUp);
        let (s, fx) = step(s, t);
        assert_eq!(fx, vec![Effect::SpawnWindow]);
        let (s, fx) = step(s, Event::Close);
        assert_eq!((s.want, fx), (Want::Hidden, vec![Effect::ArmHideGrace]));
        let (s, _) = step(s, Event::Exited);
        assert_eq!((s.want, s.proc), (Want::Hidden, Proc::Gone));
        let (s, fx) = step(s, t);
        assert_eq!(fx, vec![Effect::SpawnWindow]);
        let (s, fx) = step(s, t);
        assert!(fx.is_empty());
        assert_eq!(s.raise_seq, 1, "the second Show raises the window that is starting");
    }

    #[test]
    fn show_while_the_closed_engine_is_still_exiting_replaces_it() {
        let t = Event::Show { can_launch: true };
        let (s, _) = step(Life { tray: true, ..Life::new() }, t);
        let (s, _) = step(s, Event::Close);
        let (s, fx) = step(s, t);
        assert_eq!(fx, vec![Effect::KillWindow, Effect::SpawnWindow]);
        assert_eq!((s.want, s.proc), (Want::Shown, Proc::Mine));
    }

    #[test]
    fn a_crash_while_shown_keeps_the_session_and_starts_nothing() {
        let (s, _) = step(Life { tray: true, ..Life::new() }, Event::Show { can_launch: true });
        let (s, fx) = step(s, Event::Exited);
        assert!(fx.is_empty() && !s.quit);
        assert_eq!((s.want, s.proc), (Want::Idle, Proc::Gone));
    }

    #[test]
    fn the_outside_checks_tray_loss_story_ends_in_quit() {
        use Event::*;
        let t = Show { can_launch: true };
        let mut s = Life::new();
        for e in [TrayUp, t, Close, Exited, TrayLost] {
            s = step(s, e).0;
        }
        assert_eq!((s.want, s.proc, s.quit), (Want::Shown, Proc::Mine, false), "one recovery attempt");
        let (s, fx) = step(s, Exited);
        assert!(s.quit);
        assert_eq!(fx, vec![Effect::LeaveRoom, Effect::StopAll]);
    }

    #[test]
    fn a_failed_show_under_a_live_tray_still_has_a_recovery_when_the_tray_goes() {
        use Event::*;
        let t = Show { can_launch: true };
        let mut s = Life::new();
        for e in [TrayUp, t, Close, t, SpawnFailed { unreachable: false }] {
            s = step(s, e).0;
        }
        assert!(!s.quit && s.proc == Proc::Gone && s.tray);
        let (s, fx) = step(s, TrayLost);
        assert_eq!((s.proc, s.want), (Proc::Mine, Want::Shown));
        assert_eq!(fx, vec![Effect::SpawnWindow]);
    }

    #[test]
    fn a_crash_with_no_tray_quits_and_with_a_tray_stays() {
        let (s, _) = step(Life::new(), Event::Show { can_launch: true });
        let (s2, fx) = step(s, Event::Exited);
        assert!(s2.quit && fx == vec![Effect::LeaveRoom, Effect::StopAll]);
        let (s, _) = step(Life { tray: true, ..Life::new() }, Event::Show { can_launch: true });
        let (s, fx) = step(s, Event::Exited);
        assert!(!s.quit && fx.is_empty());
    }

    #[test]
    fn a_foreign_launch_mode_is_the_only_exemption_not_a_report() {
        use Event::*;
        let (s, _) = step(Life::new(), Reported { from_hidden_window: false });
        assert_eq!(s.proc, Proc::Foreign);
        assert!(!s.foreign_ok);
        let (s, fx) = step(s, ForeignGone);
        assert!(s.quit && fx.contains(&Effect::StopAll));
        let (s, _) = step(Life { foreign_ok: true, ..Life::new() }, Reported { from_hidden_window: false });
        let (s, fx) = step(s, ForeignGone);
        assert!(!s.quit && fx.is_empty());
        let (s, fx) = step(Life::new(), StartupDeadline);
        assert!(s.quit && fx == vec![Effect::LeaveRoom, Effect::StopAll]);
        let (s, fx) = step(Life { foreign_ok: true, ..Life::new() }, StartupDeadline);
        assert!(!s.quit && fx.is_empty());
        let (s, _) = step(Life { tray: true, ..Life::new() }, StartupDeadline);
        assert!(!s.quit);
    }
}
