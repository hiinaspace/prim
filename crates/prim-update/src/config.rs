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
    /// Check and download together: nothing runs longer. (The helper has its own limit below.)
    pub overall: Duration,
    /// UpdateNix, from start to exit.
    pub apply: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts { metadata_request: Duration::from_secs(15), package_request: Duration::from_secs(20 * 60), overall: Duration::from_secs(30 * 60), apply: Duration::from_secs(120) }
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
    /// `$APPIMAGE` as the AppImage runtime set it, captured once at start. It is only a claim about
    /// which file to replace: the file's own contents must agree with this build (see `identity`).
    pub appimage: Option<PathBuf>,
    pub timeouts: Timeouts,
    /// When this build was made (RFC 3339, UTC). A first run with no saved time takes it as the
    /// earliest the clock can truthfully read, so a clock set before the build is refused rather than
    /// believed. `None` for tests that do not care.
    pub built_at: Option<String>,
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
