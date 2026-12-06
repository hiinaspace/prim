//! The steps, and who may run them when.
//!
//! * check and download: a background thread with a hard overall deadline. Nothing waits for it.
//!   The install lock is held only for short local steps (read the saved state, save what was
//!   verified, move a finished package into the stage); the network phase holds only
//!   `download.lock`, which a second checker finds taken and skips. Stages at most one package.
//! * apply: only from a package staged earlier, at the start of the next run, under the install
//!   lock, re-checked against the saved metadata, with one deadline over the whole step, a time
//!   limit on `UpdateNix` and its whole process group killed when it ends or is late. Each attempt
//!   is counted before it is made; after three the package is given up on.
//! * the explicit `prim update` does both in the foreground, still with deadlines.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures::StreamExt;
use ring::digest;
use semver::Version;

use crate::config::{prec, Config};
use crate::error::{classify, Kind, Result, UpdateError};
use crate::feed::{self, hex};
use crate::fsx::Lock;
use crate::identity::Install;
use crate::package;
use crate::state::{self, Staged};

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing newer than what runs here (or than what was applied last).
    UpToDate,
    /// Newer, found with `--check`; nothing downloaded.
    Available(Version),
    /// A newer package is verified and waiting for the next start.
    Staged(Version),
    /// It was already waiting.
    AlreadyStaged(Version),
    /// Another updater of this install is working.
    Busy,
}

fn floor(cfg: &Config, install: &Install) -> Result<Version> {
    let mut f = prec(&cfg.current);
    if let Some(v) = state::installed_floor(install)? {
        if prec(&v) > f {
            f = prec(&v);
        }
    }
    Ok(f)
}

fn sha256_hex(p: &std::path::Path, end: Instant) -> Result<(String, u64)> {
    use std::io::Read;
    let mut f = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(p).map_err(|e| UpdateError::new(Kind::Package, format!("the staged package cannot be read: {e}")))?;
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut buf = vec![0u8; 1 << 16];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf).map_err(|e| UpdateError::new(Kind::Package, format!("the staged package cannot be read: {e}")))?;
        if k == 0 {
            break;
        }
        if Instant::now() >= end {
            return Err(UpdateError::new(Kind::Timeout, "checking the staged package took too long; starting without installing it"));
        }
        n += k as u64;
        ctx.update(&buf[..k]);
    }
    Ok((hex(ctx.finish().as_ref()), n))
}

/// Remove half-written files a run that died left behind. Only called while holding the lock.
fn clean_stale(install: &Install) {
    install.state.sweep_scratch();
    if let Ok(names) = install.state.list() {
        for n in names {
            if n.starts_with(".tmp.") {
                let _ = fs::remove_file(install.state.path(&n));
            }
        }
    }
}

fn same_committed(a: &state::Committed, b: &state::Committed) -> bool {
    a.files == b.files && a.time == b.time
}

fn lock_for(install: &Install, wait: Duration) -> Result<Option<Lock>> {
    Ok(Lock::wait_exclusive(&install.state, "lock", wait)?)
}

/// Look at the feed and, unless `check_only`, stage what it offers.
///
/// The install lock is held only for the short local steps: reading what was saved, writing what
/// was verified, and moving a finished package into place. The network phase and the download hold
/// no lock the app's start could wait on; a second checker finds `download.lock` taken and skips.
///
/// `lock_wait` is how long to wait for another updater's local step: zero for the background check.
pub async fn check_and_stage(cfg: &Config, install: &Install, check_only: bool, lock_wait: Duration) -> Result<Outcome> {
    // Only one check or download per install at a time. The background check (`lock_wait` zero) just
    // skips its turn; an explicit `prim update` waits for the other one for a while.
    let Some(_dl) = Lock::wait_exclusive(&install.state, "download.lock", lock_wait)? else { return Ok(Outcome::Busy) };
    let Some(l) = lock_for(install, lock_wait)? else { return Ok(Outcome::Busy) };
    install.state.sweep_scratch();
    let tuf = install.state.private_sub("tuf")?;
    let committed = state::load_committed(&tuf)?;
    let root = state::trusted_root(&cfg.root_json, &committed)?;
    let floor = floor(cfg, install)?;
    drop(l);

    let scratch = install.state.scratch()?;
    let ds = scratch.dir.private_sub("ds")?;
    state::seed(&ds, &committed, &root, cfg.built_at.as_deref())?;
    let loaded = match feed::load(cfg, &root, &ds.here()).await {
        Ok(l) => l,
        Err(e) => {
            // The roots `tough` verified along the way are worth keeping whatever failed after them.
            if let Some(_l) = lock_for(install, lock_wait)? {
                state::keep_verified_root(&tuf, &ds, &committed, &cfg.root_json);
            }
            return Err(e);
        }
    };

    // Save what was verified, whole and in order, unless something else changed the saved state
    // while we were reading the network.
    let Some(l) = lock_for(install, lock_wait)? else { return Ok(Outcome::Busy) };
    let now = state::load_committed(&tuf)?;
    if !same_committed(&committed, &now) {
        return Ok(Outcome::Busy);
    }
    let plan = state::plan(&ds, &committed)?;
    state::apply_plan(&tuf, &plan)?;
    let stage = install.state.private_sub("stage")?;
    let staged = state::read_staged(&stage);
    if let (Some(s), false) = (&staged, check_only) {
        // A feed that has now withdrawn the staged package clears it.
        if let Ok(state::Listing::Withdrawn(why)) = state::staged_listing(&tuf, &cfg.channel, &cfg.pack_id, s, cfg.timeouts.offline_grace) {
            eprintln!("prim: discarding the waiting update: {why}");
            state::clear_stage(&stage);
        }
    }
    let staged = if check_only { staged } else { state::read_staged(&stage) };
    drop(l);

    let Some(c) = loaded.candidate.clone() else { return Ok(Outcome::UpToDate) };
    if prec(&c.version) <= floor {
        return Ok(Outcome::UpToDate);
    }
    if check_only {
        return Ok(Outcome::Available(c.version));
    }
    if state::read_failed(install).is_some_and(|f| f.version == c.version.to_string() && f.sha256 == c.sha256) {
        return Ok(Outcome::UpToDate);
    }
    if let Some(s) = &staged {
        if Version::parse(&s.version).is_ok_and(|v| prec(&v) >= prec(&c.version)) && s.channel == cfg.channel && s.pack_id == cfg.pack_id && stage.exists(&s.file) {
            return Ok(Outcome::AlreadyStaged(c.version));
        }
    }
    // Download into the scratch directory; the hash and length are checked by `tough` as the last
    // byte arrives and again here, before anything is moved to its final name.
    let stream = loaded.repo.read_target(&c.name).await.map_err(|e| classify(&e))?.ok_or_else(|| UpdateError::new(Kind::Malformed, "the feed lists a package it cannot supply"))?;
    let mut stream = Box::pin(stream);
    let part = scratch.dir.path("pkg.part");
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&part).map_err(|e| UpdateError::new(Kind::Other, format!("cannot stage the package: {e}")))?;
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut n = 0u64;
    while let Some(chunk) = stream.next().await {
        let b = chunk.map_err(|e| classify(&e))?;
        n += b.len() as u64;
        if n > c.length {
            return Err(UpdateError::new(Kind::Package, "the package is larger than the feed says; discarded"));
        }
        ctx.update(&b);
        f.write_all(&b).map_err(|e| UpdateError::new(Kind::Other, format!("cannot stage the package: {e}")))?;
    }
    f.sync_all().map_err(|e| UpdateError::new(Kind::Other, format!("cannot stage the package: {e}")))?;
    drop(f);
    if n != c.length || hex(ctx.finish().as_ref()) != c.sha256 {
        return Err(UpdateError::new(Kind::Package, "the package does not match the feed's signed hash and length; discarded"));
    }
    // What the package says it is must be what was signed for this install; the version recorded is
    // the one inside it.
    let emb = package::read_embedded(&part)?;
    package::check(&emb, &cfg.pack_id, &cfg.channel, &c.version)?;
    // Final names are written here, under the lock.
    let Some(_l) = lock_for(install, lock_wait)? else { return Ok(Outcome::Busy) };
    state::clear_stage(&stage);
    fs::rename(&part, stage.path(&c.file)).map_err(|e| UpdateError::new(Kind::Other, format!("cannot stage the package: {e}")))?;
    let s = Staged { version: emb.version.clone(), file: c.file.clone(), sha256: c.sha256.clone(), length: c.length, channel: cfg.channel.clone(), pack_id: cfg.pack_id.clone(), attempts: 0 };
    stage.write_atomic("staged.json", &serde_json::to_vec(&s).expect("serializes"))?;
    Ok(Outcome::Staged(c.version))
}

fn safe_file_name(n: &str) -> bool {
    !n.is_empty() && n.len() < 200 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

/// How many times applying a package may be started before it is given up on.
const MAX_ATTEMPTS: u32 = 3;

/// Replace the AppImage with the staged package, if there is one that is still newer than what is
/// installed. Returns the version now installed. Everything here, from waiting for the lock to the
/// helper's exit, ends within `start_apply`.
pub fn apply_staged(cfg: &Config, install: &Install, lock_wait: Duration) -> Result<Option<Version>> {
    let end = Instant::now() + cfg.timeouts.start_apply;
    let Some(_lock) = Lock::wait_exclusive(&install.state, "lock", lock_wait.min(cfg.timeouts.start_apply))? else {
        return Err(UpdateError::new(Kind::Other, "another update of this install is running and did not finish in time"));
    };
    clean_stale(install);
    let stage = install.state.private_sub("stage")?;
    let Some(mut s) = state::read_staged(&stage) else {
        // A package with no usable record cannot be trusted to be anything.
        if !stage.list().unwrap_or_default().is_empty() {
            state::clear_stage(&stage);
        }
        return Ok(None);
    };
    let clear = || state::clear_stage(&stage);
    let version = match Version::parse(&s.version) {
        Ok(v) => v,
        Err(e) => {
            clear();
            return Err(UpdateError::new(Kind::State, format!("the staged update has no usable version ({e}); discarded")));
        }
    };
    if s.channel != cfg.channel || s.pack_id != cfg.pack_id || !safe_file_name(&s.file) {
        clear();
        return Err(UpdateError::new(Kind::State, format!("the staged update is for {}/{}, not {}/{}; discarded", s.pack_id, s.channel, cfg.pack_id, cfg.channel)));
    }
    // The version check that decides is made here, under the lock, against what is installed now.
    if prec(&version) <= floor(cfg, install)? {
        clear();
        return Ok(None);
    }
    // Still on offer, by what this install has already verified? A feed that has since withdrawn it
    // wins; one that has gone quiet for longer than the offline grace is not trusted to install it.
    let tuf = install.state.private_sub("tuf")?;
    match state::staged_listing(&tuf, &cfg.channel, &cfg.pack_id, &s, cfg.timeouts.offline_grace) {
        Ok(state::Listing::Listed) => {}
        Ok(state::Listing::Withdrawn(why)) => {
            clear();
            return Err(UpdateError::new(Kind::State, format!("the waiting update is no longer offered ({why}); discarded")));
        }
        Ok(state::Listing::TooOld(why)) => {
            return Err(UpdateError::new(Kind::Expired, format!("not installing the waiting update until the feed has been checked again ({why}, more than {} days ago)", cfg.timeouts.offline_grace.as_secs() / 86400)));
        }
        Err(e) => return Err(e),
    }
    if s.attempts >= MAX_ATTEMPTS {
        state::write_failed(install, &state::Failed { version: s.version.clone(), sha256: s.sha256.clone() });
        clear();
        return Err(UpdateError::new(Kind::Apply, format!("installing version {} failed {MAX_ATTEMPTS} times; giving up on it (a newer release will be tried)", s.version)));
    }
    if !install.image_unchanged() {
        return Err(UpdateError::new(Kind::Identity, "the AppImage changed since this program started; not replacing it"));
    }
    if !install.updater.is_file() {
        return Err(UpdateError::new(Kind::Apply, "no UpdateNix next to prim"));
    }
    // The exact file that is handed over, hashed right now.
    let (h, n) = sha256_hex(&stage.path(&s.file), end)?;
    if h != s.sha256 || n != s.length {
        clear();
        return Err(UpdateError::new(Kind::Package, "the staged package changed after it was verified; discarded"));
    }
    // Count the attempt before making it, so a helper that hangs or kills us still counts.
    s.attempts += 1;
    stage.write_atomic("staged.json", &serde_json::to_vec(&s).expect("serializes"))?;
    install.state.private_sub("velopack")?;
    let log = install.state_path.join("apply.log");
    let mut cmd = Command::new(&install.updater);
    cmd.args(["apply", "--norestart", "--silent", "--package"])
        .arg(install.state_path.join("stage").join(&s.file))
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
    let limit = cfg.timeouts.apply.min(end.saturating_duration_since(Instant::now()));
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
    state::write_installed(install, &version)?;
    clear();
    Ok(Some(version))
}

fn kill_group(pgid: i32) {
    // SAFETY: signalling a process group we created; a stale group id is harmless (ESRCH).
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
}

/// A running background check.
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
        Some(self.handle.join().unwrap_or_else(|_| Err(UpdateError::new(Kind::Other, "the update check crashed"))))
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| UpdateError::new(Kind::Other, format!("no runtime: {e}")))
}

/// Run `check_and_stage` to completion on this thread, but never longer than the overall deadline.
pub fn check_blocking(cfg: &Config, install: &Install, check_only: bool, lock_wait: Duration) -> Result<Outcome> {
    let rt = runtime()?;
    let r = rt.block_on(async { tokio::time::timeout(cfg.timeouts.overall, check_and_stage(cfg, install, check_only, lock_wait)).await });
    rt.shutdown_timeout(Duration::from_secs(1));
    r.unwrap_or_else(|_| Err(UpdateError::new(Kind::Timeout, "the update check took too long and was stopped")))
}

/// What `on_start` found.
pub struct Start {
    /// An update was applied: start this file (the AppImage) instead of continuing.
    pub applied: Option<(Version, PathBuf)>,
    pub background: Option<Background>,
}

/// Called before the app starts anything. Applies a package staged earlier (local files only), then
/// starts the background check and returns at once. Never waits for the network.
pub fn on_start(cfg: Config) -> Start {
    let none = Start { applied: None, background: None };
    let install = match Install::detect(&cfg) {
        Ok(i) => i,
        Err(e) if e.kind == Kind::NotInstalled => return none,
        Err(e) => {
            eprintln!("prim: not checking for updates: {e}");
            return none;
        }
    };
    match apply_staged(&cfg, &install, Duration::from_secs(2)) {
        Ok(Some(v)) => {
            eprintln!("prim: updated to {v}");
            return Start { applied: Some((v, install.image.clone())), background: None };
        }
        Ok(None) => {}
        Err(e) => eprintln!("prim: could not install the waiting update ({e}); starting {}", cfg.current),
    }
    let spawned = std::thread::Builder::new().name("prim-update".into()).spawn(move || {
        let r = check_blocking(&cfg, &install, false, Duration::ZERO);
        match &r {
            Ok(Outcome::Staged(v)) | Ok(Outcome::AlreadyStaged(v)) => eprintln!("prim: update {v} is ready and installs the next time Prim starts"),
            Ok(_) => {}
            Err(e) => eprintln!("prim: no update this time ({e})"),
        }
        r
    });
    Start { applied: None, background: spawned.ok().map(|handle| Background { handle }) }
}

/// `prim update [--check]`: in the foreground, with the same deadlines.
pub fn update_now(cfg: &Config, check_only: bool) -> Result<UpdateReport> {
    let install = Install::detect(cfg)?;
    match check_blocking(cfg, &install, check_only, cfg.timeouts.lock_wait)? {
        Outcome::UpToDate => Ok(UpdateReport::UpToDate),
        Outcome::Available(v) => Ok(UpdateReport::Available(v)),
        Outcome::Busy => Err(UpdateError::new(Kind::Other, "another update of this install is running; try again in a moment")),
        Outcome::Staged(_) | Outcome::AlreadyStaged(_) => match apply_staged(cfg, &install, cfg.timeouts.lock_wait)? {
            Some(v) => Ok(UpdateReport::Updated(v)),
            None => Ok(UpdateReport::UpToDate),
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateReport {
    UpToDate,
    Available(Version),
    Updated(Version),
}
