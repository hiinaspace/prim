//! The in-app updater for an installed Prim AppImage: Velopack's own feed and helper, under one
//! pinned-key signature.
//!
//! The publisher signs Velopack's per-channel feed file (`releases.<channel>.json`, unchanged) with
//! an ssh key; the signature (sshsig, namespace `prim-release:<pack id>:<channel>`) sits next to it.
//! A build bakes the pack id, channel, feed address and a short list of allowed public keys. The
//! feed host and the CDN are not trusted: they can serve bytes, not make them acceptable. The
//! package is then held to the feed's size and SHA-256 and to its own manifest, the file to replace
//! is held to the running build's identity by content, and Velopack's helper does the replacing.
//!
//! # Threat model
//!
//! Defended against: the network, the CDN and the feed host; other user accounts on the machine; and
//! accidents: crashes, races between launchers, an inherited or stale `$APPIMAGE` naming another
//! copy, damaged state files.
//!
//! Accepted limits, deliberately:
//! * No trust state is kept on disk, so a replayed old signed feed can only withhold an update; it
//!   can never downgrade (the running version is the floor and only strictly newer is offered).
//! * There is no freshness or freeze protection: a feed host that serves an old signed feed hides
//!   new releases until it stops.
//! * Revoking a key needs a new build (the keys are baked in).
//! * A process already running as the same user (it can rewrite the install and this program's
//!   environment directly); the helper replaces a pathname after our last identity check; a hung
//!   holder keeps the per-install lock until it exits.
//!
//! # Policies stated once
//!
//! * `prim play` starts at once and never reads update state on its launch path. An update runs in
//!   the background and installs for the next start.
//! * A package reaches the helper only from the process that verified the signed feed in that same
//!   run (`engine`). The cache and the attempt record authorize nothing.
//! * One updater per install at a time; a second one skips, it never waits.
//! * Damaged attempt state fails closed (and says which file) but never stops the app.
//! * The running version is the floor: an offer that is not strictly newer is no update.
//! * Identity (a package's manifest, the file to replace) is the whole version string, build
//!   metadata included; SemVer precedence only decides what is newer.

pub mod config;
pub mod engine;
pub mod error;
pub mod feed;
pub mod fsx;
pub mod identity;
pub mod package;
pub mod sig;
pub mod store;

pub use config::{Config, Timeouts};
pub use engine::{spawn, update_now, Background, Outcome};
pub use error::{Kind, UpdateError};
pub use fsx::private_dir;
pub use identity::Install;
