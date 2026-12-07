//! The one update procedure, and where it hands a package to Velopack's helper.
//!
//! ```text
//! lock (non-blocking) -> fetch the feed and its signature -> verify the signature over the exact
//!   bytes -> choose the newest full package newer than the running version -> download (or reuse
//!   cached bytes whose sha256 and length equal the feed's) -> check size and hash, and that the
//!   package's own manifest says the id, version and channel the feed said
//!   -> [handoff: read the destination image, count the attempt, helper]
//! ```
//!
//! # Who hands over, and why there
//!
//! Only the process that did all of the above, in the same run, hands a package to the helper.
//! There is no trust state on disk: the cache and the attempt record authorize nothing. The handoff
//! happens in the background of a running app because the helper replaces the AppImage by rename (or
//! unlink and copy) and never restarts anything: the running mount keeps the old file, so the app is
//! unaffected, and its next start runs the new version. After the replacement the destination image
//! says the new version, so a still-running old process refuses to hand off again (see `identity`).

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures::StreamExt;
use ring::digest;
use semver::Version;

use crate::config::Config;
use crate::error::{Kind, Result, UpdateError};
use crate::feed::{self, hex, Candidate};
use crate::fsx::{Dir, Lock};
use crate::identity::{self, Install};
use crate::package;
use crate::sig;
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
}

enum Phase {
    Done(Outcome),
    Ready(Ready),
}

async fn network_phase(cfg: &Config, keys: &[ssh_key::PublicKey], install: &Install, check_only: bool) -> Result<Phase> {
    let t = &cfg.timeouts;
    // Partial files of a killed run go first, whatever this run's feed turns out to be.
    if install.state.exists("cache") {
        if let Ok(cache) = install.state.private_sub("cache") {
            store::remove_partials(&cache);
        }
    }
    let small = feed::client(t.metadata_request)?;
    let bytes = feed::get(&small, cfg.feed_url(), feed::MAX_FEED, "the update feed").await?;
    let sigtext = feed::get(&small, cfg.signature_url(), sig::MAX_SIGNATURE, "the update feed signature").await?;
    sig::verify(keys, &sig::namespace(&cfg.pack_id, &cfg.channel), &bytes, &sigtext)?;
    let Some(c) = feed::choose(cfg, &bytes)? else { return Ok(Phase::Done(Outcome::UpToDate)) };
    if check_only {
        return Ok(Phase::Done(Outcome::Available(c.version)));
    }
    let cache = install.state.private_sub("cache")?;
    let name = fetch(cfg, &c, &cache).await?;
    let m = package::read_nupkg(&cache.path(&name));
    let m = m.and_then(|m| package::check(&m, &cfg.pack_id, &cfg.channel, &c.version));
    if let Err(e) = m {
        cache.remove_file(&name);
        return Err(e);
    }
    store::prune_cache(&cache, &c.sha256);
    Ok(Phase::Ready(Ready { version: c.version, sha256: c.sha256, file: name }))
}

/// The package bytes for `c`: the cached copy when its hash and length are the feed's, otherwise a
/// download that must match the feed's size and SHA-256. A download that is cut off, times out or is
/// cancelled leaves nothing behind (`store::Part`).
async fn fetch(cfg: &Config, c: &Candidate, cache: &Dir) -> Result<String> {
    let name = store::cache_name(&c.sha256);
    match store::hash_file(&cache.path(&name)) {
        Ok(Some((h, n))) if h == c.sha256 && n == c.length => return Ok(name),
        _ => cache.remove_file(&name),
    }
    let client = feed::client(cfg.timeouts.package_request)?;
    let url = cfg.package_url(&c.file);
    let r = client.get(url).send().await.map_err(|e| UpdateError::new(Kind::Unreachable, format!("the package could not be fetched ({e}); will retry next start")))?;
    if !r.status().is_success() {
        return Err(UpdateError::new(Kind::Unreachable, format!("the package is not available (HTTP {}); will retry next start", r.status())));
    }
    if r.content_length().is_some_and(|n| n != c.length) {
        return Err(UpdateError::new(Kind::Package, "the package is not the size the signed feed says; discarded"));
    }
    let mut part = store::Part::create(cache)?;
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut n = 0u64;
    let mut stream = r.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let b = chunk.map_err(|e| UpdateError::new(Kind::Unreachable, format!("the package download was cut off ({e}); will retry next start")))?;
        n += b.len() as u64;
        if n > c.length {
            return Err(UpdateError::new(Kind::Package, "the package is larger than the signed feed says; discarded"));
        }
        ctx.update(&b);
        part.write(&b)?;
    }
    if n != c.length || hex(ctx.finish().as_ref()) != c.sha256 {
        return Err(UpdateError::new(Kind::Package, "the package does not match the signed feed's hash and size; discarded"));
    }
    part.finish(cache, &c.sha256)?;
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
    if !install.updater.is_file() {
        return Err(UpdateError::new(Kind::Apply, "no UpdateNix next to prim"));
    }
    // 2. The attempt is recorded durably before it is made; if that cannot be done, nothing is.
    let key = format!("{}-{}", r.version, r.sha256);
    if store::reserve_attempt(&install.state, &key)?.is_none() {
        return Ok(Outcome::GaveUp(r.version));
    }
    // 3. Still the file that was read.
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
        Ok(d) if d.manifest.version == r.version => {
            store::clear_attempts(&install.state);
            Ok(Outcome::Installed(r.version))
        }
        _ => Err(UpdateError::new(Kind::Apply, format!("UpdateNix finished but the AppImage does not say {}; log in {}", r.version, log.display()))),
    }
}

/// Check, and unless `check_only` download, verify and install. Never waits for another updater:
/// a second process finds the lock taken and returns `Busy`.
pub fn update_now(cfg: &Config, check_only: bool) -> Result<Outcome> {
    let keys = sig::parse_keys(&cfg.keys)?;
    let install = Install::detect(cfg)?;
    let Some(_lock) = Lock::try_exclusive(&install.state, "lock")? else { return Ok(Outcome::Busy) };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| UpdateError::new(Kind::Other, format!("no runtime: {e}")))?;
    let phase = rt.block_on(async { tokio::time::timeout(cfg.timeouts.overall, network_phase(cfg, &keys, &install, check_only)).await });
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
