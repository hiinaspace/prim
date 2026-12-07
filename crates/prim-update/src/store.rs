//! What is kept between runs, in the install's private state directory. Nothing here is trust
//! state: a new run believes none of it.
//!
//! ```text
//! cache/           the downloaded package, named by its sha256 (reused only when its hash and length
//!                  are what this run's verified feed says; it authorizes nothing)
//! attempts.json    handoffs started per target, written before each handoff
//! lock             the per-install updater lock
//! velopack/        the helper's own working directory
//! apply.log        the helper's log
//! ```
//!
//! A directory left by an earlier build (`tuf.*`, `work.*`, `stage`, `failed.json`) is never read.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use ring::digest;

use crate::error::{Kind, Result, UpdateError};
use crate::fsx::{self, Dir};

/// How many handoffs of one target may be started before it is given up on.
pub const MAX_ATTEMPTS: u32 = 3;

fn damaged(what: &str, why: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(
        Kind::State,
        format!("the saved update state ({what}) cannot be used ({why}); not handing anything to the installer. Remove the directory .*.update next to the AppImage to start over (nothing in it is trust state)"),
    )
}

fn read_attempts(state: &Dir) -> Result<BTreeMap<String, u32>> {
    match state.read_opt("attempts.json", 1 << 16) {
        Ok(None) => Ok(BTreeMap::new()),
        Ok(Some(b)) => serde_json::from_slice(&b).map_err(|e| damaged("attempts.json", e)),
        Err(e) => Err(damaged("attempts.json", format!("{e:#}"))),
    }
}

/// How many targets (version and hash) are remembered at once.
const MAX_TARGETS: usize = 8;

/// The version part of an attempt key `<version>-<sha256 hex>`.
fn key_version(key: &str) -> Option<semver::Version> {
    key.len().checked_sub(65).and_then(|n| key.get(..n)).and_then(|v| semver::Version::parse(v).ok())
}

/// Durably count one more handoff of `key` before it is made. `Ok(None)`: it has been tried
/// `MAX_ATTEMPTS` times already. An error (unreadable or unwritable record) means do not hand off.
/// Counts are kept per target, so two signed feeds served alternately do not reset each other.
pub fn reserve_attempt(state: &Dir, key: &str) -> Result<Option<u32>> {
    let mut m = read_attempts(state)?;
    let n = m.get(key).copied().unwrap_or(0);
    if n >= MAX_ATTEMPTS {
        return Ok(None);
    }
    m.insert(key.to_string(), n + 1);
    // Bounded: drop the lowest version, preferring entries that are not at their limit.
    while m.len() > MAX_TARGETS {
        let pick = |only_open: bool| {
            m.iter().filter(|(k, c)| k.as_str() != key && (!only_open || **c < MAX_ATTEMPTS)).min_by(|(a, _), (b, _)| (key_version(a), a.as_str()).cmp(&(key_version(b), b.as_str()))).map(|(k, _)| k.clone())
        };
        let Some(victim) = pick(true).or_else(|| pick(false)) else { break };
        m.remove(&victim);
    }
    state.write_atomic("attempts.json", &serde_json::to_vec(&m).expect("serializes")).map_err(|e| damaged("attempts.json", format!("cannot be written ({e:#})")))?;
    Ok(Some(n + 1))
}

pub fn clear_attempts(state: &Dir) {
    state.remove_file("attempts.json");
}

// ---- the package cache ----

pub fn cache_name(sha256: &str) -> String {
    format!("{sha256}.nupkg")
}

/// SHA-256 and length of a regular file.
pub fn hash_file(p: &std::path::Path) -> Result<Option<(String, u64)>> {
    use std::io::Read;
    let Some(mut f) = fsx::open_regular(p).map_err(|e| UpdateError::new(Kind::Package, format!("the cached package cannot be read: {e:#}")))? else { return Ok(None) };
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut buf = vec![0u8; 1 << 16];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf).map_err(|e| UpdateError::new(Kind::Package, format!("the cached package cannot be read: {e}")))?;
        if k == 0 {
            break;
        }
        n += k as u64;
        ctx.update(&buf[..k]);
    }
    Ok(Some((crate::feed::hex(ctx.finish().as_ref()), n)))
}

pub fn cache_path(state: &Dir) -> Result<PathBuf> {
    Ok(state.private_sub("cache")?.here())
}

/// A download in progress: a new file in the cache directory that is removed again when this is
/// dropped, however that happens (an error, a timeout, the future being cancelled), unless it was
/// finished.
pub struct Part {
    pub file: File,
    path: PathBuf,
    armed: bool,
}

impl Part {
    pub fn create(cache: &Dir) -> Result<Part> {
        let name = format!(".part.{}", fsx::unique_suffix());
        let path = cache.path(&name);
        let file = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the package: {e}")))?;
        Ok(Part { file, path, armed: true })
    }

    pub fn write(&mut self, b: &[u8]) -> Result<()> {
        self.file.write_all(b).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the package: {e}")))
    }

    /// Flush and move to its final name; from here it is the cache's, not this guard's.
    pub fn finish(mut self, cache: &Dir, sha256: &str) -> Result<()> {
        let io = |e: std::io::Error| UpdateError::new(Kind::Other, format!("cannot save the package: {e}"));
        self.file.sync_all().map_err(io)?;
        fs::rename(&self.path, cache.path(&cache_name(sha256))).map_err(io)?;
        self.armed = false;
        std::fs::File::open(cache.here()).and_then(|d| d.sync_all()).map_err(io)?;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Keep only the cache entry for `sha256`: nothing half-written, nothing else.
pub fn prune_cache(cache: &Dir, sha256: &str) {
    let keep = cache_name(sha256);
    for n in cache.list().unwrap_or_default() {
        if n != keep {
            cache.remove_file(&n);
        }
    }
}

/// Remove everything left in the cache by a run that was killed (called with the updater lock held,
/// so no live download exists).
pub fn remove_partials(cache: &Dir) {
    for n in cache.list().unwrap_or_default() {
        if n.starts_with(".part.") {
            cache.remove_file(&n);
        }
    }
}
