//! What is kept between runs, all inside the install's private state directory:
//!
//! ```text
//! tuf/            the last verified root, timestamp, snapshot, targets and delegated metadata
//! stage/          at most one verified package and its staged.json
//! installed.json  what we last applied, and which file it produced
//! lock            held while anything is written
//! ```
//!
//! Rules: a missing file means "first run"; a file that is there and cannot be read or parsed
//! stops the update with a plain message, and is never replaced by a zero. Metadata is committed
//! only after every check passed, one file at a time, newest-last (timestamp is the last to
//! change), and never to a lower version than the file it replaces.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;

use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Kind, Result, UpdateError};
use crate::fsx::Dir;
use crate::identity::Install;

const META_LIMIT: u64 = 2 << 20;

fn damaged(what: &str, why: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(
        Kind::State,
        format!("the saved update state ({what}) cannot be read ({why}); not updating, and not resetting it, because that would lower rollback protection. Remove the directory .*.update next to the AppImage to start over"),
    )
}

/// The `signed.version` of a metadata file's bytes.
pub fn version_of(bytes: &[u8]) -> std::result::Result<u64, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if !v.get("signatures").is_some_and(Value::is_array) {
        return Err("no signatures".into());
    }
    v["signed"]["version"].as_u64().filter(|n| *n > 0).ok_or_else(|| "no version".to_string())
}

/// The committed metadata, preflight-parsed.
#[derive(Debug, Default)]
pub struct Committed {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Committed {
    pub fn root(&self) -> Option<&Vec<u8>> {
        self.files.get("root.json")
    }
}

fn is_meta_name(n: &str) -> bool {
    n.ends_with(".json") && n != "latest_known_time.json" && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !n.starts_with('.')
}

pub fn load_committed(tuf: &Dir) -> Result<Committed> {
    let mut c = Committed::default();
    for n in tuf.list().map_err(|e| damaged("tuf", format!("{e:#}")))? {
        if !is_meta_name(&n) {
            continue;
        }
        let bytes = tuf.read_opt(&n, META_LIMIT).map_err(|e| damaged(&n, format!("{e:#}")))?.ok_or_else(|| damaged(&n, "vanished"))?;
        version_of(&bytes).map_err(|e| damaged(&n, e))?;
        // `tough` skips its rollback check on an old file it cannot parse, so parse it as `tough`
        // does and stop here instead.
        let typed = match n.as_str() {
            "root.json" => serde_json::from_slice::<tough::schema::Signed<tough::schema::Root>>(&bytes).map(|_| ()),
            "timestamp.json" => serde_json::from_slice::<tough::schema::Signed<tough::schema::Timestamp>>(&bytes).map(|_| ()),
            "snapshot.json" => serde_json::from_slice::<tough::schema::Signed<tough::schema::Snapshot>>(&bytes).map(|_| ()),
            _ => serde_json::from_slice::<tough::schema::Signed<tough::schema::Targets>>(&bytes).map(|_| ()),
        };
        typed.map_err(|e| damaged(&n, e))?;
        c.files.insert(n, bytes);
    }
    Ok(c)
}

/// The root to start verifying from: the built-in one, or a later one this install has already
/// verified. Never an earlier one. At equal versions the built-in root is used.
pub fn trusted_root(baked: &[u8], committed: &Committed) -> Result<Vec<u8>> {
    let vb = version_of(baked).map_err(|e| UpdateError::new(Kind::Other, format!("the root built into this program is unusable ({e})")))?;
    match committed.root() {
        Some(r) if version_of(r).map_err(|e| damaged("root.json", e))? > vb => Ok(r.clone()),
        _ => Ok(baked.to_vec()),
    }
}

/// Copy a verified scratch datastore over the committed one.
pub fn commit(tuf: &Dir, scratch: &Dir, committed: &Committed) -> Result<()> {
    let mut names: Vec<String> = scratch.list()?.into_iter().filter(|n| is_meta_name(n)).collect();
    let rank = |n: &str| match n {
        "root.json" => 0,
        "timestamp.json" => 3,
        "snapshot.json" => 2,
        _ => 1,
    };
    names.sort_by_key(|n| (rank(n), n.clone()));
    for n in names {
        let Some(bytes) = scratch.read_opt(&n, META_LIMIT)? else { continue };
        let new = version_of(&bytes).map_err(|e| UpdateError::new(Kind::Other, format!("{n} from the feed: {e}")))?;
        if let Some(old) = committed.files.get(&n) {
            let old_v = version_of(old).map_err(|e| damaged(&n, e))?;
            if new < old_v {
                return Err(UpdateError::new(Kind::Behind, format!("{n} would go back from version {old_v} to {new}; not saved")));
            }
            if *old == bytes {
                continue;
            }
        }
        tuf.write_atomic(&n, &bytes)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Installed {
    pub version: String,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Staged {
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub length: u64,
    pub channel: String,
    pub pack_id: String,
}

fn read_json<T: for<'de> Deserialize<'de>>(d: &Dir, name: &str) -> Result<Option<T>> {
    match d.read_opt(name, META_LIMIT).map_err(|e| damaged(name, format!("{e:#}")))? {
        None => Ok(None),
        Some(b) => serde_json::from_slice(&b).map(Some).map_err(|e| damaged(name, e)),
    }
}

pub fn read_installed(install: &Install) -> Result<Option<Installed>> {
    read_json(&install.state, "installed.json")
}

pub fn read_staged(stage: &Dir) -> Result<Option<Staged>> {
    read_json(stage, "staged.json")
}

pub fn fingerprint(install: &Install) -> Option<Installed> {
    let m = fs::metadata(&install.image).ok()?;
    Some(Installed { version: String::new(), dev: m.dev(), ino: m.ino(), size: m.size(), mtime_ns: m.mtime() * 1_000_000_000 + m.mtime_nsec() })
}

pub fn write_installed(install: &Install, v: &Version) -> Result<()> {
    let mut f = fingerprint(install).ok_or_else(|| UpdateError::new(Kind::Other, "the AppImage vanished after the update"))?;
    f.version = v.to_string();
    install.state.write_atomic("installed.json", &serde_json::to_vec(&f).expect("serializes"))?;
    Ok(())
}

/// The version this install is known to be at beyond the running one: what we applied last, if the
/// file on disk is still the one that came out of it.
pub fn installed_floor(install: &Install) -> Result<Option<Version>> {
    let Some(rec) = read_installed(install)? else { return Ok(None) };
    let v = Version::parse(&rec.version).map_err(|e| damaged("installed.json", e))?;
    Ok(match fingerprint(install) {
        Some(f) if f.dev == rec.dev && f.ino == rec.ino && f.size == rec.size && f.mtime_ns == rec.mtime_ns => Some(v),
        _ => None,
    })
}
