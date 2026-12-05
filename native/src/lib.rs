mod cowatch;
mod media;
mod menu;
mod movie;
mod network;
mod pose;
mod prim_client;
mod rt;
mod session;
mod xr_monitor;
pub mod viseme;
use godot::prelude::*;
struct PrimExtension;
#[gdextension]
unsafe impl ExtensionLibrary for PrimExtension {}
