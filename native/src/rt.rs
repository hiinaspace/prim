//! `PrimRt`: the listener's head pose to the voice process at frame rate (round V1).
//!
//! Wraps `prim_client::rt::RtTracker`: it holds the daemon's `tracking_source` lease and
//! sends the camera's room-frame transform on `rt.sock`, so `prim voice` turns the ears with
//! the head without waiting for the 20 Hz `member/<id>/pose` record other people see.

use godot::prelude::*;
use prim_client::rt::{self, RtTracker};

#[derive(GodotClass)]
#[class(base=RefCounted, init)]
pub struct PrimRt {
    base: Base<RefCounted>,
    tracker: Option<RtTracker>,
}

#[godot_api]
impl PrimRt {
    /// CLOCK_MONOTONIC in microseconds: the clock the daemon and voice stamp with.
    #[func]
    fn mono_us() -> i64 {
        rt::mono_us() as i64
    }

    /// True only when this native library was built with debug assertions (a `cargo build` dev profile, never the
    /// `--release` build every shipped package uses). GDScript test and fault switches (client/avatar/test_hook.gd)
    /// require it: the shipped engine is an editor build, so the engine's own `OS.is_debug_build()` is true for everyone.
    #[func]
    fn is_debug_build() -> bool {
        cfg!(debug_assertions)
    }

    /// Start holding the lease on the realtime socket at `path` (reconnects by itself).
    #[func]
    fn start(&mut self, path: GString, takeover: bool) {
        self.stop();
        self.tracker = Some(RtTracker::start(path.to_string(), takeover));
    }

    /// Send this head transform (room frame) now; `read_us` is `mono_us()` from when the
    /// head was read (0: now). True when it went out.
    #[func]
    fn send_pose(&mut self, head: Transform3D, read_us: i64) -> bool {
        let Some(t) = &self.tracker else { return false };
        let q = head.basis.orthonormalized().get_quaternion();
        let at = if read_us > 0 { read_us as u64 } else { rt::mono_us() };
        t.set_pose_at(
            [head.origin.x, head.origin.y, head.origin.z],
            [q.x, q.y, q.z, q.w],
            at,
        )
    }

    /// Whether the daemon has granted the tracking lease.
    #[func]
    fn held(&self) -> bool {
        self.tracker.as_ref().is_some_and(|t| t.held())
    }

    /// {sent, dropped, leases, error}
    #[func]
    fn counts(&self) -> VarDictionary {
        let mut d = VarDictionary::new();
        if let Some(t) = &self.tracker {
            let (s, dr, l) = t.counts();
            d.set("sent", s as i64);
            d.set("dropped", dr as i64);
            d.set("leases", l as i64);
            d.set("error", &GString::from(t.last_error().as_str()).to_variant());
        }
        d
    }

    #[func]
    fn stop(&mut self) {
        if let Some(mut t) = self.tracker.take() {
            t.close();
        }
    }
}
