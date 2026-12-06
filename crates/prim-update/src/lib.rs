//! The in-app updater for an installed Prim AppImage, built on the `tough` TUF client.
//!
//! See `engine` for what runs when, `identity` for how the install to replace is established,
//! `feed` for the metadata and channel checks and `state` for what is saved between runs.

pub mod config;
pub mod engine;
pub mod error;
pub mod feed;
pub mod fsx;
pub mod identity;
pub mod package;
pub mod state;

pub use config::{Config, Timeouts};
pub use engine::{apply_staged, check_and_stage, check_blocking, on_start, update_now, Background, Outcome, Start, UpdateReport};
pub use error::{Kind, UpdateError};
pub use fsx::private_dir;
pub use identity::Install;
