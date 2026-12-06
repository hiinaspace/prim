//! The self-update entry points of `prim`. The work (TUF verification, staging, applying) is in the
//! `prim-update` crate; this file only turns the build's baked-in settings and the process's own facts
//! into its `Config` and acts on the result.
//!
//! `prim play` calls `on_start`: it applies a package staged earlier (local files only), starts the
//! check in the background and returns at once, so a slow or broken feed never delays the app.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use prim_update::{Config, Timeouts, UpdateReport};
use semver::Version;

pub use prim_update::private_dir;

const ROOT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/update_root.json"));
const FEED: Option<&str> = option_env!("PRIM_UPDATE_FEED");
const CHANNEL: &str = env!("PRIM_UPDATE_CHANNEL");
const PACK_ID: &str = env!("PRIM_UPDATE_PACK_ID");

/// None for a build without an update feed (a development build), and for a version that is not semver.
fn config() -> Option<Config> {
    let feed = FEED?;
    if ROOT.is_empty() {
        return None;
    }
    let current = Version::parse(prim_client::PACKAGE_VERSION).ok()?;
    let exe = std::env::current_exe().ok()?;
    Some(Config {
        root_json: ROOT.to_vec(),
        feed: url::Url::parse(&format!("{feed}/")).ok()?,
        channel: CHANNEL.into(),
        pack_id: PACK_ID.into(),
        current,
        exe,
        appimage: std::env::var_os("APPIMAGE").map(PathBuf::from),
        appdir: std::env::var_os("APPDIR").map(PathBuf::from),
        fuse_dev: PathBuf::from("/dev/fuse"),
        timeouts: Timeouts::default(),
        built_at: Some(env!("PRIM_UPDATE_BUILT_AT").into()),
    })
}

/// Before `prim play` starts anything. `args` are `prim play`'s own arguments.
pub fn on_start(args: &[String]) {
    let Some(cfg) = config() else { return };
    let start = prim_update::on_start(cfg);
    if let Some((version, image)) = start.applied {
        eprintln!("prim: now running {version}");
        let e = Command::new(&image).arg("play").arg("--no-update").args(args).exec();
        eprintln!("prim: updated, but could not restart ({e}); run prim play again");
    }
    // The background check runs on its own thread until it finishes or its deadline passes; it is
    // deliberately not waited for.
    drop(start.background);
}

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!("prim update [--check]\n\nLooks for a newer version of this install on the feed it was built with, verifies it and\nreplaces this install. --check only reports. `prim play` checks by itself in the background and\ninstalls at the next start. An install you cannot write to is never updated (Prim does not ask for\nadministrator rights).");
        return Ok(ExitCode::from(2));
    }
    let check_only = args.iter().any(|a| a == "--check");
    let cfg = config().context("this build has no update feed")?;
    let running = prim_client::PACKAGE_VERSION;
    match prim_update::update_now(&cfg, check_only).map_err(|e| anyhow::anyhow!("{e}"))? {
        UpdateReport::UpToDate => println!("prim {running} is the newest version"),
        UpdateReport::Available(v) => println!("prim {v} is available (running {running})"),
        UpdateReport::Updated(v) => println!("updated to prim {v}; run `prim play` to use it"),
    }
    Ok(ExitCode::SUCCESS)
}
