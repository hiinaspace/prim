//! Platform seams for Prim's Rust side. Each module is one concern and has one public
//! face; the `cfg` lives inside, so call sites in the other crates stay free of it.
//!
//! | module      | Linux                                   | Windows                                         |
//! |-------------|-----------------------------------------|-------------------------------------------------|
//! | [`paths`]   | `$XDG_*`, `/tmp/prim-<uid>`             | `%LOCALAPPDATA%`, `%APPDATA%`                   |
//! | [`ipc`]     | Unix domain socket (0600)               | owner-only named pipe; the first instance is the lock |
//! | [`proc`]    | `setsid`, `PDEATHSIG`, signals          | one kill-on-close Job Object, children born inside it |
//! | [`clock`]   | `CLOCK_MONOTONIC`, `localtime_r`        | `QueryPerformanceCounter`, time-zone API        |
//! | [`signals`] | `SIGINT`/`SIGTERM`                      | console control events                          |
//! | [`fs`]      | modes, `flock`, `read_at`               | profile ACLs, exclusive open, `seek_read`       |
// The `mutant-*` features switch protections off so tests can prove they are needed. They
// must never be in anything that ships: a build without debug assertions (every release
// profile, including one made with `--all-features`) refuses to compile with any of them.
#[cfg(all(not(debug_assertions), any(feature = "mutant-no-job", feature = "mutant-no-pdeathsig", feature = "mutant-ignore-pdeathsig-error", feature = "mutant-no-first-instance", feature = "mutant-skip-owner-check", feature = "mutant-no-shutdown-wake", feature = "mutant-no-reset-on-vanish", feature = "mutant-sync-handle")))]
compile_error!("a mutant-* feature of prim-sys is on in a build without debug assertions; these features are for tests only");

pub mod clock;
pub mod fs;
pub mod ipc;
pub mod mpv_ipc;
pub mod paths;
#[cfg(windows)]
mod pipe;
pub mod proc;
pub mod signals;

#[cfg(all(test, windows))]
mod acl_test;
