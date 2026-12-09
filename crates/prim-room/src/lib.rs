//! The prim room daemon as a library: a tokio [`driver`] for `room_core::Room`,
//! [`transport`]s (iroh `prim/1`, in-memory), the [`state`] directory and the
//! provisional [`local`] socket API.

pub mod args;
pub mod daemon;
pub mod driver;
pub mod limits;
pub mod local;
pub mod media_age;
pub mod rt;
pub mod state;
pub mod transport;

/// Test-only fault selected by `PRIM_ROOM_TEST_FAULT`, which tools/test-solo-room.py uses to show
/// its checks can fail. Honoured only by a build with debug assertions: in a release build this is
/// always false, so the variable does nothing on a shipped binary.
pub(crate) fn test_fault(name: &str) -> bool {
    cfg!(debug_assertions) && std::env::var("PRIM_ROOM_TEST_FAULT").is_ok_and(|v| v == name)
}
