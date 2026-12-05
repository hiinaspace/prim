//! Prim's UI as data.
//!
//! `view(&Reports, &UiState) -> UiTree` and `update(UiState, &Reports, Event) -> (UiState,
//! Vec<Intent>)`, both pure: no Godot types, no clocks, no I/O. The host owns the clock
//! (`Reports::now_ms`), the owners (session, voice) and the renderer.
//!
//! Notes for the Godot binding (not built in this round):
//! - Bind one Control per tree node id; set text, `disabled`, pressed-without-signal from the
//!   node, never from anything else. `value` is the owner's word; `pending`/`target` are for a
//!   spinner or ghost mark, never for the pressed state.
//! - Send every user action as an `Event` carrying the node id; apply returned `Intent`s to the
//!   session (`prim ctl voice ...`) and send `Reply` events with the same `seq` when it answers.
//! - Call `Event::Tick` at about 10 Hz and rebuild `Reports` from `session status` at its 2 Hz
//!   poll plus the level stream at 20 Hz; set `voice_at_ms` to the host clock when a poll
//!   succeeded, leave it unchanged when it failed.
//! - `phase()` reads the session's structured `voice.phase` (never `audio_error` text).
//! - A disabled node still gets `Activate`: it answers by filling `notice.action`, so a laser
//!   pointer needs no hover to learn why.
//! - The wasm build (`ffi.rs`) is what tools/ui-mockup runs; the extension links the rlib.

pub mod hud;
pub mod curve;
pub mod dump;
pub mod layout;
pub mod model;
pub mod rules;
pub mod tree;
pub mod update;
pub mod view;

#[cfg(target_family = "wasm")]
mod ffi;

pub use model::*;
pub use tree::*;
pub use update::update;
pub use update::adopt;
pub use view::{clip, devices_of, phase, view, Phase};
