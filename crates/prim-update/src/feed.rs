//! Fetching the signed feed, and choosing what it offers.
//!
//! The feed is Velopack's own `releases.<channel>.json`, exactly as `vpk` wrote it, with its detached
//! signature beside it (`releases.<channel>.json.sig`, see `sig`). The signature is checked over the
//! bytes as received, before any of it is parsed. Only then is the JSON read: the newest FULL entry
//! for this pack id whose version is strictly newer (SemVer precedence) than the running one is the
//! offer. An entry for our pack that is malformed refuses the whole feed.

use std::collections::BTreeSet;
use std::time::Duration;

use futures::StreamExt;
use semver::Version;
use serde::Deserialize;

use crate::config::{prec, Config};
use crate::error::{Kind, Result, UpdateError};

/// A feed of a few releases is a few KiB; this is far above any real one.
pub const MAX_FEED: u64 = 1 << 20;
/// No package of this product comes near it.
pub const MAX_PACKAGE: u64 = 4 << 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub version: Version,
    /// A plain file name, below the feed base.
    pub file: String,
    pub length: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct RawFeed {
    #[serde(rename = "Assets")]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    #[serde(rename = "PackageId")]
    package_id: String,
    #[serde(rename = "Version")]
    version: String,
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "FileName")]
    file_name: String,
    #[serde(rename = "SHA256", default)]
    sha256: String,
    #[serde(rename = "Size")]
    size: u64,
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn malformed(what: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(Kind::Malformed, format!("the update feed is not usable: {what}; refusing it"))
}

fn plain_file_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 200 && !n.starts_with('.') && n.ends_with("-full.nupkg") && n.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// Choose the offer from signed feed bytes. `Ok(None)`: nothing newer than `cfg.current`.
pub fn choose(cfg: &Config, bytes: &[u8]) -> Result<Option<Candidate>> {
    let raw: RawFeed = serde_json::from_slice(bytes).map_err(|e| malformed(format!("it is not a Velopack feed ({e})")))?;
    let mut seen = BTreeSet::new();
    let mut best: Option<Candidate> = None;
    for a in raw.assets {
        if a.package_id != cfg.pack_id || a.kind != "Full" {
            continue;
        }
        let ver = Version::parse(&a.version).map_err(|e| malformed(format!("{} has no usable version ({e})", a.file_name)))?;
        if !seen.insert(ver.to_string()) {
            return Err(malformed(format!("it lists {} {ver} twice", a.package_id)));
        }
        if !plain_file_name(&a.file_name) {
            return Err(malformed(format!("{:?} is not a plain package file name", a.file_name)));
        }
        let sha = a.sha256.to_ascii_lowercase();
        if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(malformed(format!("{} has no SHA-256", a.file_name)));
        }
        if a.size == 0 || a.size > MAX_PACKAGE {
            return Err(malformed(format!("{} has an unusable size", a.file_name)));
        }
        let c = Candidate { version: ver, file: a.file_name, length: a.size, sha256: sha };
        // Newest by precedence; between versions that differ only in build metadata, the greater.
        if best.as_ref().is_none_or(|b| (prec(&c.version), &c.version) > (prec(&b.version), &b.version)) {
            best = Some(c);
        }
    }
    Ok(best.filter(|c| prec(&c.version) > prec(&cfg.current)))
}

fn unreachable(what: &str, e: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(Kind::Unreachable, format!("{what} could not be read ({e}); it may be down or part-way through publishing, will retry next start"))
}

pub fn client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout.min(Duration::from_secs(10)))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent("prim-update")
        .build()
        .map_err(|e| UpdateError::new(Kind::Other, format!("no http client: {e}")))
}

/// A response that is 200 and not longer than `cap`; the body is read as a stream so a lie about the
/// length cannot get past the cap either.
pub async fn get(c: &reqwest::Client, url: url::Url, cap: u64, what: &str) -> Result<Vec<u8>> {
    let r = c.get(url).send().await.map_err(|e| unreachable(what, e))?;
    if !r.status().is_success() {
        let missing = r.status() == reqwest::StatusCode::NOT_FOUND;
        let kind = if missing && what.contains("signature") { Kind::Signature } else { Kind::Unreachable };
        return Err(UpdateError::new(kind, format!("{what} is not available (HTTP {}); ignoring the feed this time", r.status())));
    }
    if r.content_length().is_some_and(|n| n > cap) {
        return Err(UpdateError::new(Kind::Malformed, format!("{what} is larger than the {cap} bytes this updater accepts; refusing it")));
    }
    let mut out = Vec::new();
    let mut s = r.bytes_stream();
    while let Some(b) = s.next().await {
        let b = b.map_err(|e| unreachable(what, e))?;
        if out.len() as u64 + b.len() as u64 > cap {
            return Err(UpdateError::new(Kind::Malformed, format!("{what} is larger than the {cap} bytes this updater accepts; refusing it")));
        }
        out.extend_from_slice(&b);
    }
    Ok(out)
}
