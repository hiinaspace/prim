//! Client for the prim room daemon's local API (`room.sock`).
//!
//! Layers: [`transport`] (frozen trait: how bytes get to the daemon), [`wire`] (JSON
//! message types, mirroring `prim_room::local`), [`client`] (worker thread, reconnect,
//! request/reply). Godot wraps [`client::Client`] as `PrimClient` in `native/`.
//!
//! The wire types are mirrored rather than imported so this crate builds without the
//! daemon (and later on Windows); `tests/daemon.rs` runs it against the real daemon, so
//! drift fails a test.

pub mod audiostate;
pub mod chat;
pub mod client;
pub mod levels;
pub mod visemes;
pub mod paths;
pub mod pose;
pub mod room;
pub mod rt;
pub mod session;
pub mod transport;
pub mod wire;

pub use client::{Client, ClientEvent};
pub use transport::{Conn, Transport};

/// The package version this binary was built as (`PRIM_PACKAGE_VERSION` at build time), or "dev"
/// for a build that is not a package. The supervisor reports it so a second install can tell
/// whether it would be attaching to its own kind.
pub const PACKAGE_VERSION: &str = match option_env!("PRIM_PACKAGE_VERSION") {
    Some(v) => v,
    None => "dev",
};
