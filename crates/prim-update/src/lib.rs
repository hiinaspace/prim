//! The in-app updater for an installed Prim AppImage, built on the `tough` TUF client.
//!
//! # Threat model
//!
//! Defended against: the network, the CDN and the feed host; a compromised online (CI) signing key
//! (it cannot sign roots, and what it signs is bounded by version, expiry and delegation); other
//! user accounts on the machine; and accidents: crashes, races between launchers, an inherited or
//! stale `$APPIMAGE` naming another copy, damaged state files, a clock that is wrong in either
//! direction.
//!
//! Not defended against: a process already running as the same user. It can rewrite the install, the
//! state or this program's environment directly, so the updater does not try to defend those (it
//! does not, for instance, guard against a same-user rename of the staged file between hashing it
//! and handing it to the helper). Accidents must still fail safe: when the identity of the install
//! cannot be tied to what is running, nothing is updated.
//!
//! # Policies stated once
//!
//! * First contact: the saved clock floor starts at the build time baked into the program, so a
//!   clock set before the build is refused; a stale CDN view of a first contact can only hide an
//!   update (the running version is always the floor, so it cannot cause a downgrade).
//! * A clock far ahead makes good metadata look expired and is refused as expired; the clock floor
//!   is saved only by a run that succeeded, so one such run does not strand the install.
//! * A package that was verified and staged installs offline until the saved metadata has been
//!   expired for longer than `Timeouts::offline_grace` (14 days), unless a later check withdrew it.
//! * Damaged saved state fails closed for checks (and says which file) but never stops the app from
//!   starting; a damaged staged-package record is discarded.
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
