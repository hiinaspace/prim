//! The windows (`prim play` processes) that share one session, and who stops it.
//!
//! Every window holds a shared `flock` on its own file in the registry directory for as long as it
//! lives. The kernel drops the lock when the process dies, however it dies, so liveness is never
//! guessed from a process id, `/proc` or a recorded start time: there is no stale-entry case to get
//! wrong. A short mutex (`.lock`) makes "register" and "was I the last window, then stop" atomic with
//! respect to each other.
//!
//! The rules, each of which is a test below:
//! - a window that cannot register does not start (it would be invisible to the others, and the
//!   last visible one would stop the session under it);
//! - a window that cannot tell whether others are alive leaves the session running;
//! - only a window file whose lock the closer can take exclusively counts as dead.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

const PREFIX: &str = "w.";
const MUTEX_WAIT: Duration = Duration::from_secs(10);

pub struct Windows {
    dir: PathBuf,
    name: String,
    held: Option<File>,
}

/// What closing a window found.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    /// This was the last window; the stop action ran.
    Last,
    /// Another window is alive; the session stays.
    Others,
    /// The registry could not say; the session stays. The text is for the person.
    Unknown(String),
}

fn flock(f: &File, op: i32) -> io::Result<()> {
    // SAFETY: plain flock on an fd we own.
    if unsafe { libc::flock(f.as_raw_fd(), op) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn open_file(path: &Path, create: bool) -> io::Result<File> {
    std::fs::OpenOptions::new().read(true).write(create).create(create).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)
}

/// The registry mutex, taken with a bound so a wedged holder cannot hang a window forever.
fn mutex(dir: &Path) -> Result<File> {
    let f = open_file(&dir.join(".lock"), true).context("cannot open the window registry")?;
    let end = Instant::now() + MUTEX_WAIT;
    loop {
        match flock(&f, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(()) => return Ok(f),
            Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => {
                if Instant::now() > end {
                    bail!("the window registry stayed locked");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => bail!("cannot lock the window registry: {e}"),
        }
    }
}

impl Windows {
    /// Register this window. An error means: do not start.
    pub fn join(dir: &Path) -> Result<Windows> {
        let _g = mutex(dir)?;
        let name = format!("{PREFIX}{}.{}", std::process::id(), nonce());
        let f = open_file(&dir.join(&name), true).context("cannot register this window")?;
        flock(&f, libc::LOCK_SH).context("cannot register this window")?;
        Ok(Windows { dir: dir.to_path_buf(), name, held: Some(f) })
    }

    /// Deregister this window; when no other window is alive, run `stop` while the mutex is held,
    /// so a window starting meanwhile waits and then starts its own session.
    pub fn leave(mut self, stop: impl FnOnce()) -> Left {
        let _g = match mutex(&self.dir) {
            Ok(g) => g,
            Err(e) => return Left::Unknown(format!("{e:#}")),
        };
        let _ = std::fs::remove_file(self.dir.join(&self.name));
        self.held = None; // drops our shared lock
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) => return Left::Unknown(format!("cannot list the windows: {e}")),
        };
        let mut others = false;
        for e in entries {
            let e = match e {
                Ok(e) => e,
                Err(err) => return Left::Unknown(format!("cannot list the windows: {err}")),
            };
            let n = e.file_name().to_string_lossy().to_string();
            if !n.starts_with(PREFIX) {
                continue;
            }
            match probe(&e.path()) {
                Probe::Dead => {
                    let _ = std::fs::remove_file(e.path());
                }
                Probe::Alive => others = true,
                Probe::Gone => {}
                Probe::Unclear(why) => return Left::Unknown(format!("cannot tell whether {n} is alive: {why}")),
            }
        }
        if others {
            return Left::Others;
        }
        stop();
        Left::Last
    }
}

enum Probe {
    Alive,
    Dead,
    Gone,
    Unclear(String),
}

fn probe(path: &Path) -> Probe {
    let f = match open_file(path, false) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Probe::Gone,
        Err(e) => return Probe::Unclear(e.to_string()),
    };
    match flock(&f, libc::LOCK_EX | libc::LOCK_NB) {
        Ok(()) => Probe::Dead, // nobody holds it: its window is gone
        Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => Probe::Alive,
        Err(e) => Probe::Unclear(e.to_string()),
    }
}

fn nonce() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    format!("{:x}", SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;

    fn dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        d
    }

    fn leave(w: Windows) -> (Left, bool) {
        let ran = Cell::new(false);
        let r = w.leave(|| ran.set(true));
        (r, ran.get())
    }

    #[test]
    fn the_last_window_stops_the_session() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        assert_eq!(leave(a), (Left::Last, true));
    }

    #[test]
    fn a_window_that_stays_keeps_the_session() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        let b = Windows::join(d.path()).unwrap();
        assert_eq!(leave(a), (Left::Others, false));
        assert_eq!(leave(b), (Left::Last, true));
    }

    /// Finding: B fails to register, then A closes and quits the session B is using. B must not start.
    #[test]
    fn a_window_that_cannot_register_does_not_start() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        // The registry directory becomes unusable for new files.
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(Windows::join(d.path()).is_err(), "a window that cannot register must refuse to start");
        }
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        drop(a);
    }

    /// Finding: an unreadable entry was treated as a stale pid and removed, so a live window vanished.
    #[test]
    fn an_entry_that_cannot_be_checked_keeps_the_session() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        let odd = d.path().join("w.1.odd");
        std::fs::write(&odd, b"").unwrap();
        std::fs::set_permissions(&odd, std::fs::Permissions::from_mode(0o000)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            let (r, stopped) = leave(a);
            assert!(matches!(r, Left::Unknown(_)), "{r:?}");
            assert!(!stopped, "the session must not stop when a window cannot be checked");
            assert!(odd.exists(), "an entry that could not be checked is not deleted");
        }
    }

    #[test]
    fn a_symlink_in_the_registry_is_not_followed_or_trusted() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", d.path().join("w.2.link")).unwrap();
        let (r, stopped) = leave(a);
        assert!(matches!(r, Left::Unknown(_)), "{r:?}");
        assert!(!stopped);
    }

    /// A window killed with SIGKILL leaves its file behind but not its lock: it does not count.
    #[test]
    fn a_window_killed_without_cleanup_does_not_keep_the_session_alive() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(exe)
            .args(["--exact", "windows::tests::child_holds_a_window", "--nocapture", "--test-threads=1"])
            .env("PRIM_WINDOWS_TEST_DIR", d.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Wait until the child has registered.
        let end = Instant::now() + Duration::from_secs(20);
        let count = |p: &Path| std::fs::read_dir(p).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(PREFIX)).count();
        while count(d.path()) < 2 {
            assert!(Instant::now() < end, "child never registered");
            std::thread::sleep(Duration::from_millis(20));
        }
        // While it lives, it counts.
        let b = Windows::join(d.path()).unwrap();
        assert_eq!(leave(b), (Left::Others, false));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(leave(a), (Left::Last, true));
        assert_eq!(count(d.path()), 0, "the dead window's file is cleaned up");
    }

    #[test]
    fn child_holds_a_window() {
        let Some(dir) = std::env::var_os("PRIM_WINDOWS_TEST_DIR") else { return };
        let _w = Windows::join(Path::new(&dir)).unwrap();
        std::thread::sleep(Duration::from_secs(120)); // killed by the parent
    }
}
