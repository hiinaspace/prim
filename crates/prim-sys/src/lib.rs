//! Platform seams for Prim's Rust side. Each module is one concern and has one public
//! face; the `cfg` lives inside, so call sites in the other crates stay free of it.
//!
//! | module      | Linux                                   | Windows                                         |
//! |-------------|-----------------------------------------|-------------------------------------------------|
//! | [`paths`]   | `$XDG_*`, `/tmp/prim-<uid>`             | `%LOCALAPPDATA%`, `%APPDATA%`                   |
//! | [`ipc`]     | Unix domain socket                      | loopback TCP + per-user secret in an endpoint file |
//! | [`proc`]    | `setsid`, `PDEATHSIG`, signals          | creation flags, kill-on-close Job Object        |
//! | [`clock`]   | `CLOCK_MONOTONIC`, `localtime_r`        | `QueryPerformanceCounter`, time-zone API        |
//! | [`signals`] | `SIGINT`/`SIGTERM`                      | console control events                          |
//! | [`fs`]      | modes, `flock`, `read_at`               | profile ACLs, exclusive open, `seek_read`       |

pub mod clock;
pub mod fs;
pub mod ipc;
pub mod mpv_ipc;
pub mod paths;
pub mod proc;
pub mod signals;

#[cfg(all(test, windows))]
mod acl_test;
