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

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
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
    /// The latest time this install has seen (`tough`'s `latest_known_time.json`), if saved.
    pub time: Option<Vec<u8>>,
    /// Timestamp or snapshot files signed by keys the saved root no longer trusts (a root rotated
    /// them away). They are not floors any more; the next commit replaces them.
    pub stale: BTreeSet<String>,
}

impl Committed {
    pub fn root(&self) -> Option<&Vec<u8>> {
        self.files.get("root.json")
    }
}

const TIME_FILE: &str = "latest_known_time.json";

fn is_meta_name(n: &str) -> bool {
    n.ends_with(".json") && n != TIME_FILE && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !n.starts_with('.')
}

/// `<digits>.<role>.json`: a delegated role of a consistent snapshot (the top-level files have no prefix).
fn is_role_file(n: &str) -> bool {
    n.split_once('.').is_some_and(|(v, rest)| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) && rest != "root.json" && rest.ends_with(".json"))
}

fn key_ids_of_root(root: &[u8], role: &str) -> Option<BTreeSet<String>> {
    let v: Value = serde_json::from_slice(root).ok()?;
    Some(v["signed"]["roles"][role]["keyids"].as_array()?.iter().filter_map(|k| k.as_str().map(String::from)).collect())
}

/// Is `file` signed by at least one key that `root` trusts for `role`?
pub fn signed_by_current_keys(root: &[u8], role: &str, file: &[u8]) -> bool {
    let (Some(trusted), Ok(v)) = (key_ids_of_root(root, role), serde_json::from_slice::<Value>(file)) else { return false };
    v["signatures"].as_array().is_some_and(|s| s.iter().any(|x| x["keyid"].as_str().is_some_and(|k| trusted.contains(k))))
}

/// Role files the snapshot lists, as the saved file names.
fn listed_role_files(snapshot: &[u8]) -> std::result::Result<Vec<String>, String> {
    let v: Value = serde_json::from_slice(snapshot).map_err(|e| e.to_string())?;
    let meta = v["signed"]["meta"].as_object().ok_or("the snapshot lists no files")?;
    let mut out = Vec::new();
    for (k, m) in meta {
        if k == "targets.json" {
            continue;
        }
        let ver = m["version"].as_u64().ok_or_else(|| format!("{k} has no version"))?;
        out.push(format!("{ver}.{k}"));
    }
    Ok(out)
}

pub fn load_committed(tuf: &Dir) -> Result<Committed> {
    let mut c = Committed::default();
    for n in tuf.list().map_err(|e| damaged("tuf", format!("{e:#}")))? {
        if n == TIME_FILE {
            let b = tuf.read_opt(&n, META_LIMIT).map_err(|e| damaged(&n, format!("{e:#}")))?.ok_or_else(|| damaged(&n, "vanished"))?;
            serde_json::from_slice::<String>(&b).map_err(|e| damaged(&n, e))?;
            c.time = Some(b);
            continue;
        }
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
    // After a root rotated the timestamp or snapshot keys, the old files are not floors.
    if let Some(root) = c.files.get("root.json").cloned() {
        for (name, role) in [("timestamp.json", "timestamp"), ("snapshot.json", "snapshot")] {
            if c.files.get(name).is_some_and(|f| !signed_by_current_keys(&root, role, f)) {
                c.stale.insert(name.to_string());
            }
        }
    }
    // A missing file must not quietly remove the floor it carried: what was saved together has to
    // still be there together.
    let live = |n: &str| c.files.contains_key(n) && !c.stale.contains(n);
    if c.files.len() > 1 && !c.files.contains_key("timestamp.json") {
        return Err(damaged("timestamp.json", "it is missing although other metadata is saved"));
    }
    if live("timestamp.json") && !c.files.contains_key("snapshot.json") {
        return Err(damaged("snapshot.json", "it is missing although timestamp.json is saved"));
    }
    if live("snapshot.json") {
        if !c.files.contains_key("targets.json") {
            return Err(damaged("targets.json", "it is missing although snapshot.json is saved"));
        }
        for f in listed_role_files(&c.files["snapshot.json"]).map_err(|e| damaged("snapshot.json", e))? {
            if !c.files.contains_key(&f) {
                return Err(damaged(&f, "it is missing although the saved snapshot lists it"));
            }
        }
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

/// Put what was saved into a scratch datastore for `tough` to read, minus the timestamp and snapshot
/// files that a rotated root has retired, and with a first-run time floor if nothing was saved.
pub fn seed(ds: &Dir, committed: &Committed, root: &[u8], built_at: Option<&str>) -> Result<()> {
    ds.write_atomic("root.json", root)?;
    for (n, b) in &committed.files {
        if n == "root.json" || committed.stale.contains(n) || is_role_file(n) {
            continue;
        }
        ds.write_atomic(n, b)?;
    }
    match (&committed.time, built_at) {
        (Some(t), _) => ds.write_atomic(TIME_FILE, t)?,
        (None, Some(b)) => ds.write_atomic(TIME_FILE, &serde_json::to_vec(b).expect("serializes"))?,
        (None, None) => {}
    }
    Ok(())
}

/// What a successful run will write and remove. Computed whole, and checked, before anything changes.
#[derive(Debug, Default)]
pub struct Plan {
    pub writes: Vec<(String, Vec<u8>)>,
    pub deletes: Vec<String>,
}

pub fn plan(scratch: &Dir, committed: &Committed) -> Result<Plan> {
    let mut names: Vec<String> = scratch.list()?.into_iter().filter(|n| is_meta_name(n)).collect();
    let rank = |n: &str| match n {
        "root.json" => 0,
        "timestamp.json" => 3,
        "snapshot.json" => 2,
        _ => 1,
    };
    names.sort_by_key(|n| (rank(n), n.clone()));
    let mut p = Plan::default();
    let mut keep: BTreeSet<String> = BTreeSet::new();
    // A root that rotated the timestamp or snapshot keys retires the old files of those roles as
    // floors, whether or not an earlier run had already noticed.
    let new_root = scratch.read_opt("root.json", META_LIMIT)?;
    let retired = |n: &str, old: &[u8]| {
        let role = if n == "timestamp.json" { "timestamp" } else if n == "snapshot.json" { "snapshot" } else { return false };
        committed.stale.contains(n) || new_root.as_ref().is_some_and(|r| !signed_by_current_keys(r, role, old))
    };
    for n in names {
        let Some(bytes) = scratch.read_opt(&n, META_LIMIT)? else { continue };
        let new = version_of(&bytes).map_err(|e| UpdateError::new(Kind::Other, format!("{n} from the feed: {e}")))?;
        keep.insert(n.clone());
        if let Some(old) = committed.files.get(&n) {
            if !retired(&n, old) {
                let old_v = version_of(old).map_err(|e| damaged(&n, e))?;
                if new < old_v {
                    return Err(UpdateError::new(Kind::Behind, format!("{n} would go back from version {old_v} to {new}; not saved")));
                }
            }
            if *old == bytes {
                continue;
            }
        }
        p.writes.push((n, bytes));
    }
    if let Some(t) = scratch.read_opt(TIME_FILE, META_LIMIT)? {
        if committed.time.as_ref() != Some(&t) {
            p.writes.push((TIME_FILE.to_string(), t));
        }
    }
    // Old consistent-snapshot role files the new snapshot no longer lists, and floors a rotation retired.
    let listed: Option<BTreeSet<String>> = match scratch.read_opt("snapshot.json", META_LIMIT)? {
        Some(s) => Some(listed_role_files(&s).map_err(|e| UpdateError::new(Kind::Other, format!("snapshot.json from the feed: {e}")))?.into_iter().collect()),
        None => None,
    };
    for n in committed.files.keys() {
        if is_role_file(n) && listed.as_ref().is_some_and(|l| !l.contains(n)) {
            p.deletes.push(n.clone());
        }
        if (n == "timestamp.json" || n == "snapshot.json") && !keep.contains(n) {
            p.deletes.push(n.clone());
        }
    }
    Ok(p)
}

/// Apply a plan: new files first (root, roles, snapshot, then timestamp), removals last.
pub fn apply_plan(tuf: &Dir, plan: &Plan) -> Result<()> {
    for (n, b) in &plan.writes {
        tuf.write_atomic(n, b)?;
    }
    for n in &plan.deletes {
        tuf.remove_file(n);
    }
    Ok(())
}

/// After a failed run: keep the newest root that `tough` verified step by step from the trusted
/// one, so a long chain of roots is walked once and not again at every start. Roots are only ever
/// accepted by `tough` when signed by the previous root's keys, so this is safe whatever failed
/// later.
pub fn keep_verified_root(tuf: &Dir, scratch: &Dir, committed: &Committed, baked: &[u8]) {
    let Ok(Some(new)) = scratch.read_opt("root.json", META_LIMIT) else { return };
    let Ok(nv) = version_of(&new) else { return };
    let have = committed.root().and_then(|r| version_of(r).ok()).max(version_of(baked).ok()).unwrap_or(0);
    if nv > have && serde_json::from_slice::<tough::schema::Signed<tough::schema::Root>>(&new).is_ok() {
        let _ = tuf.write_atomic("root.json", &new);
    }
}

fn parse_time(v: &Value) -> Option<jiff::Timestamp> {
    v.as_str()?.parse().ok()
}

/// How the saved metadata sees a package that was staged earlier.
#[derive(Debug, PartialEq, Eq)]
pub enum Listing {
    /// Still listed, same hash and length and version, and nothing has expired beyond the grace.
    Listed,
    /// The saved metadata no longer lists exactly this package.
    Withdrawn(String),
    /// Listed, but the saved metadata is older than the offline grace allows.
    TooOld(String),
}

pub fn staged_listing(tuf: &Dir, channel: &str, pack_id: &str, s: &Staged, grace: Duration) -> Result<Listing> {
    let read = |n: &str| -> Result<Value> {
        let b = tuf.read_opt(n, META_LIMIT).map_err(|e| damaged(n, format!("{e:#}")))?.ok_or_else(|| damaged(n, "it is not saved, so the staged package cannot be checked"))?;
        serde_json::from_slice(&b).map_err(|e| damaged(n, e))
    };
    let ts = read("timestamp.json")?;
    let snap = read("snapshot.json")?;
    let targets = read("targets.json")?;
    let role_name = format!("{channel}.json");
    let role_ver = snap["signed"]["meta"][&role_name]["version"].as_u64().ok_or_else(|| damaged("snapshot.json", format!("it does not list {role_name}")))?;
    let role = read(&format!("{role_ver}.{role_name}"))?;
    let root = read("root.json")?;
    let now = jiff::Timestamp::now();
    let limit = jiff::SignedDuration::try_from(grace).unwrap_or(jiff::SignedDuration::MAX);
    for (what, v) in [("root", &root), ("timestamp", &ts), ("snapshot", &snap), ("targets", &targets), (role_name.as_str(), &role)] {
        let exp = parse_time(&v["signed"]["expires"]).ok_or_else(|| damaged(what, "no expiry"))?;
        if now > exp.checked_add(limit).unwrap_or(exp) {
            return Ok(Listing::TooOld(format!("the saved {what} metadata expired on {exp}")));
        }
    }
    let name = format!("{channel}@{}", s.file);
    let Some(e) = role["signed"]["targets"].get(&name) else {
        return Ok(Listing::Withdrawn(format!("the feed no longer lists {}", s.file)));
    };
    let custom = |k: &str| e["custom"][k].as_str();
    if e["length"].as_u64() != Some(s.length) || e["hashes"]["sha256"].as_str() != Some(s.sha256.as_str()) {
        return Ok(Listing::Withdrawn(format!("the feed now lists a different {}", s.file)));
    }
    if custom("version") != Some(s.version.as_str()) || custom("pack_id") != Some(pack_id) || custom("channel") != Some(channel) {
        return Ok(Listing::Withdrawn(format!("the feed now describes {} differently", s.file)));
    }
    Ok(Listing::Listed)
}

/// Packages that failed to install often enough that the check must not stage them again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Failed {
    pub version: String,
    pub sha256: String,
}

pub fn read_failed(install: &Install) -> Option<Failed> {
    // A damaged record only means a package may be tried again.
    install.state.read_opt("failed.json", 4096).ok().flatten().and_then(|b| serde_json::from_slice(&b).ok())
}

pub fn write_failed(install: &Install, f: &Failed) {
    let _ = install.state.write_atomic("failed.json", &serde_json::to_vec(f).expect("serializes"));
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
    /// The version inside the package (its manifest), which the signed entry also names.
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub length: u64,
    pub channel: String,
    pub pack_id: String,
    /// How many times applying it has been started.
    #[serde(default)]
    pub attempts: u32,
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

/// The staged package's record. A record that cannot be read is not worth keeping: the package is
/// discarded (it can be fetched again) and starting goes on.
pub fn read_staged(stage: &Dir) -> Option<Staged> {
    match read_json::<Staged>(stage, "staged.json") {
        Ok(s) => s,
        Err(e) => {
            eprintln!("prim: discarding a staged update whose record is damaged ({e})");
            clear_stage(stage);
            None
        }
    }
}

pub fn clear_stage(stage: &Dir) {
    for n in stage.list().unwrap_or_default() {
        stage.remove_file(&n);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> (tempfile::TempDir, Dir) {
        let t = tempfile::tempdir().expect("tempdir");
        let d = Dir::open_private(&t.path().join("d")).expect("private dir");
        (t, d)
    }

    /// Not a real signature; only the shape the commit rules read.
    fn meta(version: u64, key: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"signed": {"version": version}, "signatures": [{"keyid": key, "sig": "00"}]})).expect("json")
    }

    fn root(ts_key: &str, snap_key: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "signed": {"version": 1, "roles": {"timestamp": {"keyids": [ts_key]}, "snapshot": {"keyids": [snap_key]}}},
            "signatures": []
        }))
        .expect("json")
    }

    fn committed(files: &[(&str, Vec<u8>)]) -> Committed {
        Committed { files: files.iter().map(|(n, b)| (n.to_string(), b.clone())).collect(), ..Committed::default() }
    }

    #[test]
    fn a_plan_never_lowers_a_floor_signed_by_the_same_keys() {
        let (_t, scratch) = dir();
        scratch.write_atomic("root.json", &root("k1", "k1")).unwrap();
        scratch.write_atomic("timestamp.json", &meta(2, "k1")).unwrap();
        let old = committed(&[("root.json", root("k1", "k1")), ("timestamp.json", meta(5, "k1"))]);
        let e = plan(&scratch, &old).expect_err("a lower timestamp must be refused");
        assert_eq!(e.kind, Kind::Behind, "{e}");
    }

    #[test]
    fn a_plan_accepts_lower_versions_from_keys_a_root_rotated_in() {
        let (_t, scratch) = dir();
        scratch.write_atomic("root.json", &root("k2", "k2")).unwrap();
        scratch.write_atomic("timestamp.json", &meta(2, "k2")).unwrap();
        let old = committed(&[("root.json", root("k1", "k1")), ("timestamp.json", meta(5, "k1"))]);
        let p = plan(&scratch, &old).expect("the old floor belongs to retired keys");
        assert!(p.writes.iter().any(|(n, _)| n == "timestamp.json"));
    }

    #[test]
    fn a_damaged_staged_record_is_removed_with_what_it_described() {
        let (_t, stage) = dir();
        stage.write_atomic("staged.json", b"{not json").unwrap();
        stage.write_atomic("Pkg-1.0.0-full.nupkg", b"x").unwrap();
        assert!(read_staged(&stage).is_none());
        assert!(stage.list().unwrap().is_empty(), "the stage was left behind: {:?}", stage.list().unwrap());
    }
}
