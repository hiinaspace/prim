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
    /// The numeric `<pid>` entry an older build's closer looks for (see `join`).
    legacy: PathBuf,
    /// The process name an older build's window has in `/proc/<pid>/comm`.
    legacy_comm: String,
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
        // An older build's closer knows only numeric `<pid>` entries holding the process start time
        // and ignores every other name; without this entry it would stop the session under us when
        // it closes first. The entry carries no lock (the older build checks the process itself),
        // and is removed when we leave.
        let pid = std::process::id();
        let started = start_time(pid).context("cannot read this process's start time")?;
        let legacy = dir.join(pid.to_string());
        if let Err(e) = write_legacy(&legacy, &started) {
            let _ = std::fs::remove_file(dir.join(&name));
            return Err(e).context("cannot register this window for older builds");
        }
        Ok(Windows { dir: dir.to_path_buf(), name, held: Some(f), legacy, legacy_comm: "prim".into() })
    }

    /// Deregister this window; when no other window is alive, run `stop` while the mutex is held,
    /// so a window starting meanwhile waits and then starts its own session.
    pub fn leave(mut self, stop: impl FnOnce()) -> Left {
        let _g = match mutex(&self.dir) {
            Ok(g) => g,
            Err(e) => return Left::Unknown(format!("{e:#}")),
        };
        let _ = std::fs::remove_file(self.dir.join(&self.name));
        let _ = std::fs::remove_file(&self.legacy);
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
            if n.parse::<u32>().is_ok() {
                // A window of an older build (or the legacy entry of a newer one), registered as
                // `<pid>` holding its start time. It counts while that process is the same one.
                match legacy_alive(&e.path(), &n, &self.legacy_comm) {
                    Ok(true) => others = true,
                    Ok(false) => {
                        let _ = std::fs::remove_file(e.path());
                    }
                    Err(why) => return Left::Unknown(format!("cannot tell whether the older window {n} is alive: {why}")),
                }
                continue;
            }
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

/// What a read of `/proc/<pid>/...` says about the process: its text, `Ok(None)` when the process is
/// gone, `Err` when that cannot be told (the read failed some other way, or procfs itself is not
/// readable, in which case "no such file" would prove nothing).
fn proc_text(proc: &Path, pid: u32, file: &str) -> std::result::Result<Option<String>, String> {
    match std::fs::read_to_string(proc.join(pid.to_string()).join(file)) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => {
            std::fs::read_to_string(proc.join("self/stat")).map_err(|e| format!("{} is not readable: {e}", proc.display()))?;
            Ok(None)
        }
        Err(e) => Err(format!("cannot read /proc/{pid}/{file}: {e}")),
    }
}

fn start_time(pid: u32) -> Option<String> {
    start_time_of(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn start_time_of(stat: &str) -> Option<String> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19).map(str::to_string) // field 22
}

/// Is the process an older window entry names still that window? `Err`: that cannot be told (the
/// entry cannot be read, or `/proc` cannot), and the caller must then keep the session.
fn legacy_alive(path: &Path, pid: &str, comm: &str) -> std::result::Result<bool, String> {
    legacy_alive_in(Path::new("/proc"), path, pid, comm)
}

fn legacy_alive_in(proc: &Path, path: &Path, pid: &str, comm: &str) -> std::result::Result<bool, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() {
        return Err("it is not a plain file".into());
    }
    let recorded = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let pid: u32 = pid.parse().map_err(|_| "bad pid".to_string())?;
    if recorded.trim().is_empty() || !recorded.trim().chars().all(|c| c.is_ascii_digit()) {
        return Err("it does not hold a start time".into());
    }
    let Some(name) = proc_text(proc, pid, "comm")? else { return Ok(false) };
    if name.trim() != comm {
        return Ok(false);
    }
    let Some(stat) = proc_text(proc, pid, "stat")? else { return Ok(false) };
    let started = start_time_of(&stat).ok_or_else(|| "its /proc stat is not readable text".to_string())?;
    Ok(started == recorded.trim())
}

fn write_legacy(path: &Path, started: &str) -> io::Result<()> {
    use std::io::Write;
    // A leftover entry of a dead process with this pid is replaced; a link is never followed.
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
    f.write_all(started.as_bytes())?;
    f.sync_all()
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

    /// A child process that is killed and reaped however the test ends, from the moment it exists.
    struct Reap(std::process::Child);
    impl Reap {
        fn sleeper() -> Reap {
            Reap(std::process::Command::new("sleep").arg("30").spawn().unwrap())
        }
        fn id(&self) -> u32 {
            self.0.id()
        }
    }
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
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

    /// An older build's window (a `<pid>` entry with its start time) is a live window: closing the
    /// last new-format window must not stop the session under it.
    #[test]
    fn a_live_window_of_an_older_build_keeps_the_session() {
        let d = dir();
        let mut a = Windows::join(d.path()).unwrap();
        // The older window: another live process, with its start time recorded under its pid.
        let child = Reap::sleeper();
        a.legacy_comm = "sleep".into();
        std::fs::write(d.path().join(child.id().to_string()), start_time(child.id()).unwrap()).unwrap();
        let (r, stopped) = leave(a);
        let kept = d.path().join(child.id().to_string()).exists();
        assert_eq!((r, stopped), (Left::Others, false));
        assert!(kept, "a live older entry is not deleted from here");
    }

    /// What an older build's closer does with the registry: it counts only `<pid>` entries whose
    /// process is still the one that wrote them, and ignores every other name.
    fn older_closer_finds_a_window(dir: &Path, comm: &str) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.parse::<u32>().is_ok() && legacy_alive(&e.path(), &n, comm).unwrap_or(false)
        })
    }

    /// Finding 6, order one: an older window closes first. It must see the newer window.
    #[test]
    fn an_older_window_closing_first_sees_the_newer_one() {
        let d = dir();
        let comm = std::fs::read_to_string("/proc/self/comm").unwrap().trim().to_string();
        let a = Windows::join(d.path()).unwrap();
        assert!(older_closer_finds_a_window(d.path(), &comm), "the older build's closer cannot see the new window");
        let (r, stopped) = leave(a);
        assert_eq!((r, stopped), (Left::Last, true));
        assert!(!older_closer_finds_a_window(d.path(), &comm), "a closed window left an entry behind");
    }

    /// Finding 6, order two: the newer window closes first while an older one is alive.
    #[test]
    fn a_newer_window_closing_first_leaves_the_older_one_running() {
        let d = dir();
        let mut a = Windows::join(d.path()).unwrap();
        a.legacy_comm = "no-such-comm".into(); // our own entry must not count as the older window
        // The older window: a live process with a start time recorded under its pid.
        let child = Reap::sleeper();
        std::fs::write(d.path().join(child.id().to_string()), start_time(child.id()).unwrap()).unwrap();
        a.legacy_comm = "sleep".into();
        let (r, stopped) = leave(a);
        assert_eq!((r, stopped), (Left::Others, false));
    }

    /// The procfs read for a live older window fails some way other than "not there" (or procfs is
    /// not readable at all): that is "cannot tell", which keeps the session, never "dead".
    #[test]
    fn an_inconclusive_probe_of_an_older_entry_keeps_the_session() {
        let proc = tempfile::tempdir().unwrap();
        let entry = tempfile::tempdir().unwrap();
        let file = entry.path().join("4242");
        std::fs::write(&file, "123").unwrap();
        // comm is a directory: reading it fails with something other than NotFound.
        std::fs::create_dir_all(proc.path().join("4242/comm")).unwrap();
        let r = legacy_alive_in(proc.path(), &file, "4242", "prim");
        assert!(r.is_err(), "{r:?}");
        // The process is not there and procfs is not readable either: nothing is proven.
        let empty = tempfile::tempdir().unwrap();
        let r = legacy_alive_in(empty.path(), &file, "4242", "prim");
        assert!(r.is_err(), "{r:?}");
        // The process is not there and procfs works: it is gone.
        std::fs::create_dir_all(empty.path().join("self")).unwrap();
        std::fs::write(empty.path().join("self/stat"), "1 (x) S").unwrap();
        assert_eq!(legacy_alive_in(empty.path(), &file, "4242", "prim"), Ok(false));
    }

    #[test]
    fn a_dead_or_reused_older_entry_does_not_keep_the_session() {
        let d = dir();
        let mut a = Windows::join(d.path()).unwrap();
        a.legacy_comm = std::fs::read_to_string("/proc/self/comm").unwrap().trim().to_string();
        // Same pid, wrong start time: the pid was reused by something else.
        std::fs::write(d.path().join(std::process::id().to_string()), "1").unwrap();
        // A pid nothing has.
        std::fs::write(d.path().join("4194300"), "1").unwrap();
        assert_eq!(leave(a), (Left::Last, true));
    }

    #[test]
    fn an_unreadable_older_entry_keeps_the_session() {
        let d = dir();
        let a = Windows::join(d.path()).unwrap();
        std::fs::write(d.path().join("4194301"), "not a start time").unwrap();
        let (r, stopped) = leave(a);
        assert!(matches!(r, Left::Unknown(_)), "{r:?}");
        assert!(!stopped);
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
        let mut child = Reap(std::process::Command::new(exe)
            .args(["--exact", "windows::tests::child_holds_a_window", "--nocapture", "--test-threads=1"])
            .env("PRIM_WINDOWS_TEST_DIR", d.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap());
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
        child.0.kill().unwrap();
        child.0.wait().unwrap();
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
