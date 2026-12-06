//! Which file are we updating, and how do we know it is the one running?
//!
//! The running copy is an AppImage. Its runtime sets `$APPIMAGE` to the image's path, but a
//! variable alone is a claim, and the image is never executed to ask it who it is. The claim is
//! accepted only when the kernel agrees with it, on two points:
//!
//!   1. this executable lies inside `$APPDIR` (we run from that mount), and
//!   2. a process of ours whose executable is the very file `$APPIMAGE` names (same device and
//!      inode) is an ancestor of this process (extract-and-run mode, where the runtime waits for
//!      us) or holds the FUSE device open and was started by one of our ancestors (the daemon that
//!      serves our mount, not another launch's daemon for the same or another copy).
//!
//! Limit, stated plainly: the kernel does not say which file a FUSE mount was made from (its
//! source is the literal `squashfuse`). So when two copies of the same file are running and the
//! environment of this process was altered after the runtime set it, the two cannot be told
//! apart. That needs another process of the same user already controlling this one.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::{Kind, Result, UpdateError};
use crate::fsx::{self, Dir, FileId};

/// One process whose executable is the image file.
#[derive(Debug, Clone)]
pub struct Holder {
    pub pid: u32,
    pub uid: u32,
    pub is_ancestor: bool,
    pub has_fuse_open: bool,
    /// Its parent is this process or one of its ancestors: it was started by the chain that started
    /// us (the runtime forks the mount daemon), not by an unrelated launch of another copy.
    pub parent_is_ours: bool,
}

/// What the kernel and the environment say. `decide` is a pure function of this.
#[derive(Debug, Clone)]
pub struct Evidence {
    pub me: u32,
    pub appimage: PathBuf,
    pub appdir: Option<PathBuf>,
    pub exe: PathBuf,
    pub image_is_file: bool,
    pub holders: Vec<Holder>,
}

pub fn decide(e: &Evidence) -> std::result::Result<(), String> {
    if !e.appimage.is_absolute() || !e.image_is_file {
        return Err(format!("$APPIMAGE ({}) is not an absolute path to a file", e.appimage.display()));
    }
    let Some(appdir) = &e.appdir else {
        return Err("$APPDIR is not set, so this does not look like a running AppImage".into());
    };
    if !e.exe.starts_with(appdir) {
        return Err(format!("this program ({}) is not running from $APPDIR ({}), so it is not that AppImage", e.exe.display(), appdir.display()));
    }
    let owned = e.holders.iter().any(|h| h.uid == e.me && (h.is_ancestor || (h.has_fuse_open && h.parent_is_ours)));
    if !owned {
        return Err(format!(
            "no process of yours is serving {} as this program's AppImage, so $APPIMAGE is not trusted (it is not replaced)",
            e.appimage.display()
        ));
    }
    Ok(())
}

fn pid_uid(pid: u32) -> Option<u32> {
    fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid())
}

fn ppid(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

fn ancestors() -> Vec<u32> {
    let mut v = Vec::new();
    let mut p = std::process::id();
    for _ in 0..64 {
        match ppid(p) {
            Some(pp) if pp > 1 => {
                v.push(pp);
                p = pp;
            }
            _ => break,
        }
    }
    v
}

fn holds_open(pid: u32, dev: &Path) -> bool {
    let Ok(rd) = fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
    rd.flatten().any(|e| fs::read_link(e.path()).is_ok_and(|t| t == dev))
}

/// Look at the real system.
pub fn gather(cfg: &Config) -> Result<(Evidence, FileId)> {
    let raw = cfg.appimage.as_ref().ok_or_else(|| UpdateError::new(Kind::NotInstalled, "not running from an AppImage"))?;
    let appimage = fs::canonicalize(raw).map_err(|e| UpdateError::new(Kind::Identity, format!("$APPIMAGE ({}): {e}", raw.display())))?;
    let md = fs::metadata(&appimage).map_err(|e| UpdateError::new(Kind::Identity, format!("{}: {e}", appimage.display())))?;
    let image_id = FileId::of(&md);
    let appdir = cfg.appdir.as_ref().and_then(|d| fs::canonicalize(d).ok());
    let exe = fs::canonicalize(&cfg.exe).unwrap_or_else(|_| cfg.exe.clone());
    let anc = ancestors();
    let me_pid = std::process::id();
    let mut holders = Vec::new();
    if let Ok(rd) = fs::read_dir("/proc") {
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Ok(m) = fs::metadata(format!("/proc/{pid}/exe")) else { continue };
            if FileId::of(&m) != image_id {
                continue;
            }
            let Some(uid) = pid_uid(pid) else { continue };
            holders.push(Holder { pid, uid, is_ancestor: anc.contains(&pid), has_fuse_open: holds_open(pid, &cfg.fuse_dev), parent_is_ours: ppid(pid).is_some_and(|pp| pp == me_pid || anc.contains(&pp)) });
        }
    }
    let ev = Evidence { me: fsx::euid(), appimage, appdir, exe, image_is_file: md.is_file(), holders };
    Ok((ev, image_id))
}

/// The install that is running and that we may replace.
#[derive(Debug)]
pub struct Install {
    pub image: PathBuf,
    pub image_id: FileId,
    /// Where `UpdateNix` lives: next to this executable inside the image.
    pub updater: PathBuf,
    pub state: Dir,
    /// The real path of the state directory, for the one place a path must be handed to another
    /// program.
    pub state_path: PathBuf,
}

fn writable(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| {
        // SAFETY: access(2) on a valid C string.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    })
}

impl Install {
    pub fn detect(cfg: &Config) -> Result<Install> {
        let (ev, image_id) = gather(cfg)?;
        decide(&ev).map_err(|m| UpdateError::new(Kind::Identity, m))?;
        let dir = ev.appimage.parent().ok_or_else(|| UpdateError::new(Kind::Identity, "the AppImage has no directory"))?.to_path_buf();
        if !writable(&ev.appimage) || !writable(&dir) {
            return Err(UpdateError::new(
                Kind::Identity,
                format!(
                    "{} is installed where you cannot write, so Prim will not update it (it never asks for administrator rights); update it as its owner, or install your own copy",
                    ev.appimage.display()
                ),
            ));
        }
        fsx::check_ancestors(&dir).map_err(|e| UpdateError::new(Kind::Identity, format!("the install directory is not private enough to update from: {e:#}")))?;
        let name = ev.appimage.file_name().ok_or_else(|| UpdateError::new(Kind::Identity, "the AppImage has no name"))?.to_string_lossy().to_string();
        let state_name = format!(".{name}.update");
        let dirfd = Dir::open(&dir)?;
        let state = dirfd.private_sub(&state_name).map_err(|e| UpdateError::new(Kind::Identity, format!("{e:#}")))?;
        let updater = ev.exe.parent().map(|p| p.join("UpdateNix")).unwrap_or_default();
        Ok(Install { state_path: dir.join(&state_name), image: ev.appimage, image_id, updater, state })
    }

    /// Still the same file at the same path? Checked under the lock, right before replacing it.
    pub fn image_unchanged(&self) -> bool {
        fs::metadata(&self.image).is_ok_and(|m| FileId::of(&m) == self.image_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev() -> Evidence {
        Evidence {
            me: 1000,
            appimage: "/home/u/Apps/PrimBeta.AppImage".into(),
            appdir: Some("/tmp/.mount_PrimBe1".into()),
            exe: "/tmp/.mount_PrimBe1/usr/bin/prim".into(),
            image_is_file: true,
            holders: vec![Holder { pid: 50, uid: 1000, is_ancestor: false, has_fuse_open: true, parent_is_ours: true }],
        }
    }

    #[test]
    fn a_fuse_daemon_of_ours_is_enough() {
        assert!(decide(&ev()).is_ok());
    }

    #[test]
    fn an_ancestor_is_enough() {
        let mut e = ev();
        e.holders = vec![Holder { pid: 50, uid: 1000, is_ancestor: true, has_fuse_open: false, parent_is_ours: false }];
        assert!(decide(&e).is_ok());
    }

    #[test]
    fn a_claim_nobody_serves_is_refused() {
        let mut e = ev();
        e.holders.clear();
        assert!(decide(&e).unwrap_err().contains("not trusted"));
        // A process with that executable that is neither our ancestor nor the mount daemon.
        e.holders = vec![Holder { pid: 50, uid: 1000, is_ancestor: false, has_fuse_open: false, parent_is_ours: false }];
        assert!(decide(&e).is_err());
    }

    #[test]
    fn an_unrelated_launchs_fuse_daemon_does_not_count() {
        // B's mount daemon holds the device but was not started by our chain.
        let mut e = ev();
        e.holders = vec![Holder { pid: 50, uid: 1000, is_ancestor: false, has_fuse_open: true, parent_is_ours: false }];
        assert!(decide(&e).is_err());
    }

    #[test]
    fn another_users_process_does_not_count() {
        let mut e = ev();
        e.holders = vec![Holder { pid: 50, uid: 0, is_ancestor: true, has_fuse_open: true, parent_is_ours: true }];
        assert!(decide(&e).is_err());
    }

    #[test]
    fn running_from_somewhere_else_is_refused() {
        let mut e = ev();
        e.exe = "/usr/local/bin/prim".into();
        assert!(decide(&e).unwrap_err().contains("not running from $APPDIR"));
        // A prefix that is not a path prefix.
        e.exe = "/tmp/.mount_PrimBe10/usr/bin/prim".into();
        assert!(decide(&e).is_err());
    }

    #[test]
    fn missing_variables_or_a_non_file_are_refused() {
        let mut e = ev();
        e.appdir = None;
        assert!(decide(&e).is_err());
        let mut e = ev();
        e.image_is_file = false;
        assert!(decide(&e).is_err());
        let mut e = ev();
        e.appimage = "relative.AppImage".into();
        assert!(decide(&e).is_err());
    }
}
