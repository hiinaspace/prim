//! The self-update entry points of `prim`. The work (signature check, download, applying) is in the
//! `prim-update` crate; this file only turns the build's baked-in settings and the process's own facts
//! into its `Config` and acts on the result.
//!
//! `prim play` calls `on_start`, which starts the update run in the background and returns at once:
//! nothing on the launch path reads update state or waits for the network.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use prim_update::{Config, Outcome, Timeouts};
use semver::Version;

const KEYS: &str = include_str!(concat!(env!("OUT_DIR"), "/update_keys.txt"));
const FEED: Option<&str> = option_env!("PRIM_UPDATE_FEED");
const CHANNEL: &str = env!("PRIM_UPDATE_CHANNEL");
const PACK_ID: &str = env!("PRIM_UPDATE_PACK_ID");

/// None for a build without an update feed (a development build), and for a version that is not semver.
fn config() -> Option<Config> {
    let feed = FEED?;
    let keys: Vec<String> = KEYS.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
    if keys.is_empty() {
        return None;
    }
    let current = Version::parse(prim_client::PACKAGE_VERSION).ok()?;
    let exe = std::env::current_exe().ok()?;
    Some(Config {
        keys,
        feed: url::Url::parse(&format!("{feed}/")).ok()?,
        channel: CHANNEL.into(),
        pack_id: PACK_ID.into(),
        current,
        exe,
        appimage: std::env::var_os("APPIMAGE").map(PathBuf::from),
        timeouts: Timeouts::default(),
    })
}

/// Before `prim play` starts anything. The update run is on its own thread; it is deliberately not
/// waited for, and if `prim play` exits first the run ends with it.
pub fn on_start() {
    let Some(cfg) = config() else { return };
    drop(prim_update::spawn(cfg));
}

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!("prim update [--check]\n\nLooks for a newer version of this install on the feed it was built with, verifies it and\nreplaces this install. --check only reports. `prim play` does the same by itself in the\nbackground and the new version runs at the next start. An install you cannot write to is never updated (Prim does not ask for\nadministrator rights).");
        return Ok(ExitCode::from(2));
    }
    let check_only = args.iter().any(|a| a == "--check");
    let cfg = config().context("this build has no update feed or no update signing keys, so updating is disabled")?;
    let running = prim_client::PACKAGE_VERSION;
    match prim_update::update_now(&cfg, check_only).map_err(|e| anyhow::anyhow!("{e}"))? {
        Outcome::UpToDate => println!("prim {running} is the newest version"),
        Outcome::Available(v) => println!("prim {v} is available (running {running})"),
        Outcome::Installed(v) => println!("updated to prim {v}; run `prim play` to use it"),
        Outcome::GaveUp(v) => println!("prim {v} could not be installed after several tries; it will be tried again when a newer one is released"),
        Outcome::Busy => println!("another update of this install is running; try again in a moment"),
    }
    Ok(ExitCode::SUCCESS)
}
