//! The system tray (round T1). It runs inside the session process because the session is the
//! app root: the process that lives until Quit, whether or not a window is open. The tray is
//! another client of [`crate::Control`], like the control socket is: it asks for the same
//! things (`show_window`, `set_voice_state`, `leave_and_quit`) and keeps no state of its own
//! beyond what it last drew.
//!
//! Linux: a StatusNotifierItem (`ksni`, pure D-Bus). Whether a host is there decides what
//! closing the window means: the tray is live only while a StatusNotifierWatcher answers and
//! our item is registered with it. That is `Life::tray` in the session's lifecycle, which is the one
//! place anything reads it (Godot sees it as `tray_live` in the session status; voice sees it as
//! the surface byte on its pipe). This module only reports what happened, as ordered events
//! ([`push`]); the lifecycle applies them in order. With
//! no tray, closing the window quits everything (a live mic with nothing visible is never left
//! behind). If the watcher goes away while the window is hidden (a bar restarting, an
//! extension disabled), a window is started again at once, so there is always something to
//! click. When the watcher returns the icon comes back with it.
//!
//! Other platforms: no tray yet, no event is ever pushed.

use crate::Control;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Where the tray reports: one queue per session's [`crate::window::Window`], which drains it.
pub type TrayQueue = Arc<Mutex<Vec<(u64, bool)>>>;

static SEQ: AtomicU64 = AtomicU64::new(1);

/// The next ordering number. Take one *before* starting something whose success is reported later
/// (the tray's registration), so a callback that fires during it sorts after the report.
pub fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst)
}

/// Report that the tray is live (`true`) or gone, as event number `seq`. Callbacks only do this and
/// poke the session; they decide nothing.
pub fn push(q: &TrayQueue, seq: u64, live: bool) {
    q.lock().unwrap_or_else(|e| e.into_inner()).push((seq, live));
}

/// Everything reported since the last call, in order.
pub fn take(q: &TrayQueue) -> Vec<(u64, bool)> {
    let mut v = std::mem::take(&mut *q.lock().unwrap_or_else(|e| e.into_inner()));
    v.sort_by_key(|e| e.0);
    v
}

/// Called once by `prim session` after the control socket is up. Returns at once; the tray
/// comes up (or does not) on its own thread.
pub fn start(control: Control) {
    // A session running test audio must never put an icon on the desktop it was started
    // from. Tests that run their own private bus say so (PRIM_SESSION_TRAY_PRIVATE_BUS=1).
    if crate::test_hook("PRIM_SESSION_VOICE_TEST").is_some()
        && crate::test_hook("PRIM_SESSION_TRAY_PRIVATE_BUS").is_none()
        && crate::test_hook("PRIM_SESSION_TRAY_TEST").is_none()
    {
        return;
    }
    // Test hook (like PRIM_SESSION_VOICE_TEST): report a live tray with no bus, so a front
    // end's close-with-tray path can be driven headless. Never set outside tests.
    #[cfg(target_os = "linux")]
    if crate::test_hook("PRIM_SESSION_TRAY_TEST").is_some() {
        push(&control.tray_queue(), next_seq(), true);
        control.tray_changed();
        return;
    }
    #[cfg(target_os = "linux")]
    linux::start(control);
    #[cfg(not(target_os = "linux"))]
    let _ = control;
}

/// Take the icon down. The session is about to end, which closes the D-Bus connection and
/// removes the item; this just does it politely and first.
pub fn stop() {
    #[cfg(target_os = "linux")]
    linux::stop();
}

/// What the tray draws and offers, from the session's status. Pure, so it is tested.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct View {
    pub in_voice: bool,
    pub muted: bool,
    pub deaf: bool,
    pub window_shown: bool,
}

impl View {
    pub fn of(st: &prim_client::session::SessionStatus) -> View {
        View {
            in_voice: st.voice.running && st.voice.audio_open,
            muted: !st.voice.mic,
            deaf: st.voice.deaf,
            window_shown: st.window.visible,
        }
    }

    pub fn tooltip(&self) -> &'static str {
        if !self.in_voice {
            "Prim"
        } else if self.deaf {
            "Prim: deafened"
        } else if self.muted {
            "Prim: muted"
        } else {
            "Prim: microphone on"
        }
    }

    /// The icon's color (ARGB): grey with no voice, red muted or deafened, green live.
    pub fn color(&self) -> [u8; 4] {
        if !self.in_voice {
            [0xff, 0x8a, 0x8f, 0x98]
        } else if self.deaf || self.muted {
            [0xff, 0xd6, 0x45, 0x45]
        } else {
            [0xff, 0x3d, 0xb8, 0x6a]
        }
    }
}

/// A filled circle on a clear ground, 22 x 22, ARGB32 in network byte order.
pub fn icon_pixels(argb: [u8; 4]) -> (i32, i32, Vec<u8>) {
    const N: i32 = 22;
    let mut data = Vec::with_capacity((N * N * 4) as usize);
    let c = (N as f32 - 1.0) / 2.0;
    for y in 0..N {
        for x in 0..N {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            // One pixel of edge falloff, so it is not a ragged square on a high-dpi bar.
            let a = (9.5 + 1.0 - d).clamp(0.0, 1.0);
            data.extend_from_slice(&[(argb[0] as f32 * a) as u8, argb[1], argb[2], argb[3]]);
        }
    }
    (N, N, data)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
    use ksni::{Icon, OfflineReason, ToolTip, Tray};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    static HANDLE: OnceLock<Mutex<Option<Handle<PrimTray>>>> = OnceLock::new();

    pub fn stop() {
        if let Some(m) = HANDLE.get() {
            if let Some(h) = m.lock().unwrap_or_else(|e| e.into_inner()).take() {
                h.shutdown().wait();
            }
        }
    }

    pub fn start(control: Control) {
        let _ = std::thread::Builder::new().name("tray".into()).spawn(move || run(control));
    }

    /// Run an action off the tray's own thread: some of them (Quit) take seconds.
    fn later(control: &Control, f: impl FnOnce(&Control) + Send + 'static) {
        let c = control.clone();
        let _ = std::thread::spawn(move || f(&c));
    }

    struct PrimTray {
        control: Control,
        q: TrayQueue,
        view: View,
    }

    impl Tray for PrimTray {
        fn id(&self) -> String {
            "prim".into()
        }
        fn title(&self) -> String {
            "Prim".into()
        }
        fn icon_pixmap(&self) -> Vec<Icon> {
            let (width, height, data) = icon_pixels(self.view.color());
            vec![Icon { width, height, data }]
        }
        fn tool_tip(&self) -> ToolTip {
            ToolTip { title: self.view.tooltip().into(), ..Default::default() }
        }
        /// A click on the icon: bring the window back.
        fn activate(&mut self, _x: i32, _y: i32) {
            later(&self.control, |c| {
                let _ = c.show_window(None);
            });
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let v = self.view.clone();
            vec![
                StandardItem {
                    label: "Show Prim".into(),
                    activate: Box::new(|t: &mut PrimTray| {
                        later(&t.control, |c| {
                            let _ = c.show_window(None);
                        })
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                CheckmarkItem {
                    label: "Mute".into(),
                    enabled: v.in_voice,
                    checked: v.muted,
                    activate: Box::new(|t: &mut PrimTray| {
                        // Muted now means the mic is not on: the new state is the opposite.
                        let mic_on = t.view.muted;
                        later(&t.control, move |c| {
                            let _ = c.set_voice_state(Some(mic_on), None);
                        })
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Deafen".into(),
                    enabled: v.in_voice,
                    checked: v.deaf,
                    activate: Box::new(|t: &mut PrimTray| {
                        let deaf = !t.view.deaf;
                        later(&t.control, move |c| {
                            let _ = c.set_voice_state(None, Some(deaf));
                        })
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Quit Prim".into(),
                    activate: Box::new(|t: &mut PrimTray| {
                        later(&t.control, |c| {
                            if cfg!(feature = "mutant-tray-quit-noop") {
                                return;
                            }
                            c.leave_and_quit();
                        })
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
        fn watcher_online(&self) {
            push(&self.q, next_seq(), true);
            later(&self.control, |c| c.tray_changed());
        }
        /// The host went away (a bar restarting, an extension turned off). Nothing is
        /// visible any more, so the window comes back; keep the service so the icon returns
        /// when the host does.
        fn watcher_offline(&self, _reason: OfflineReason) -> bool {
            lost(&self.control, &self.q);
            true
        }
    }

    /// The icon is gone (host left, handle closed, an update failed): the session's lifecycle is
    /// told, and a window that was closed to the tray is started again (the session refuses a
    /// close-to-tray while this is false, so either order of "icon lost" and "window closed" ends
    /// with a window the user can see, or with Prim quit).
    fn lost(control: &Control, q: &TrayQueue) {
        push(q, next_seq(), false);
        later(control, |c| c.tray_changed());
    }

    fn run(control: Control) {
        let q = control.tray_queue();
        let tray = PrimTray { control: control.clone(), q: q.clone(), view: View::default() };
        // The number is taken before spawn and `up` is reported only once spawn returned Ok, so a
        // tray that never registered is never reported live, and an offline callback that fires
        // while spawn is still returning has a later number and wins.
        let n0 = next_seq();
        // Default builder: no host is an error here, not a tray that never appears.
        let handle = match tray.spawn() {
            Ok(h) => h,
            Err(e) => {
                eprintln!("tray: not showing ({e}); closing the window will quit Prim");
                lost(&control, &q);
                return;
            }
        };
        push(&q, n0, true);
        later(&control, |c| c.tray_changed());
        HANDLE.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()).replace(handle.clone());
        // Keep the icon, tooltip and checks in step with the session.
        let mut last = View::default();
        let mut first = true;
        loop {
            if handle.is_closed() {
                lost(&control, &q);
                return;
            }
            let v = View::of(&control.status());
            if first || v != last {
                let nv = v.clone();
                if handle.update(move |t| t.view = nv).is_none() {
                    lost(&control, &q);
                    return;
                }
                last = v;
                first = false;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tooltip_says_what_the_microphone_is_doing() {
        let mut v = View { in_voice: true, muted: false, ..Default::default() };
        assert_eq!(v.tooltip(), "Prim: microphone on");
        v.muted = true;
        assert_eq!(v.tooltip(), "Prim: muted");
        v.deaf = true;
        assert_eq!(v.tooltip(), "Prim: deafened");
        assert_eq!(View::default().tooltip(), "Prim");
        assert_ne!(View::default().color(), v.color());
    }

    #[test]
    fn the_icon_is_a_round_dot_of_the_state_color() {
        let (w, h, d) = icon_pixels([0xff, 1, 2, 3]);
        assert_eq!((w, h, d.len() as i32), (22, 22, 22 * 22 * 4));
        let px = |x: usize, y: usize| &d[(y * 22 + x) * 4..(y * 22 + x) * 4 + 4];
        assert_eq!(px(11, 11), &[0xff, 1, 2, 3], "the middle is solid");
        assert_eq!(px(0, 0)[0], 0, "the corner is clear");
    }
}
