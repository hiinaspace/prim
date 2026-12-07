//! What is kept between runs, in the install's private state directory:
//!
//! ```text
//! tuf.current      one line: the name of the committed generation
//! tuf.<nonce>/     a generation: a whole datastore `tough` wrote during one successful check
//! cache/           the last downloaded package, named by its sha256 (a cache; authorizes nothing)
//! attempts.json    handoffs started per target, written before each handoff
//! lock             the per-install updater lock
//! work.*/          scratch of a run in progress
//! ```
//!
//! `tough` owns the contents of a generation (floors, the clock, everything). This module only
//! gives it a private copy to work in, and commits the copy as a whole: the finished directory is
//! flushed and renamed into place, then the pointer file is switched atomically. A check that fails
//! or is cut off changes nothing, and a crash leaves either the old generation or the new one.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use ring::digest;
use tough::schema::{Signed, Snapshot, Targets, Timestamp};

use crate::error::{Kind, Result, UpdateError};
use crate::fsx::{self, Dir};

const POINTER: &str = "tuf.current";
const TIME_FILE: &str = "latest_known_time.json";
/// The files of a generation that carry floors, all required together.
const FLOOR_FILES: [&str; 3] = ["timestamp.json", "snapshot.json", "targets.json"];
const META_LIMIT: u64 = 2 << 20;
/// How many handoffs of one target may be started before it is given up on.
pub const MAX_ATTEMPTS: u32 = 3;

fn damaged(what: &str, why: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(
        Kind::State,
        format!("the saved update state ({what}) cannot be read ({why}); not updating, and not resetting it, because that would lower rollback protection. Remove the directory .*.update next to the AppImage to start over"),
    )
}

fn is_gen_name(n: &str) -> bool {
    n.strip_prefix("tuf.").is_some_and(|r| r.len() >= 16 && r.chars().all(|c| c.is_ascii_hexdigit() || c == '-') )
}

fn parse_time(bytes: &[u8]) -> std::result::Result<jiff::Timestamp, String> {
    let s: String = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    s.parse::<jiff::Timestamp>().map_err(|e| e.to_string())
}

/// Every floor file parses as what `tough` will read it as, and the saved clock is a real time. A
/// file `tough` cannot parse is skipped by it, which would silently drop a floor, so this stops first.
pub fn validate(dir: &Dir, what: &str) -> Result<()> {
    let get = |n: &str| -> Result<Vec<u8>> {
        dir.read_opt(n, META_LIMIT).map_err(|e| damaged(what, format!("{e:#}")))?.ok_or_else(|| damaged(what, format!("{n} is missing")))
    };
    parse_time(&get(TIME_FILE)?).map_err(|e| damaged(what, format!("{TIME_FILE}: {e}")))?;
    serde_json::from_slice::<Signed<Timestamp>>(&get("timestamp.json")?).map_err(|e| damaged(what, format!("timestamp.json: {e}")))?;
    serde_json::from_slice::<Signed<Snapshot>>(&get("snapshot.json")?).map_err(|e| damaged(what, format!("snapshot.json: {e}")))?;
    serde_json::from_slice::<Signed<Targets>>(&get("targets.json")?).map_err(|e| damaged(what, format!("targets.json: {e}")))?;
    Ok(())
}

/// The committed generation's name, if any. A pointer that is unreadable or names something that is
/// not a valid generation is damage.
pub fn current(state: &Dir) -> Result<Option<String>> {
    let Some(b) = state.read_opt(POINTER, 256).map_err(|e| damaged(POINTER, format!("{e:#}")))? else { return Ok(None) };
    let name = String::from_utf8(b).map_err(|_| damaged(POINTER, "not text"))?.trim().to_string();
    if !is_gen_name(&name) {
        return Err(damaged(POINTER, "it does not name a saved generation"));
    }
    Ok(Some(name))
}

/// Fill `ds` (a fresh directory of this run) with a copy of the committed generation, or, on first
/// contact, with the clock floor of the build time. Returns nothing: `tough` takes it from there.
pub fn populate(state: &Dir, current: Option<&str>, ds: &Dir, built_at: Option<&str>) -> Result<()> {
    match current {
        Some(name) => {
            let gen = state.private_sub(name).map_err(|e| damaged(name, format!("{e:#}")))?;
            validate(&gen, name)?;
            for n in FLOOR_FILES.iter().chain([&TIME_FILE]) {
                let b = gen.read_opt(n, META_LIMIT).map_err(|e| damaged(name, format!("{e:#}")))?.ok_or_else(|| damaged(name, format!("{n} is missing")))?;
                ds.write_atomic(n, &b)?;
            }
        }
        None => {
            if let Some(b) = built_at {
                parse_time(&serde_json::to_vec(b).expect("serializes")).map_err(|e| UpdateError::new(Kind::Other, format!("the build time baked into this program is unusable ({e})")))?;
                ds.write_atomic(TIME_FILE, &serde_json::to_vec(b).expect("serializes"))?;
            }
        }
    }
    Ok(())
}

/// After a root rotated the targets keys, the old floors of the old keys are not the new keys' floors.
/// Forget the three floor files (the clock stays) so the load can be tried once more.
pub fn forget_floors(ds: &Dir) {
    for n in FLOOR_FILES {
        ds.remove_file(n);
    }
}

fn sync_dir(p: &std::path::Path) -> Result<()> {
    File::open(p).and_then(|f| f.sync_all()).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the update state: {e}")))
}

/// Make the datastore `ds_name` (a directory inside `scratch`) the committed generation.
pub fn commit(state: &Dir, scratch: &Dir, ds_name: &str) -> Result<()> {
    let ds = scratch.private_sub(ds_name)?;
    validate(&ds, "this check's result")?;
    // Versioned delegated-role files accumulate and carry no floor of their own (the snapshot pins
    // them); only what is needed to start the next check is kept.
    for n in ds.list()? {
        if !FLOOR_FILES.contains(&n.as_str()) && n != TIME_FILE && n != "root.json" {
            ds.remove_file(&n);
        }
    }
    for n in ds.list()? {
        let f = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(ds.path(&n)).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the update state: {e}")))?;
        f.sync_all().map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the update state: {e}")))?;
    }
    sync_dir(&ds.here())?;
    let name = format!("tuf.{}", fsx::unique_suffix().replace('.', "-"));
    let name = format!("tuf.{:0>16}", name.trim_start_matches("tuf."));
    fs::rename(scratch.path(ds_name), state.path(&name)).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the update state: {e}")))?;
    sync_dir(&state.here())?;
    state.write_atomic(POINTER, name.as_bytes())?;
    // The pointer is durable; older generations are now garbage.
    for n in state.list().unwrap_or_default() {
        if is_gen_name(&n) && n != name {
            state.remove_tree(&n);
        }
    }
    Ok(())
}

/// Remove generations nothing points at (a run that died between the rename and the pointer).
pub fn sweep(state: &Dir) {
    let keep = current(state).ok().flatten();
    for n in state.list().unwrap_or_default() {
        if is_gen_name(&n) && keep.as_deref() != Some(&n) {
            state.remove_tree(&n);
        }
    }
}

// ---- handoff attempts ----

fn read_attempts(state: &Dir) -> Result<BTreeMap<String, u32>> {
    match state.read_opt("attempts.json", 1 << 16) {
        Ok(None) => Ok(BTreeMap::new()),
        Ok(Some(b)) => serde_json::from_slice(&b).map_err(|e| damaged("attempts.json", e)),
        Err(e) => Err(damaged("attempts.json", format!("{e:#}"))),
    }
}

/// Durably count one more handoff of `key` before it is made. `Ok(None)`: it has been tried
/// `MAX_ATTEMPTS` times already. An error (unreadable or unwritable record) means do not hand off.
pub fn reserve_attempt(state: &Dir, key: &str) -> Result<Option<u32>> {
    let mut m = read_attempts(state)?;
    let n = m.get(key).copied().unwrap_or(0);
    if n >= MAX_ATTEMPTS {
        return Ok(None);
    }
    // Only the target being tried is kept; an old target's count is of no use.
    m.clear();
    m.insert(key.to_string(), n + 1);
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

/// A new file in the cache directory for a download in progress.
pub fn part_file(cache: &Dir) -> Result<(File, String)> {
    let name = format!(".part.{}", fsx::unique_suffix());
    let f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(cache.path(&name)).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the package: {e}")))?;
    Ok((f, name))
}

pub fn finish_part(cache: &Dir, mut f: File, part: &str, sha256: &str) -> Result<()> {
    f.flush().ok();
    f.sync_all().map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the package: {e}")))?;
    fs::rename(cache.path(part), cache.path(&cache_name(sha256))).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the package: {e}")))?;
    cache.write_atomic(".sync", b"").ok();
    cache.remove_file(".sync");
    Ok(())
}

/// Keep only the cache entry for `sha256` (and nothing half-written).
pub fn prune_cache(cache: &Dir, sha256: &str) {
    let keep = cache_name(sha256);
    for n in cache.list().unwrap_or_default() {
        if n != keep {
            cache.remove_file(&n);
        }
    }
}
