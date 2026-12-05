//! Stop requests. On Linux `SIGINT`/`SIGTERM`; on Windows the console control events
//! (Ctrl-C, Ctrl-Break, window close, logoff, shutdown). A process with no console (the
//! background helpers) is stopped through its protocol or [`crate::proc::terminate`].

use std::sync::atomic::{AtomicBool, Ordering};

/// Make a stop request set `flag`. Async-signal-safe: the handler only stores to an atomic.
/// Call once per process.
///
/// Fails if the OS refuses the registration: a caller that cannot be stopped cleanly
/// should say so rather than run on.
pub fn install_stop(flag: &'static AtomicBool) -> std::io::Result<()> {
    imp::install_stop(flag)
}

/// Tell the Windows close/logoff/shutdown handler that cleanup is done, so it returns at
/// once. Without it the handler holds the event for [`GRACE`], which is what lets a program
/// finish its work (remove endpoints, stop helpers) before the OS ends the process.
/// A no-op on Linux.
pub fn cleanup_finished() {
    CLEANED.store(true, Ordering::SeqCst);
}

/// How long the handler may hold a close, logoff or shutdown event. Windows ends the
/// process about 5 seconds after a close event (less at shutdown), so stay inside that.
pub const GRACE: std::time::Duration = std::time::Duration::from_millis(4000);

/// A stop request for tokio programs besides Ctrl-C (which callers wait on themselves):
/// `SIGTERM` on Linux, Ctrl-Break/close/shutdown on Windows.
pub struct Terminate(imp::Terminate);

impl Terminate {
    pub fn new() -> std::io::Result<Terminate> {
        imp::Terminate::new().map(Terminate)
    }

    pub async fn recv(&mut self) {
        self.0.recv().await
    }
}

static FLAG: std::sync::atomic::AtomicPtr<AtomicBool> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

static CLEANED: AtomicBool = AtomicBool::new(false);
#[cfg(any(windows, test))]
static ASYNC_MODE: AtomicBool = AtomicBool::new(false);
#[cfg(any(windows, test))]
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
#[cfg(any(windows, test))]
static GRACE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(4000);

/// What a Windows console control event does, as a function so it can be tested anywhere.
/// `kind`: 0 Ctrl-C, 1 Ctrl-Break, 2 close, 5 logoff, 6 shutdown. Returns whether the event
/// was handled (TRUE ends the handler chain).
///
/// Ctrl-C and Ctrl-Break only raise the flag. Close, logoff and shutdown raise it too and
/// then block until [`cleanup_finished`] or the grace period, because the OS ends the
/// process as soon as the handler returns.
#[cfg(any(windows, test))]
pub(crate) fn handle_event(kind: u32) -> bool {
    match kind {
        0 | 1 => {
            // In async mode Ctrl-C belongs to tokio's own `ctrl_c`; leave it to them.
            if kind == 0 && ASYNC_MODE.load(Ordering::SeqCst) {
                return false;
            }
            raise_flag();
            WAKE.notify_one();
            true
        }
        2 | 5 | 6 => {
            raise_flag();
            WAKE.notify_one();
            let grace = std::time::Duration::from_millis(GRACE_MS.load(Ordering::SeqCst));
            let start = std::time::Instant::now();
            while !CLEANED.load(Ordering::SeqCst) && start.elapsed() < grace {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            true
        }
        _ => false,
    }
}

fn raise_flag() {
    let p = FLAG.load(Ordering::SeqCst);
    if !p.is_null() {
        // SAFETY: only ever set from a `&'static AtomicBool` in `install_stop`.
        unsafe { (*p).store(true, Ordering::SeqCst) };
    }
}

#[cfg(unix)]
mod imp {
    use super::*;

    extern "C" fn on_stop(_: libc::c_int) {
        raise_flag();
    }

    pub fn install_stop(flag: &'static AtomicBool) -> std::io::Result<()> {
        FLAG.store(flag as *const AtomicBool as *mut AtomicBool, Ordering::SeqCst);
        // SAFETY: the handler is async-signal-safe (an atomic load and store).
        unsafe {
            for sig in [libc::SIGINT, libc::SIGTERM] {
                if libc::signal(sig, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t) == libc::SIG_ERR {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }

    pub struct Terminate(tokio::signal::unix::Signal);

    impl Terminate {
        pub fn new() -> std::io::Result<Terminate> {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map(Terminate)
        }

        pub async fn recv(&mut self) {
            self.0.recv().await;
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::core::BOOL;
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    unsafe extern "system" fn on_ctrl(kind: u32) -> BOOL {
        handle_event(kind) as BOOL
    }

    fn register() -> std::io::Result<()> {
        static ONCE: std::sync::OnceLock<Result<(), i32>> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| {
            // SAFETY: the handler only touches atomics and a Notify; it stays registered
            // for the life of the process.
            if unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) } == 0 {
                Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1))
            } else {
                Ok(())
            }
        })
        .map_err(std::io::Error::from_raw_os_error)
    }

    pub fn install_stop(flag: &'static AtomicBool) -> std::io::Result<()> {
        FLAG.store(flag as *const AtomicBool as *mut AtomicBool, Ordering::SeqCst);
        register()
    }

    pub struct Terminate;

    impl Terminate {
        pub fn new() -> std::io::Result<Terminate> {
            register()?;
            ASYNC_MODE.store(true, Ordering::SeqCst);
            Ok(Terminate)
        }

        pub async fn recv(&mut self) {
            WAKE.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raise_without_install_is_harmless() {
        raise_flag();
    }

    #[cfg(unix)]
    #[test]
    fn sigterm_sets_the_installed_flag() {
        static F: AtomicBool = AtomicBool::new(false);
        install_stop(&F).unwrap();
        // SAFETY: signalling ourselves; the handler is installed.
        unsafe { libc::raise(libc::SIGTERM) };
        assert!(F.load(Ordering::SeqCst));
    }

    /// Close, logoff and shutdown events hold the OS until cleanup is reported (finding 7).
    #[test]
    fn close_logoff_and_shutdown_block_until_cleanup_finished_but_ctrl_c_does_not() {
        use std::time::{Duration, Instant};
        // One test owns the shared statics (flag, cleanup, grace).
        static F: AtomicBool = AtomicBool::new(false);
        FLAG.store(&F as *const AtomicBool as *mut AtomicBool, Ordering::SeqCst);

        // Ctrl-C and Ctrl-Break: raise and return at once.
        let t = Instant::now();
        assert!(handle_event(1));
        assert!(F.load(Ordering::SeqCst));
        assert!(t.elapsed() < Duration::from_millis(500));
        F.store(false, Ordering::SeqCst);

        // Unknown events are not ours.
        assert!(!handle_event(3));

        for kind in [2u32, 5, 6] {
            F.store(false, Ordering::SeqCst);
            CLEANED.store(false, Ordering::SeqCst);
            GRACE_MS.store(10_000, Ordering::SeqCst);
            let done = std::thread::spawn(move || {
                let t = Instant::now();
                let r = handle_event(kind);
                (r, t.elapsed())
            });
            std::thread::sleep(Duration::from_millis(300));
            assert!(F.load(Ordering::SeqCst), "event {kind} must raise the flag");
            assert!(!done.is_finished(), "event {kind} returned before cleanup finished");
            cleanup_finished();
            let (r, took) = done.join().unwrap();
            assert!(r && took < Duration::from_secs(5), "event {kind}: {r} {took:?}");
        }

        // Without cleanup the hold ends at the grace period, not never.
        CLEANED.store(false, Ordering::SeqCst);
        GRACE_MS.store(200, Ordering::SeqCst);
        let t = Instant::now();
        assert!(handle_event(2));
        assert!(t.elapsed() >= Duration::from_millis(150) && t.elapsed() < Duration::from_secs(3));
        GRACE_MS.store(4000, Ordering::SeqCst);
        CLEANED.store(false, Ordering::SeqCst);
    }
}
