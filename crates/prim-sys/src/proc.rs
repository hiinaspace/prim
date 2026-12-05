//! Child-process lifetime. The rules Prim needs from the OS:
//!
//! * a **background** child that outlives its launcher (the room daemon, the session);
//! * a **tied** child that cannot outlive its parent, however the parent dies (the voice
//!   client must not keep a microphone open after the session is gone; mpv must not stay on
//!   screen after `prim watch` dies);
//! * stopping a child we started, and asking whether a pid still runs.
//!
//! Linux: `setsid`, `PR_SET_PDEATHSIG` (fires when the forking *thread* exits, so tie from a
//! thread that lives as long as the process). Windows: `CREATE_NO_WINDOW |
//! CREATE_NEW_PROCESS_GROUP`, and one kill-on-close Job Object per process that every tied
//! child is assigned to right after spawn; closing the last handle to the job (the process
//! exiting or crashing) terminates the children. A child can in principle do work between
//! `CreateProcess` and the assignment; tied children here do none that matters.

use std::io;
use std::process::{Child, Command};

/// Run `cmd` detached from the launcher's session/console so nothing that happens to the
/// launcher (terminal closed, scope stopped) reaches it.
pub fn detach(cmd: &mut Command) {
    imp::detach(cmd)
}

/// Put `cmd` in its own process group (no group signal from the launcher's terminal reaches it).
pub fn own_group(cmd: &mut Command) {
    imp::own_group(cmd)
}

/// Make `cmd` die with this process. `hard`: killed outright (Linux `SIGKILL`); otherwise
/// asked to stop (Linux `SIGTERM`; Windows has only the hard form). Call [`adopt`] on the
/// spawned child as well.
pub fn tie_to_parent(cmd: &mut Command, hard: bool) {
    imp::tie_to_parent(cmd, hard)
}

/// Second half of [`tie_to_parent`], after `spawn`. A no-op on Linux.
pub fn adopt(child: &Child) -> io::Result<()> {
    imp::adopt(child)
}

/// Ask a process we started to stop (Linux `SIGTERM`; Windows `TerminateProcess`, so
/// programs that need a clean stop are asked through their protocol first).
pub fn terminate(pid: u32) {
    imp::terminate(pid)
}

/// Stop a process now (`SIGKILL` / `TerminateProcess`).
pub fn kill(pid: u32) {
    imp::kill(pid)
}

/// Is `pid` a running process (a zombie awaiting its parent counts as gone)?
pub fn pid_alive(pid: u32) -> bool {
    imp::pid_alive(pid)
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::process::CommandExt;

    pub fn detach(cmd: &mut Command) {
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    pub fn own_group(cmd: &mut Command) {
        cmd.process_group(0);
    }

    pub fn tie_to_parent(cmd: &mut Command, hard: bool) {
        // SAFETY: getpid is async-signal-safe.
        let parent = unsafe { libc::getpid() };
        let sig = if hard { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: only async-signal-safe calls (prctl, getppid, _exit) between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, sig as libc::c_ulong);
                // The parent may have died before the signal was armed.
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }

    pub fn adopt(_: &Child) -> io::Result<()> {
        Ok(())
    }

    pub fn terminate(pid: u32) {
        // SAFETY: plain signal to a pid the caller started.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    }

    pub fn kill(pid: u32) {
        // SAFETY: as above.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }

    pub fn pid_alive(pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            // "pid (comm) S ...": the state follows the last ')'.
            Ok(s) => s.rsplit(')').next().and_then(|t| t.trim().chars().next()).is_some_and(|c| c != 'Z' && c != 'X'),
            Err(_) => false,
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, TerminateProcess, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    const STILL_ACTIVE: u32 = 259;
    const FLAGS: u32 = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;

    pub fn detach(cmd: &mut Command) {
        cmd.creation_flags(FLAGS);
    }

    pub fn own_group(cmd: &mut Command) {
        cmd.creation_flags(FLAGS);
    }

    pub fn tie_to_parent(_: &mut Command, _: bool) {}

    /// The process-wide kill-on-close job. The handle is never closed: it closes when the
    /// process ends, which is the point.
    fn job() -> io::Result<HANDLE> {
        static JOB: OnceLock<Result<usize, i32>> = OnceLock::new();
        let r = JOB.get_or_init(|| {
            // SAFETY: plain Win32 calls with valid arguments; the info struct is zeroed POD.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return Err(io::Error::last_os_error().raw_os_error().unwrap_or(-1));
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 {
                    let e = io::Error::last_os_error().raw_os_error().unwrap_or(-1);
                    CloseHandle(h);
                    return Err(e);
                }
                Ok(h as usize)
            }
        });
        match r {
            Ok(h) => Ok(*h as HANDLE),
            Err(code) => Err(io::Error::from_raw_os_error(*code)),
        }
    }

    pub fn adopt(child: &Child) -> io::Result<()> {
        let job = job()?;
        // SAFETY: both handles are valid; the child handle is owned by `child`.
        if unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn terminate(pid: u32) {
        kill(pid)
    }

    pub fn kill(pid: u32) {
        // SAFETY: open, terminate and close a process by pid.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }

    pub fn pid_alive(pid: u32) -> bool {
        // SAFETY: as above; the exit code is read into a valid out pointer.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    /// The tests re-run this test binary as a helper. `PRIM_SYS_ROLE` picks what it does;
    /// without it `helper_main` is an ordinary no-op test.
    const ROLE: &str = "PRIM_SYS_ROLE";

    fn me(role: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "proc::tests::helper_main", "--nocapture", "--test-threads=1"]).env(ROLE, role);
        c
    }

    #[test]
    fn helper_main() {
        match std::env::var(ROLE).as_deref() {
            Ok("sleeper") => std::thread::sleep(Duration::from_secs(120)),
            Ok("middle") => {
                // Spawn a tied sleeper, report its pid, then wait to be killed.
                let mut c = me("sleeper");
                c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                tie_to_parent(&mut c, true);
                let child = c.spawn().unwrap();
                adopt(&child).unwrap();
                // libtest leaves its "test ... " prefix on the line: start ours fresh.
                println!("\nCHILD {}", child.id());
                use std::io::Write;
                std::io::stdout().flush().unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            Ok("middle_noadopt") => {
                // As "middle", but the supervisor never gets to call `adopt`: it dies first.
                let mut c = me("sleeper");
                c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                let _ = tie_to_parent(&mut c, true);
                let child = c.spawn().unwrap();
                println!("\nCHILD {}", child.id());
                use std::io::Write;
                std::io::stdout().flush().unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            _ => {}
        }
    }

    fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        f()
    }

    #[test]
    fn terminate_stops_a_child_and_pid_alive_notices() {
        let mut c = me("sleeper");
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = c.spawn().unwrap();
        let pid = child.id();
        assert!(pid_alive(pid));
        terminate(pid);
        child.wait().unwrap();
        assert!(wait_until(5, || !pid_alive(pid)));
    }

    #[test]
    fn a_tied_child_dies_when_its_parent_is_killed_hard() {
        let mut c = me("middle");
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        detach(&mut c);
        let mut middle = c.spawn().unwrap();
        let mut lines = BufReader::new(middle.stdout.take().unwrap()).lines();
        let pid: u32 = loop {
            let l = lines.next().expect("helper exited before reporting").unwrap();
            if let Some(p) = l.trim().strip_prefix("CHILD ") {
                break p.trim().parse().unwrap();
            }
        };
        assert!(pid_alive(pid), "the tied child must be running while its parent lives");
        // The parent dies without any chance to clean up.
        kill(middle.id());
        middle.wait().unwrap();
        assert!(wait_until(10, || !pid_alive(pid)), "tied child {pid} outlived its parent");
    }

    /// The supervisor can die between `spawn` and `adopt`; the child must still not outlive it.
    #[test]
    fn a_tied_child_dies_with_its_parent_even_if_the_parent_never_adopted_it() {
        let mut c = me("middle_noadopt");
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        detach(&mut c);
        let mut middle = c.spawn().unwrap();
        let mut lines = BufReader::new(middle.stdout.take().unwrap()).lines();
        let pid: u32 = loop {
            let l = lines.next().expect("helper exited before reporting").unwrap();
            if let Some(p) = l.trim().strip_prefix("CHILD ") {
                break p.trim().parse().unwrap();
            }
        };
        assert!(pid_alive(pid));
        kill(middle.id());
        middle.wait().unwrap();
        assert!(wait_until(10, || !pid_alive(pid)), "tied child {pid} outlived its parent");
    }

    #[test]
    fn pid_alive_is_false_for_a_pid_that_does_not_exist() {
        assert!(!pid_alive(u32::MAX - 1));
    }
}
