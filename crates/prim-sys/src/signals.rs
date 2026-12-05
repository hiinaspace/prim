//! Stop requests. On Linux `SIGINT`/`SIGTERM`; on Windows the console control events
//! (Ctrl-C, Ctrl-Break, window close, logoff, shutdown). A process with no console (the
//! background helpers) is stopped through its protocol or [`crate::proc::terminate`].

use std::sync::atomic::{AtomicBool, Ordering};

/// Make a stop request set `flag`. Async-signal-safe: the handler only stores to an atomic.
/// Call once per process.
pub fn install_stop(flag: &'static AtomicBool) {
    imp::install_stop(flag)
}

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

    pub fn install_stop(flag: &'static AtomicBool) {
        FLAG.store(flag as *const AtomicBool as *mut AtomicBool, Ordering::SeqCst);
        // SAFETY: the handler is async-signal-safe (an atomic load and store).
        unsafe {
            libc::signal(libc::SIGINT, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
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
    use windows_sys::Win32::Foundation::BOOL;
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    unsafe extern "system" fn on_ctrl(_kind: u32) -> BOOL {
        raise_flag();
        1
    }

    pub fn install_stop(flag: &'static AtomicBool) {
        FLAG.store(flag as *const AtomicBool as *mut AtomicBool, Ordering::SeqCst);
        // SAFETY: the handler only touches an atomic; it stays registered for the process.
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
    }

    pub struct Terminate {
        brk: tokio::signal::windows::CtrlBreak,
        close: tokio::signal::windows::CtrlClose,
        shutdown: tokio::signal::windows::CtrlShutdown,
    }

    impl Terminate {
        pub fn new() -> std::io::Result<Terminate> {
            use tokio::signal::windows as w;
            Ok(Terminate { brk: w::ctrl_break()?, close: w::ctrl_close()?, shutdown: w::ctrl_shutdown()? })
        }

        pub async fn recv(&mut self) {
            tokio::select! {
                _ = self.brk.recv() => {}
                _ = self.close.recv() => {}
                _ = self.shutdown.recv() => {}
            }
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
        install_stop(&F);
        // SAFETY: signalling ourselves; the handler is installed.
        unsafe { libc::raise(libc::SIGTERM) };
        assert!(F.load(Ordering::SeqCst));
    }
}
