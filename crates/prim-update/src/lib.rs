//! The in-app updater for an installed Prim AppImage, built on the `tough` TUF client.
//!
//! The design rule: every rule about roles, keys, versions, floors and expiry belongs to `tough`.
//! This crate gives `tough` a private copy of its datastore, always starting from the root built
//! into the program (so it walks any key rotations itself), saves the copy whole if the check
//! succeeded and throws it away if not, and then does what `tough` cannot know: choose a package,
//! check that it says what was signed, check that the file to replace is really this build's own
//! install, and run Velopack's helper.
//!
//! # Threat model
//!
//! Defended against: the network, the CDN and the feed host; a compromised online (CI) signing key
//! (it cannot sign roots, and what it signs is bounded by version, expiry and delegation); other
//! user accounts on the machine; and accidents: crashes, races between launchers, an inherited or
//! stale `$APPIMAGE` naming another copy, damaged state files, a clock set wrongly.
//!
//! Out of scope, deliberately: a process already running as the same user (it can rewrite the
//! install, the state and this program's environment directly); freshness on a first contact beyond
//! the build time baked into the program (the running version is always the floor, so a stale view
//! can only hide an update, never cause a downgrade); migrating installs made by earlier builds.
//!
//! # Policies stated once
//!
//! * `prim play` starts at once and never reads update state on its launch path. An update runs in
//!   the background and installs for the next start.
//! * A package reaches the helper only from the process that verified it against the online feed
//!   in that same run (`engine`). Saved state and cached bytes authorize nothing.
//! * One updater per install at a time; a second one skips, it never waits.
//! * Damaged saved state fails the check closed (and says which file) but never stops the app.
//! * The running version is the floor: an offer that is not newer is no update.
//! * Channel evidence is the signed delegated role name.
//! * A known limitation of `tough` 0.24: after a root rotation that changes the timestamp or
//!   snapshot keys, those two roles' saved versions are cleared at the next check (it replays from
//!   the baked root), so a replay of an older timestamp or snapshot signed by the new keys is not
//!   caught by version at that one check; expiry, signatures and the targets floor still hold.

pub mod config;
pub mod engine;
pub mod error;
pub mod feed;
pub mod fsx;
pub mod identity;
pub mod package;
pub mod store;

pub use config::{Config, Timeouts};
pub use engine::{spawn, update_now, Background, Outcome};
pub use error::{Kind, UpdateError};
pub use fsx::private_dir;
pub use identity::Install;
