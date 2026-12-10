//! What an update run needs to know. The shipped `prim` fills this in from values fixed when it was
//! built plus two facts about the running process; nothing here reads the environment.

use std::path::PathBuf;
use std::time::Duration;

use semver::Version;
use url::Url;

#[derive(Debug, Clone)]
pub struct Timeouts {
    /// The feed and its signature, each start to last byte.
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
    /// The public keys this build trusts for the feed, one OpenSSH public key per entry (`ssh-ed25519
    /// AAAA...` or `sk-ssh-ed25519@openssh.com AAAA...`): the current key and a backup. A valid
    /// signature from any one of them is enough. Empty: updating is disabled.
    pub keys: Vec<String>,
    /// Feed base: `releases.<channel>.json`, its signature and the packages are directly below it.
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
}

impl Config {
    /// The feed file Velopack writes for this channel, unchanged.
    pub fn feed_url(&self) -> Url {
        self.below(&format!("releases.{}.json", self.channel))
    }

    /// Its detached signature, next to it.
    pub fn signature_url(&self) -> Url {
        self.below(&format!("releases.{}.json.sig", self.channel))
    }

    pub fn package_url(&self, file: &str) -> Url {
        self.below(file)
    }

    fn below(&self, name: &str) -> Url {
        let mut f = self.feed.clone();
        if !f.path().ends_with('/') {
            f.set_path(&format!("{}/", f.path()));
        }
        f.join(name).expect("a plain file name joins")
    }
}

/// SemVer precedence: build metadata does not count. Used only to decide what is newer; identity
/// comparisons use the whole version.
pub fn prec(v: &Version) -> Version {
    let mut v = v.clone();
    v.build = semver::BuildMetadata::EMPTY;
    v
}
