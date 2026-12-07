//! Reading the signed feed with `tough` (root, timestamp, snapshot, targets, one delegated role per
//! channel), and choosing what it offers for our channel and pack.
//!
//! Target names are `<channel>@<pack>-<version>-full.nupkg`, with `custom` fields saying the same
//! (`kind`, `pack_id`, `channel`, `version`). The delegation for a channel can only sign names
//! under `<channel>@`, which `tough` enforces; this module additionally refuses an entry for our
//! channel whose own fields disagree with its name or with this build.
//!
//! Every load starts from the root built into this program and lets `tough` walk any rotations
//! (up to `MAX_ROOT_UPDATES` of them) against the datastore it is given. Nothing here keeps or
//! judges versions, keys or expiry on its own: that is `tough`'s job.

use std::collections::BTreeSet;
use std::path::Path;

use async_trait::async_trait;
use semver::Version;
use tough::{ExpirationEnforcement, HttpTransport, HttpTransportBuilder, Limits, Repository, RepositoryLoader, Transport, TransportError, TransportStream};
use url::Url;

use crate::config::{prec, Config};
use crate::error::{classify, Kind, Result, UpdateError};

/// Far above any chain a feed will publish; the overall deadline is what actually bounds a walk.
const MAX_ROOT_UPDATES: u64 = 1024;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub version: Version,
    pub name: tough::TargetName,
    pub file: String,
    pub length: u64,
    pub sha256: String,
}

pub struct Loaded {
    pub repo: Repository,
    pub candidate: Option<Candidate>,
}

/// Metadata and packages go through two transports: a short deadline for the small signed files,
/// a long one for the package itself.
#[derive(Clone, Debug)]
struct Split {
    meta: HttpTransport,
    pkg: HttpTransport,
}

#[async_trait]
impl Transport for Split {
    async fn fetch(&self, url: Url) -> std::result::Result<TransportStream, TransportError> {
        if url.path().ends_with(".json") {
            self.meta.fetch(url).await
        } else {
            self.pkg.fetch(url).await
        }
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Load the feed against `datastore` (a directory this run owns; `tough` reads its floors from it
/// and writes what it verified into it).
pub async fn load(cfg: &Config, datastore: &Path) -> Result<Loaded> {
    let t = &cfg.timeouts;
    let transport = Split {
        meta: HttpTransportBuilder::new()
            .timeout(t.metadata_request)
            .connect_timeout(t.metadata_request.min(std::time::Duration::from_secs(8)))
            .tries(2)
            .initial_backoff(std::time::Duration::from_millis(200))
            .build(),
        pkg: HttpTransportBuilder::new().timeout(t.package_request).connect_timeout(std::time::Duration::from_secs(10)).tries(3).build(),
    };
    let limits = Limits { max_root_size: 256 << 10, max_targets_size: 512 << 10, max_timestamp_size: 256 << 10, max_snapshot_size: 256 << 10, max_root_updates: MAX_ROOT_UPDATES };
    let repo = RepositoryLoader::new(&cfg.root_json, cfg.metadata_url(), cfg.targets_url())
        .transport(transport)
        .datastore(datastore)
        .limits(limits)
        .expiration_enforcement(ExpirationEnforcement::Safe)
        .load()
        .await
        .map_err(|e| classify(&e))?;
    if !repo.root().signed.consistent_snapshot {
        return Err(UpdateError::new(Kind::Malformed, "the update feed's root does not use consistent snapshots, which this updater requires; refusing the feed"));
    }
    let candidate = choose(cfg, &repo)?;
    Ok(Loaded { repo, candidate })
}

/// The earliest moment any role this load relied on expires.
pub fn earliest_expiry(cfg: &Config, repo: &Repository) -> jiff::Timestamp {
    let mut v = vec![repo.root().signed.expires, repo.timestamp().signed.expires, repo.snapshot().signed.expires, repo.targets().signed.expires];
    if let Some(t) = repo.delegated_role(&cfg.channel).and_then(|r| r.targets.as_ref()) {
        v.push(t.signed.expires);
    }
    v.into_iter().min().expect("not empty")
}

fn malformed(name: &str, why: &str) -> UpdateError {
    UpdateError::new(Kind::Malformed, format!("the update feed lists {name}, but {why}; refusing the whole feed"))
}

fn choose(cfg: &Config, repo: &Repository) -> Result<Option<Candidate>> {
    // Channel evidence comes from signed delegation names, never from target names: a feed with no
    // role for our channel is not our feed, whatever it lists, and is refused before anything is saved.
    let roles: BTreeSet<String> = repo.targets().signed.delegations.as_ref().map(|d| d.roles.iter().map(|r| r.name.clone()).collect()).unwrap_or_default();
    if !roles.contains(&cfg.channel) {
        let list: Vec<_> = roles.into_iter().collect();
        let have = if list.is_empty() { "no channels".to_string() } else { format!("the channel(s) {}", list.join(", ")) };
        return Err(UpdateError::new(Kind::WrongChannel, format!("this update feed carries {have}, not {}; ignoring it (is the feed address right?)", cfg.channel)));
    }
    let mut best: Option<Candidate> = None;
    for (name, t) in repo.all_targets() {
        let raw = name.raw();
        let Some((ch, file)) = raw.split_once('@') else { continue };
        if ch != cfg.channel {
            continue;
        }
        let custom = |k: &str| t.custom.get(k).and_then(|v| v.as_str());
        if custom("kind") != Some("velopack-full") {
            return Err(malformed(raw, "it is not a full package"));
        }
        if custom("channel") != Some(cfg.channel.as_str()) {
            return Err(malformed(raw, "its channel field disagrees with its name"));
        }
        if custom("pack_id") != Some(cfg.pack_id.as_str()) {
            return Err(malformed(raw, &format!("it is not for pack {}", cfg.pack_id)));
        }
        let Some(ver) = custom("version").and_then(|v| Version::parse(v).ok()) else {
            return Err(malformed(raw, "it has no usable version"));
        };
        if file != format!("{}-{}-full.nupkg", cfg.pack_id, ver) {
            return Err(malformed(raw, "its file name disagrees with its version"));
        }
        let c = Candidate { version: ver, name: name.clone(), file: file.to_string(), length: t.length, sha256: hex(&t.hashes.sha256.clone().into_vec()) };
        if best.as_ref().is_none_or(|b| prec(&c.version) > prec(&b.version)) {
            best = Some(c);
        }
    }
    Ok(best)
}
