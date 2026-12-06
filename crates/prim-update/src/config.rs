//! What an update run needs to know. The shipped `prim` fills this in from values fixed when it was
//! built plus two facts about the running process; nothing here reads the environment.

use std::path::PathBuf;
use std::time::Duration;

use semver::Version;
use url::Url;

#[derive(Debug, Clone)]
pub struct Timeouts {
    /// One metadata request, start to last byte.
    pub metadata_request: Duration,
    /// One package request, start to last byte.
    pub package_request: Duration,
    /// The whole background check and download: nothing runs longer.
    pub overall: Duration,
    /// UpdateNix, from start to exit.
    pub apply: Duration,
    /// Waiting for another updater of the same install, at the point of applying.
    pub lock_wait: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            metadata_request: Duration::from_secs(15),
            package_request: Duration::from_secs(20 * 60),
            overall: Duration::from_secs(30 * 60),
            apply: Duration::from_secs(120),
            lock_wait: Duration::from_secs(20),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// The trusted `root.json`, as shipped in this build.
    pub root_json: Vec<u8>,
    /// Feed base: metadata is under `metadata/`, packages under `targets/`.
    pub feed: Url,
    pub channel: String,
    pub pack_id: String,
    /// The version of the running binary.
    pub current: Version,
    /// This executable (`current_exe`).
    pub exe: PathBuf,
    /// `$APPIMAGE` and `$APPDIR` as the AppImage runtime set them, captured once at start.
    pub appimage: Option<PathBuf>,
    pub appdir: Option<PathBuf>,
    /// The FUSE device whose holder is the AppImage's mount daemon (`/dev/fuse`).
    pub fuse_dev: PathBuf,
    pub timeouts: Timeouts,
}

impl Config {
    pub fn metadata_url(&self) -> Url {
        base(&self.feed, "metadata/")
    }

    pub fn targets_url(&self) -> Url {
        base(&self.feed, "targets/")
    }
}

fn base(feed: &Url, sub: &str) -> Url {
    let mut f = feed.clone();
    if !f.path().ends_with('/') {
        f.set_path(&format!("{}/", f.path()));
    }
    f.join(sub).expect("a relative path joins")
}

/// SemVer precedence: build metadata does not count.
pub fn prec(v: &Version) -> Version {
    let mut v = v.clone();
    v.build = semver::BuildMetadata::EMPTY;
    v
}
