//! SIGINT/SIGTERM (Ctrl-C and console close on Windows) stop the client; on Linux SIGUSR1 asks
//! for a device reopen. The handlers only store to atomics.

use std::sync::atomic::AtomicBool;
#[cfg(unix)]
use std::sync::atomic::Ordering;

pub static TERM: AtomicBool = AtomicBool::new(false);
pub static USR1: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_usr1(_: libc::c_int) {
    USR1.store(true, Ordering::SeqCst);
}

pub fn install() {
    prim_sys::signals::install_stop(&TERM);
    // SAFETY: the handler is async-signal-safe (an atomic store).
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGUSR1, on_usr1 as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
    // Windows has no SIGUSR1; a device reopen there waits for the device-change path.
}
