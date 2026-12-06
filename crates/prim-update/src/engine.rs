//! The steps, and who may run them when.
//!
//! * check and download: a background thread with a hard overall deadline. Nothing waits for it.
//!   It holds the install's lock while it writes anything, and stages at most one verified package.
//! * apply: only from a package staged earlier, at the start of the next run, under the same lock,
//!   with a time limit on `UpdateNix` and its whole process group killed when it ends or is late.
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
use crate::fsx::{unique_suffix, Dir, Lock};
use crate::identity::Install;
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

fn sha256_hex(p: &std::path::Path) -> Result<(String, u64)> {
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
        n += k as u64;
        ctx.update(&buf[..k]);
    }
    Ok((hex(ctx.finish().as_ref()), n))
}

/// Remove what a run that died left behind. Only called while holding the lock.
fn clean_stale(install: &Install) {
    if let Ok(names) = install.state.list() {
        for n in names {
            if n.starts_with("work.") {
                install.state.remove_tree(&n);
            } else if n.starts_with(".tmp.") {
                let _ = fs::remove_file(install.state.path(&n));
            }
        }
    }
}

/// Look at the feed and, unless `check_only`, stage what it offers.
///
/// `lock_wait` is how long to wait for another updater of this install: zero for the background
/// check, which just skips its turn.
pub async fn check_and_stage(cfg: &Config, install: &Install, check_only: bool, lock_wait: Duration) -> Result<Outcome> {
    let Some(_lock) = Lock::wait_exclusive(&install.state, "lock", lock_wait)? else {
        return Ok(Outcome::Busy);
    };
    clean_stale(install);
    let tuf = install.state.private_sub("tuf")?;
    let committed = state::load_committed(&tuf)?;
    let root = state::trusted_root(&cfg.root_json, &committed)?;
    let floor = floor(cfg, install)?;
    let work_name = format!("work.{}", unique_suffix());
    let work = install.state.private_sub(&work_name)?;
    let r = run_locked(cfg, install, check_only, &tuf, &committed, &root, &floor, &work).await;
    install.state.remove_tree(&work_name);
    r
}

#[allow(clippy::too_many_arguments)]
async fn run_locked(cfg: &Config, install: &Install, check_only: bool, tuf: &Dir, committed: &state::Committed, root: &[u8], floor: &Version, work: &Dir) -> Result<Outcome> {
    // The feed is read against a scratch copy of what was saved; the saved copy changes only after
    // every check below has passed.
    let ds = work.private_sub("ds")?;
    for (n, b) in &committed.files {
        ds.write_atomic(n, b)?;
    }
    let loaded = feed::load(cfg, root, &ds.here()).await?;
    state::commit(tuf, &ds, committed)?;
    let Some(c) = loaded.candidate.clone() else { return Ok(Outcome::UpToDate) };
    if prec(&c.version) <= *floor {
        return Ok(Outcome::UpToDate);
    }
    if check_only {
        return Ok(Outcome::Available(c.version));
    }
    let stage = install.state.private_sub("stage")?;
    if let Some(s) = state::read_staged(&stage)? {
        if Version::parse(&s.version).is_ok_and(|v| prec(&v) >= prec(&c.version)) && s.channel == cfg.channel && s.pack_id == cfg.pack_id && stage.exists(&s.file) {
            return Ok(Outcome::AlreadyStaged(c.version));
        }
    }
    // Download into the scratch directory; the hash and length are checked by `tough` as the last
    // byte arrives and again here, before anything is moved to its final name.
    let stream = loaded.repo.read_target(&c.name).await.map_err(|e| classify(&e))?.ok_or_else(|| UpdateError::new(Kind::Malformed, "the feed lists a package it cannot supply"))?;
    let mut stream = Box::pin(stream);
    let part = work.path("pkg.part");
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
    if n != c.length || hex(ctx.finish().as_ref()) != c.sha256 {
        return Err(UpdateError::new(Kind::Package, "the package does not match the feed's signed hash and length; discarded"));
    }
    // Final names are written here, under the lock.
    for old in stage.list()? {
        let _ = fs::remove_file(stage.path(&old));
    }
    fs::rename(&part, stage.path(&c.file)).map_err(|e| UpdateError::new(Kind::Other, format!("cannot stage the package: {e}")))?;
    let s = Staged { version: c.version.to_string(), file: c.file.clone(), sha256: c.sha256.clone(), length: c.length, channel: cfg.channel.clone(), pack_id: cfg.pack_id.clone() };
    stage.write_atomic("staged.json", &serde_json::to_vec(&s).expect("serializes"))?;
    Ok(Outcome::Staged(c.version))
}

fn safe_file_name(n: &str) -> bool {
    !n.is_empty() && n.len() < 200 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

/// Replace the AppImage with the staged package, if there is one that is still newer than what is
/// installed. Returns the version now installed.
pub fn apply_staged(cfg: &Config, install: &Install, lock_wait: Duration) -> Result<Option<Version>> {
    let Some(_lock) = Lock::wait_exclusive(&install.state, "lock", lock_wait)? else {
        return Err(UpdateError::new(Kind::Other, "another update of this install is running and did not finish in time"));
    };
    clean_stale(install);
    let stage = install.state.private_sub("stage")?;
    let Some(s) = state::read_staged(&stage)? else { return Ok(None) };
    let clear = || {
        for n in stage.list().unwrap_or_default() {
            let _ = fs::remove_file(stage.path(&n));
        }
    };
    let version = Version::parse(&s.version).map_err(|e| UpdateError::new(Kind::State, format!("the staged update has no usable version ({e}); discarded")))?;
    if s.channel != cfg.channel || s.pack_id != cfg.pack_id || !safe_file_name(&s.file) {
        clear();
        return Err(UpdateError::new(Kind::State, format!("the staged update is for {}/{}, not {}/{}; discarded", s.pack_id, s.channel, cfg.pack_id, cfg.channel)));
    }
    // The version check that decides is made here, under the lock, against what is installed now.
    if prec(&version) <= floor(cfg, install)? {
        clear();
        return Ok(None);
    }
    if !install.image_unchanged() {
        return Err(UpdateError::new(Kind::Identity, "the AppImage changed since this program started; not replacing it"));
    }
    if !install.updater.is_file() {
        return Err(UpdateError::new(Kind::Apply, "no UpdateNix next to prim"));
    }
    // The exact file that is handed over, hashed right now.
    let (h, n) = sha256_hex(&stage.path(&s.file))?;
    if h != s.sha256 || n != s.length {
        clear();
        return Err(UpdateError::new(Kind::Package, "the staged package changed after it was verified; discarded"));
    }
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
    let mut child = cmd.spawn().map_err(|e| UpdateError::new(Kind::Apply, format!("could not run UpdateNix: {e}")))?;
    let pgid = child.id() as i32;
    let end = Instant::now() + cfg.timeouts.apply;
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
        return Err(UpdateError::new(Kind::Timeout, format!("UpdateNix did not finish within {} s and was stopped; still running the old version", cfg.timeouts.apply.as_secs())));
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
