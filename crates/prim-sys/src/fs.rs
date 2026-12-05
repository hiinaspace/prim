//! File-system seams: private modes, single-instance locks, positioned reads.
//!
//! Windows has no mode bits; the per-user directories under `%LOCALAPPDATA%` and
//! `%APPDATA%` already carry an ACL that admits only the user, SYSTEM and administrators,
//! so the "private" helpers there are no-ops by design.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Create `dir` (and parents) and make it owner-only (`0700` on Linux).
pub fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    restrict_dir(dir)
}

/// Owner-only directory permissions (`0700`).
pub fn restrict_dir(dir: &Path) -> io::Result<()> {
    imp::set_mode(dir, 0o700)
}

/// Owner-only file permissions (`0600`).
pub fn restrict_file(path: &Path) -> io::Result<()> {
    imp::set_mode(path, 0o600)
}

/// Make files opened with `opts` get `mode` when created (ignored on Windows).
pub fn create_mode(opts: &mut OpenOptions, mode: u32) -> &mut OpenOptions {
    imp::create_mode(opts, mode)
}

/// Take a process-lifetime exclusive lock on `path` (created if absent). `None` when
/// another process holds it. The lock goes with the returned file.
pub fn lock_exclusive(path: &Path) -> Option<File> {
    imp::lock_exclusive(path)
}

/// Fill `buf` from `file` at `offset`, without moving a shared cursor.
pub fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    imp::read_exact_at(file, buf, offset)
}

/// Write all of `buf` to `file` at `offset`, without moving a shared cursor.
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    imp::write_all_at(file, buf, offset)
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt};

    pub fn set_mode(p: &Path, mode: u32) -> io::Result<()> {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
    }

    pub fn create_mode(o: &mut OpenOptions, mode: u32) -> &mut OpenOptions {
        o.mode(mode)
    }

    pub fn lock_exclusive(path: &Path) -> Option<File> {
        use std::os::fd::AsRawFd;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let f = OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
        // SAFETY: flock on a descriptor we own.
        (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f)
    }

    pub fn read_exact_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<()> {
        f.read_exact_at(buf, off)
    }

    pub fn write_all_at(f: &File, buf: &[u8], off: u64) -> io::Result<()> {
        f.write_all_at(buf, off)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::fs::{FileExt, OpenOptionsExt};

    pub fn set_mode(_: &Path, _: u32) -> io::Result<()> {
        Ok(())
    }

    pub fn create_mode(o: &mut OpenOptions, _: u32) -> &mut OpenOptions {
        o
    }

    /// Opening with share mode 0 refuses every other open of the file while ours lives.
    pub fn lock_exclusive(path: &Path) -> Option<File> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(path).ok()
    }

    pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut off: u64) -> io::Result<()> {
        while !buf.is_empty() {
            match f.seek_read(buf, off)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => {
                    buf = &mut buf[n..];
                    off += n as u64;
                }
            }
        }
        Ok(())
    }

    pub fn write_all_at(f: &File, mut buf: &[u8], mut off: u64) -> io::Result<()> {
        while !buf.is_empty() {
            match f.seek_write(buf, off)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => {
                    buf = &buf[n..];
                    off += n as u64;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prim-sys-fs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn read_exact_at_reads_the_requested_window_and_stops_at_eof() {
        let d = tmp("readat");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("f");
        std::fs::write(&p, b"0123456789").unwrap();
        let f = File::open(&p).unwrap();
        let mut b = [0u8; 4];
        read_exact_at(&f, &mut b, 3).unwrap();
        assert_eq!(&b, b"3456");
        assert_eq!(read_exact_at(&f, &mut b, 8).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn exclusive_lock_is_exclusive_and_released_with_the_file() {
        let d = tmp("lock");
        let p = d.join("sub").join("x.lock");
        let first = lock_exclusive(&p).expect("first holder");
        assert!(lock_exclusive(&p).is_none(), "second holder must be refused");
        drop(first);
        assert!(lock_exclusive(&p).is_some(), "free again after the holder is gone");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_is_0700_and_create_mode_applies() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("modes");
        private_dir(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        let p = d.join("secret");
        let mut o = OpenOptions::new();
        let mut f = create_mode(o.write(true).create(true), 0o600).open(&p).unwrap();
        f.write_all(b"x").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

#[cfg(all(test, windows))]
mod win_tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prim-sys-fsW-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn restrict_file_really_restricts() {
        let d = tmp("rf");
        let f = d.join("secret");
        std::fs::write(&f, b"x").unwrap();
        restrict_file(&f).unwrap();
        let r = crate::acl_test::report(&f);
        assert!(r.protected);
        assert_eq!(r.entries, vec![(crate::acl_test::current_sid(), "Allow".to_string())]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn private_dir_refuses_a_directory_other_accounts_can_write() {
        let d = tmp("open");
        crate::acl_test::grant_everyone(&d);
        assert!(private_dir(&d).is_err(), "a directory Everyone can write is not a place for a secret");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_new_private_dir_is_owner_only() {
        let d = tmp("new").join("sub");
        private_dir(&d).unwrap();
        let r = crate::acl_test::report(&d);
        assert!(r.protected);
        assert_eq!(r.entries, vec![(crate::acl_test::current_sid(), "Allow".to_string())]);
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
}
