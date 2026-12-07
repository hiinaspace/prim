//! Small file-system helpers for a directory only we may use.
//!
//! Everything the updater keeps lives in one private directory beside the install. It is opened
//! once, checked once, and then held by file descriptor: every later operation goes through
//! `/proc/self/fd/N/...`, so no path component can be swapped for a link between the check and
//! the use.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};

/// Device and inode: what the kernel means by "the same file".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

impl FileId {
    pub fn of(m: &fs::Metadata) -> FileId {
        FileId { dev: m.dev(), ino: m.ino() }
    }
}

pub fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

pub fn unique_suffix() -> String {
    let n = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}.{n}", std::process::id())
}

/// Every directory from `/` down to `dir` must belong to root or to us and must not let anyone else
/// add or replace entries (a group- or world-writable directory is accepted only when sticky and
/// not `dir` itself). `dir` itself must be ours. `dir` must already be canonical.
pub fn check_ancestors(dir: &Path) -> Result<()> {
    let me = euid();
    let mut cur = PathBuf::new();
    let comps: Vec<_> = dir.components().collect();
    for (i, c) in comps.iter().enumerate() {
        cur.push(c);
        let last = i + 1 == comps.len();
        let m = fs::symlink_metadata(&cur).with_context(|| format!("looking at {}", cur.display()))?;
        if !m.file_type().is_dir() {
            bail!("{} is not a plain directory", cur.display());
        }
        let others_write = m.mode() & 0o022 != 0;
        let sticky = m.mode() & 0o1000 != 0;
        if last {
            if m.uid() != me {
                bail!("{} belongs to another user", cur.display());
            }
            if others_write {
                bail!("{} can be changed by other users (mode {:o})", cur.display(), m.mode() & 0o7777);
            }
        } else {
            if m.uid() != 0 && m.uid() != me {
                bail!("{} belongs to another user", cur.display());
            }
            if others_write && !sticky {
                bail!("{} can be changed by other users (mode {:o})", cur.display(), m.mode() & 0o7777);
            }
        }
    }
    Ok(())
}

/// A directory held open. `path(name)` names something inside it through the open descriptor.
#[derive(Debug)]
pub struct Dir {
    f: File,
}

impl Dir {
    /// Open an existing directory without following a final link.
    pub fn open(p: &Path) -> Result<Dir> {
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(p)
            .with_context(|| format!("opening {}", p.display()))?;
        Ok(Dir { f })
    }

    /// Open `p`, which must be ours and closed to others, creating it (0700) if it is missing.
    pub fn open_private(p: &Path) -> Result<Dir> {
        match fs::DirBuilder::new().mode(0o700).create(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("creating {}", p.display())),
        }
        let d = Dir::open(p).with_context(|| format!("{} is not a plain directory (a link?)", p.display()))?;
        d.check_private(p)?;
        Ok(d)
    }

    fn check_private(&self, shown: &Path) -> Result<()> {
        let m = self.f.metadata()?;
        if m.uid() != euid() {
            bail!("{} belongs to another user", shown.display());
        }
        if m.mode() & 0o077 != 0 {
            bail!("{} is open to other users (mode {:o})", shown.display(), m.mode() & 0o777);
        }
        Ok(())
    }

    pub fn id(&self) -> Result<FileId> {
        Ok(FileId::of(&self.f.metadata()?))
    }

    /// The directory itself, as a path that stays valid as long as `self` lives.
    pub fn here(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.f.as_raw_fd()))
    }

    pub fn path(&self, name: &str) -> PathBuf {
        debug_assert!(!name.contains('/') && name != ".." && name != ".");
        self.here().join(name)
    }

    /// Create (0700) or open a private subdirectory.
    pub fn private_sub(&self, name: &str) -> Result<Dir> {
        Dir::open_private(&self.path(name))
    }

    pub fn exists(&self, name: &str) -> bool {
        fs::symlink_metadata(self.path(name)).is_ok()
    }

    /// Names of the entries.
    pub fn list(&self) -> Result<Vec<String>> {
        let mut v = Vec::new();
        for e in fs::read_dir(self.here())? {
            v.push(e?.file_name().to_string_lossy().to_string());
        }
        Ok(v)
    }

    /// Write `bytes` as `name` all at once: a temp file, fsync, rename, fsync of the directory.
    pub fn write_atomic(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let tmp = format!(".tmp.{}", unique_suffix());
        let r = (|| -> Result<()> {
            let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(self.path(&tmp))?;
            f.write_all(bytes)?;
            f.sync_all()?;
            fs::rename(self.path(&tmp), self.path(name))?;
            Ok(())
        })();
        if r.is_err() {
            let _ = fs::remove_file(self.path(&tmp));
        }
        r.with_context(|| format!("writing {name}"))?;
        self.f.sync_all().ok();
        Ok(())
    }

    /// Read a whole small file; `Ok(None)` when it is not there. It is opened without blocking and
    /// without following a link, and must be a regular file: a FIFO or a directory left at a state
    /// path is an error, never a hang.
    pub fn read_opt(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        read_regular(&self.path(name), limit).with_context(|| format!("reading {name}"))
    }

    /// Remove a directory we made, with everything in it. Only for names this tool created.
    pub fn remove_tree(&self, name: &str) {
        let _ = fs::remove_dir_all(self.path(name));
    }

    pub fn remove_file(&self, name: &str) {
        let _ = fs::remove_file(self.path(name));
    }

    /// A scratch directory for one run. It carries a lock that its owner holds for as long as it lives
    /// (the kernel drops it if the owner dies), so `sweep_scratch` can tell a dead run's leftovers
    /// from a live run's work without a lock on the whole install.
    pub fn scratch(&self) -> Result<Scratch> {
        let name = format!("work.{}", unique_suffix());
        let dir = self.private_sub(&name)?;
        let alive = Lock::try_exclusive(&dir, ".alive")?.context("a new scratch directory was already locked")?;
        Ok(Scratch { name, dir, parent: self.here(), _alive: alive })
    }

    /// Remove scratch directories whose owner is gone. A directory that is very new is left alone
    /// (its owner may not have taken its lock yet).
    pub fn sweep_scratch(&self) {
        let Ok(names) = self.list() else { return };
        for n in names {
            if !n.starts_with("work.") {
                continue;
            }
            let p = self.path(&n);
            let Ok(m) = fs::symlink_metadata(&p) else { continue };
            if !m.file_type().is_dir() || m.uid() != euid() {
                continue;
            }
            let old = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e > Duration::from_secs(30));
            if !old {
                continue;
            }
            let held = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(p.join(".alive")) {
                // SAFETY: flock on an fd we own.
                Ok(f) => (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }) != 0,
                Err(_) => false,
            };
            if !held {
                let _ = fs::remove_dir_all(&p);
            }
        }
    }
}

/// One run's scratch directory (see `Dir::scratch`); removed when dropped.
#[derive(Debug)]
pub struct Scratch {
    pub name: String,
    pub dir: Dir,
    parent: PathBuf,
    _alive: Lock,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.parent.join(&self.name));
    }
}

/// An advisory lock held by an open file, released when dropped (or when the process dies).
#[derive(Debug)]
pub struct Lock {
    _f: File,
}

impl Lock {
    fn open(dir: &Dir, name: &str) -> Result<File> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            // O_NONBLOCK: a FIFO left at the lock's name is an error, never a wait.
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(dir.path(name))
            .with_context(|| format!("opening lock {name}"))
            .and_then(|f| {
                if !f.metadata()?.file_type().is_file() {
                    bail!("lock {name} is not a regular file");
                }
                Ok(f)
            })
    }

    /// `Ok(None)` when somebody else holds it.
    pub fn try_exclusive(dir: &Dir, name: &str) -> Result<Option<Lock>> {
        let f = Lock::open(dir, name)?;
        // SAFETY: flock on an fd we own.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(Lock { _f: f }));
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Ok(None);
        }
        Err(e).context("locking")
    }
}

/// Create (0700) or check a directory that only we may use, below ancestors that only we or root
/// can change. For runtime directories (sockets, registries).
pub fn private_dir(d: &Path) -> Result<PathBuf> {
    if let Some(parent) = d.parent() {
        fs::create_dir_all(parent)?;
    }
    Dir::open_private(d)?;
    Ok(d.to_path_buf())
}

/// Open a path for reading a regular file only: no link followed, no waiting on a FIFO, the type
/// checked on the open descriptor. `Ok(None)` when it is not there.
pub fn open_regular(p: &Path) -> Result<Option<File>> {
    let f = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("opening {}", p.display())),
    };
    if !f.metadata()?.file_type().is_file() {
        bail!("{} is not a regular file", p.display());
    }
    Ok(Some(f))
}

/// A whole small regular file (see `open_regular`); at most `limit` bytes.
pub fn read_regular(p: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let Some(f) = open_regular(p)? else { return Ok(None) };
    let mut buf = Vec::new();
    f.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        bail!("{} is larger than expected", p.display());
    }
    Ok(Some(buf))
}
