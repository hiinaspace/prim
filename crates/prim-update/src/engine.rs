//! The one update procedure, and where it hands a package to Velopack's helper.
//!
//! ```text
//! lock (non-blocking) -> copy of the saved datastore -> tough loads the feed from the baked root
//!   -> save the result (whole generation, one pointer switch) -> choose -> download or reuse the
//!   cached bytes (sha256 and length equal the freshly selected target) -> check the package says
//!   what was signed -> [handoff: read the destination image, count the attempt, helper]
//! ```
//!
//! # Who hands over, and why there
//!
//! Only the process that did all of the above, in the same run, hands a package to the helper. The
//! saved datastore and the downloaded bytes are caches: nothing read back from disk authorizes an
//! install, so there is no apply-at-start and no staged state to trust. The handoff happens in the
//! background of a running app because the helper replaces the AppImage by rename (or unlink and
//! copy) and never restarts anything: the running mount keeps the old file, so the app is
//! unaffected, and its next start runs the new version. After the replacement the destination image
//! says the new version, so a still-running old process refuses to hand off again (see `identity`).

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures::StreamExt;
use ring::digest;
use semver::Version;

use crate::config::{prec, Config};
use crate::error::{classify, Kind, Result, UpdateError};
use crate::feed::{self, hex, Candidate, Loaded};
use crate::fsx::{Dir, Lock};
use crate::identity::{self, Install};
use crate::package;
use crate::store;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing newer than what runs here.
    UpToDate,
    /// Newer, found with `--check`; nothing downloaded.
    Available(Version),
    /// The package was verified and the helper replaced the AppImage; the next start runs it.
    Installed(Version),
    /// This package has been handed over too many times already.
    GaveUp(Version),
    /// Another updater of this install is working.
    Busy,
}

/// What the network phase leaves for the handoff.
struct Ready {
    version: Version,
    sha256: String,
    file: String,
    expires: jiff::Timestamp,
}

enum Phase {
    Done(Outcome),
    Ready(Ready),
}

fn targets_keys(root: &[u8]) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_slice(root).ok()?;
    let mut k: Vec<String> = v["signed"]["roles"]["targets"]["keyids"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
    k.sort();
    Some(k)
}

/// Load the feed against the datastore. `tough` keeps the floors of the roles it saw; when a root
/// rotation changed the targets keys it clears the floors of the other roles but keeps the
/// targets one, which belongs to the old keys. If that is what made the load look "behind", forget
/// those saved floors (using only the signed root `tough` just verified) and load once more.
async fn load(cfg: &Config, ds: &Dir) -> Result<Loaded> {
    match feed::load(cfg, &ds.here()).await {
        Err(e) if e.kind == Kind::Behind => {
            let now = ds.read_opt("root.json", 1 << 20).ok().flatten().and_then(|b| targets_keys(&b));
            if now.is_some() && now != targets_keys(&cfg.root_json) {
                store::forget_floors(ds);
                return feed::load(cfg, &ds.here()).await;
            }
            Err(e)
        }
        r => r,
    }
}

async fn network_phase(cfg: &Config, install: &Install, check_only: bool) -> Result<Phase> {
    let state = &install.state;
    let current = store::current(state)?;
    let scratch = state.scratch()?;
    let ds = scratch.dir.private_sub("ds")?;
    store::populate(state, current.as_deref(), &ds, cfg.built_at.as_deref())?;
    let loaded = load(cfg, &ds).await?;
    let expires = feed::earliest_expiry(cfg, &loaded.repo);
    // The check succeeded: keep what it verified, whatever happens to the download.
    store::commit(state, &scratch.dir, "ds")?;
    let Some(c) = loaded.candidate.clone() else { return Ok(Phase::Done(Outcome::UpToDate)) };
    if prec(&c.version) <= prec(&cfg.current) {
        return Ok(Phase::Done(Outcome::UpToDate));
    }
    if check_only {
        return Ok(Phase::Done(Outcome::Available(c.version)));
    }
    let cache = state.private_sub("cache")?;
    let name = fetch(&loaded, &c, &cache).await?;
    let m = package::read_nupkg(&cache.path(&name));
    let m = m.and_then(|m| package::check(&m, &cfg.pack_id, &cfg.channel, &c.version).map(|()| m));
    if let Err(e) = m {
        cache.remove_file(&name);
        return Err(e);
    }
    store::prune_cache(&cache, &c.sha256);
    Ok(Phase::Ready(Ready { version: c.version, sha256: c.sha256, file: name, expires }))
}

/// The package bytes for `c`: the cached copy when its hash and length are the freshly selected
/// target's, otherwise a download that `tough` and we both check.
async fn fetch(loaded: &Loaded, c: &Candidate, cache: &Dir) -> Result<String> {
    let name = store::cache_name(&c.sha256);
    match store::hash_file(&cache.path(&name)) {
        Ok(Some((h, n))) if h == c.sha256 && n == c.length => return Ok(name),
        _ => cache.remove_file(&name),
    }
    let stream = loaded.repo.read_target(&c.name).await.map_err(|e| classify(&e))?.ok_or_else(|| UpdateError::new(Kind::Malformed, "the feed lists a package it cannot supply"))?;
    let mut stream = Box::pin(stream);
    let (mut f, part) = store::part_file(cache)?;
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut n = 0u64;
    let r: Result<()> = async {
        use std::io::Write;
        while let Some(chunk) = stream.next().await {
            let b = chunk.map_err(|e| classify(&e))?;
            n += b.len() as u64;
            if n > c.length {
                return Err(UpdateError::new(Kind::Package, "the package is larger than the feed says; discarded"));
            }
            ctx.update(&b);
            f.write_all(&b).map_err(|e| UpdateError::new(Kind::Other, format!("cannot save the package: {e}")))?;
        }
        if n != c.length || hex(ctx.finish().as_ref()) != c.sha256 {
            return Err(UpdateError::new(Kind::Package, "the package does not match the feed's signed hash and length; discarded"));
        }
        Ok(())
    }
    .await;
    if let Err(e) = r {
        cache.remove_file(&part);
        return Err(e);
    }
    store::finish_part(cache, f, &part, &c.sha256)?;
    Ok(name)
}

fn kill_group(pgid: i32) {
    // SAFETY: signalling a process group we created; a stale group id is harmless (ESRCH).
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
}

/// The only place a package leaves our hands. The lock is held by the caller.
fn handoff(cfg: &Config, install: &Install, r: Ready) -> Result<Outcome> {
    // 1. The destination really is this build's own install, by its contents.
    let dest = identity::read_destination(&install.image)?;
    identity::require_same(cfg, &dest)?;
    // 2. What this run verified must still be good now.
    if jiff::Timestamp::now() >= r.expires {
        return Err(UpdateError::new(Kind::Expired, "the update feed's metadata expired while the package was being fetched; not installing (it will be tried again)"));
    }
    if !install.updater.is_file() {
        return Err(UpdateError::new(Kind::Apply, "no UpdateNix next to prim"));
    }
    // 3. The attempt is recorded durably before it is made; if that cannot be done, nothing is.
    let key = format!("{}-{}", r.version, r.sha256);
    if store::reserve_attempt(&install.state, &key)?.is_none() {
        return Ok(Outcome::GaveUp(r.version));
    }
    // 4. Still the file that was read.
    if !identity::unchanged(&install.image, &dest.stamp) {
        return Err(UpdateError::new(Kind::Identity, "the AppImage changed while the update was prepared; not replacing it"));
    }
    install.state.private_sub("velopack")?;
    let log = install.state_path.join("apply.log");
    let package: PathBuf = install.state_path.join("cache").join(&r.file);
    let mut cmd = Command::new(&install.updater);
    cmd.args(["apply", "--norestart", "--silent", "--package"])
        .arg(&package)
        .arg("--packageDir")
        .arg(install.state_path.join("velopack"))
        .arg("--log")
        .arg(&log)
        .env("APPIMAGE", &install.image)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin") // the helper runs mv and friends by name
        .stdin(Stdio::null())
        .process_group(0);
    // SAFETY: prctl only; the helper dies with us.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let limit = cfg.timeouts.apply;
    let mut child = cmd.spawn().map_err(|e| UpdateError::new(Kind::Apply, format!("could not run UpdateNix: {e}")))?;
    let pgid = child.id() as i32;
    let end = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(e) => {
                kill_group(pgid);
                let _ = child.wait();
                return Err(UpdateError::new(Kind::Apply, format!("UpdateNix: {e}")));
            }
        }
        if Instant::now() >= end {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    kill_group(pgid); // whatever the helper left running dies with it
    let Some(status) = status else {
        let _ = child.wait();
        return Err(UpdateError::new(Kind::Timeout, format!("UpdateNix did not finish within {} s and was stopped; still running the old version", limit.as_secs())));
    };
    if !status.success() {
        return Err(UpdateError::new(Kind::Apply, format!("UpdateNix apply failed ({status}); log in {}", log.display())));
    }
    match identity::read_destination(&install.image) {
        Ok(d) if prec(&d.manifest.version) == prec(&r.version) => {
            store::clear_attempts(&install.state);
            Ok(Outcome::Installed(r.version))
        }
        _ => Err(UpdateError::new(Kind::Apply, format!("UpdateNix finished but the AppImage does not say {}; log in {}", r.version, log.display()))),
    }
}

/// Check, and unless `check_only` download, verify and install. Never waits for another updater:
/// a second process finds the lock taken and returns `Busy`.
pub fn update_now(cfg: &Config, check_only: bool) -> Result<Outcome> {
    let install = Install::detect(cfg)?;
    let Some(_lock) = Lock::try_exclusive(&install.state, "lock")? else { return Ok(Outcome::Busy) };
    install.state.sweep_scratch();
    store::sweep(&install.state);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| UpdateError::new(Kind::Other, format!("no runtime: {e}")))?;
    let phase = rt.block_on(async { tokio::time::timeout(cfg.timeouts.overall, network_phase(cfg, &install, check_only)).await });
    rt.shutdown_timeout(Duration::from_secs(1));
    match phase.unwrap_or_else(|_| Err(UpdateError::new(Kind::Timeout, "the update check took too long and was stopped")))? {
        Phase::Done(o) => Ok(o),
        Phase::Ready(r) => handoff(cfg, &install, r),
    }
}

/// A running background update.
pub struct Background {
    handle: std::thread::JoinHandle<Result<Outcome>>,
}

impl Background {
    /// Wait up to `wait` for it to finish. `None`: still running.
    pub fn finish(self, wait: Duration) -> Option<Result<Outcome>> {
        let end = Instant::now() + wait;
        while !self.handle.is_finished() {
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Some(self.handle.join().unwrap_or_else(|_| Err(UpdateError::new(Kind::Other, "the update run crashed"))))
    }
}

/// Start an update run on its own thread and return at once. Nothing on the app's start path reads
/// update state or waits for the network.
pub fn spawn(cfg: Config) -> Option<Background> {
    let h = std::thread::Builder::new()
        .name("prim-update".into())
        .spawn(move || {
            let r = update_now(&cfg, false);
            match &r {
                Ok(Outcome::Installed(v)) => eprintln!("prim: updated to {v}; it runs the next time Prim starts"),
                Ok(_) => {}
                Err(e) if e.kind == Kind::NotInstalled => {}
                Err(e) => eprintln!("prim: no update this time ({e})"),
            }
            r
        })
        .ok()?;
    Some(Background { handle: h })
}
