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
//! CREATE_NEW_PROCESS_GROUP`, and one kill-on-close Job Object per process. Tied children
//! are created suspended, assigned to the job, then resumed, so they never run outside it
//! and the launcher itself is never in the job (what it starts to outlive itself is not
//! caught); closing the last handle to the job (the process exiting or crashing) terminates
//! the children. A launcher that dies between spawn and adopt leaves its child suspended,
//! never running.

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
///
/// Fallible, and meant to be called before `spawn`, after `detach`/`own_group`: on Windows
/// it makes the child start suspended, and [`adopt`] puts it in the kill-on-close job and
/// lets it run. If the job cannot be made the error says so and the helper must not start.
pub fn tie_to_parent(cmd: &mut Command, hard: bool) -> io::Result<()> {
    imp::tie_to_parent(cmd, hard)
}

/// Second half of [`tie_to_parent`], after `spawn`: puts the child in the job and starts it
/// (Windows). On `Err` the caller must kill and wait for the child. A no-op on Linux.
pub fn adopt(child: &Child) -> io::Result<()> {
    imp::adopt(child)
}

/// Start `cmd` so that it keeps running after this process ends (the session a client
/// launches). Like [`detach`]; on Windows it never joins this process's kill-on-close job
/// because that job only ever holds tied children.
pub fn survive_parent(cmd: &mut Command) {
    imp::survive_parent(cmd)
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

    pub fn survive_parent(cmd: &mut Command) {
        detach(cmd)
    }

    pub fn tie_to_parent(cmd: &mut Command, hard: bool) -> io::Result<()> {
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
        Ok(())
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
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, OpenThread, ResumeThread, TerminateProcess, CREATE_NEW_PROCESS_GROUP,
        CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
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

    /// The session a window starts must outlive it. The launcher is never in the
    /// kill-on-close job (only tied children are), so there is nothing to break away from.
    pub fn survive_parent(cmd: &mut Command) {
        cmd.creation_flags(FLAGS);
    }

    /// The process-wide kill-on-close job. The handle is never closed: it closes when the
    /// process ends, which kills everything in it. Only tied children are put in it;
    /// this process never joins.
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
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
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

    /// Create the child suspended (call this after `detach`/`own_group`: the flags are
    /// set, not merged). [`adopt`] puts it in the job and only then lets it run, so a tied
    /// child never executes a single instruction outside the job, and the launcher itself
    /// stays out of the job.
    pub fn tie_to_parent(cmd: &mut Command, _: bool) -> io::Result<()> {
        job().map_err(|e| {
            io::Error::new(e.kind(), format!("cannot create the Job Object that supervises helpers: {e}"))
        })?;
        cmd.creation_flags(FLAGS | CREATE_SUSPENDED);
        Ok(())
    }

    pub fn adopt(child: &Child) -> io::Result<()> {
        let job = job()?;
        // SAFETY: both handles are valid; the child handle is owned by `child`.
        unsafe {
            if AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                return Err(io::Error::new(
                    io::Error::last_os_error().kind(),
                    format!("could not put the helper in the kill-on-close job (an enclosing job that forbids nesting?): {}", io::Error::last_os_error()),
                ));
            }
            let mut inside = 0i32;
            if IsProcessInJob(child.as_raw_handle() as HANDLE, job, &mut inside) == 0 || inside == 0 {
                return Err(io::Error::other("the helper process is not inside the kill-on-close job"));
            }
        }
        resume(child.id())
    }

    /// Let a suspended child's threads run (a new process has exactly one).
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: the snapshot and thread handles are closed below; the entry is zeroed POD
        // with its size set as the API requires.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap as isize == -1 || snap.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut e: THREADENTRY32 = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let mut resumed = 0;
            let mut ok = Thread32First(snap, &mut e);
            while ok != 0 {
                if e.th32OwnerProcessID == pid {
                    let t = OpenThread(THREAD_SUSPEND_RESUME, 0, e.th32ThreadID);
                    if !t.is_null() {
                        if ResumeThread(t) != u32::MAX {
                            resumed += 1;
                        }
                        CloseHandle(t);
                    }
                }
                ok = Thread32Next(snap, &mut e);
            }
            CloseHandle(snap);
            if resumed == 0 {
                return Err(io::Error::other("could not start the helper after tying it to the job"));
            }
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
                tie_to_parent(&mut c, true).unwrap();
                let child = c.spawn().unwrap();
                adopt(&child).unwrap();
                // libtest leaves its "test ... " prefix on the line: start ours fresh.
                println!("\nCHILD {}", child.id());
                use std::io::Write;
                std::io::stdout().flush().unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            Ok("marker") => {
                std::fs::write(std::env::var("PRIM_SYS_MARK").unwrap(), b"ran").unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            Ok("middle_noadopt") => {
                // As "middle", but the supervisor never gets to call `adopt`: it dies first.
                let mut c = me("marker");
                c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                tie_to_parent(&mut c, true).unwrap();
                let child = c.spawn().unwrap();
                println!("\nCHILD {}", child.id());
                use std::io::Write;
                std::io::stdout().flush().unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            #[cfg(windows)]
            Ok("launcher") => {
                // A window: ties a helper, starts a session that must outlive it, then waits
                // to be killed. Waits for "go" so the test can first put it in an outer job.
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
                let mut t = me("sleeper");
                t.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                tie_to_parent(&mut t, true).unwrap();
                let tied = t.spawn().unwrap();
                adopt(&tied).unwrap();
                let mut sv = me("sleeper");
                sv.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                survive_parent(&mut sv);
                let survivor = sv.spawn().unwrap();
                println!("\nPIDS {} {}", tied.id(), survivor.id());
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

    /// The supervisor can die between `spawn` and `adopt`. On Windows the child is created
    /// suspended, so it must not have run a single instruction outside the job.
    #[cfg(windows)]
    #[test]
    fn a_tied_child_that_was_never_adopted_never_runs() {
        let dir = std::env::temp_dir().join(format!("prim-sys-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mark = dir.join("ran");
        let mut c = me("middle_noadopt");
        c.env("PRIM_SYS_MARK", &mark).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        detach(&mut c);
        let mut middle = c.spawn().unwrap();
        let mut lines = BufReader::new(middle.stdout.take().unwrap()).lines();
        let pid: u32 = loop {
            let l = lines.next().expect("helper exited before reporting").unwrap();
            if let Some(p) = l.trim().strip_prefix("CHILD ") {
                break p.trim().parse().unwrap();
            }
        };
        std::thread::sleep(Duration::from_millis(1000));
        let ran = mark.exists();
        kill(middle.id());
        middle.wait().unwrap();
        kill(pid); // the suspended orphan: only this test's own pid
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!ran, "a tied child ran before it was put in the job");
    }

    #[cfg(windows)]
    #[test]
    fn a_survive_parent_child_outlives_a_launcher_that_tied_a_helper_even_inside_an_outer_job() {
        use std::io::Write;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
        // An outer job with no limits at all: in particular no permission to break away.
        // SAFETY: plain Win32 calls; the handle is kept open for the whole test.
        let outer = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!outer.is_null());
        let mut c = me("launcher");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        detach(&mut c);
        let mut launcher = c.spawn().unwrap();
        assert_ne!(unsafe { AssignProcessToJobObject(outer, launcher.as_raw_handle() as _) }, 0);
        writeln!(launcher.stdin.as_mut().unwrap(), "go").unwrap();
        let mut lines = BufReader::new(launcher.stdout.take().unwrap()).lines();
        let (tied, survivor): (u32, u32) = loop {
            let l = lines.next().expect("launcher exited before reporting").unwrap();
            if let Some(p) = l.trim().strip_prefix("PIDS ") {
                let mut it = p.split_whitespace().map(|x| x.parse().unwrap());
                break (it.next().unwrap(), it.next().unwrap());
            }
        };
        assert!(pid_alive(tied) && pid_alive(survivor));
        kill(launcher.id());
        launcher.wait().unwrap();
        assert!(wait_until(10, || !pid_alive(tied)), "the tied helper {tied} outlived its launcher");
        std::thread::sleep(Duration::from_millis(1500));
        let lived = pid_alive(survivor);
        kill(survivor);
        assert!(lived, "the session {survivor} died with the launcher's job");
    }

    #[test]
    fn pid_alive_is_false_for_a_pid_that_does_not_exist() {
        assert!(!pid_alive(u32::MAX - 1));
    }
}
