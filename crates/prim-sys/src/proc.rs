//! Child-process lifetime: the browser model. One process, the **session**, is the app
//! root. Every other Prim process (room daemon, voice, `prim watch`'s mpv, window helpers)
//! is its child and dies with it, however it dies. The only process that outlives its
//! parent is the session itself, which a front end starts with [`survive_parent`].
//!
//! * [`spawn_tied`] starts a child that cannot outlive this process.
//!   Linux: parent-death signal, armed between `fork` and `exec` (it fires when the forking
//!   *thread* exits, so tie from a thread that lives as long as the process).
//!   Windows: the process owns one kill-on-close Job Object, and the child is *created
//!   inside it* (`PROC_THREAD_ATTRIBUTE_JOB_LIST` in a `STARTUPINFOEX`). There is no
//!   suspended state and no assign step, so there is no moment at which a dying parent
//!   leaves a child behind. Closing the last handle to the job (the process exiting or
//!   crashing) terminates everything in it.
//! * [`die_with`] ties a process to one it did not start (a helper the window starts for
//!   the session's lifetime): it runs a callback when that process is gone.
//! * [`survive_parent`], [`detach`] and [`own_group`] adjust a plain `Command`.
//! * [`terminate`], [`kill`], [`pid_alive`] act on a pid.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::process::Command;

pub use imp::{Child, ExitStatus};

/// Run `cmd` detached from the launcher's session/console so nothing that happens to the
/// launcher (terminal closed, scope stopped) reaches it.
pub fn detach(cmd: &mut Command) {
    imp::detach(cmd)
}

/// Put `cmd` in its own process group (no group signal from the launcher's terminal reaches it).
pub fn own_group(cmd: &mut Command) {
    imp::own_group(cmd)
}

/// Start `cmd` so that it keeps running after this process ends: the session a front end
/// launches. On Windows a launcher is never inside the job its tied children are in, so
/// there is nothing to break away from.
pub fn survive_parent(cmd: &mut Command) {
    imp::survive_parent(cmd)
}

/// Where a tied child's standard streams go.
#[derive(Debug)]
pub enum Io {
    Null,
    Inherit,
    /// An open file (a log), written by the child.
    File(File),
    /// A pipe whose read end is returned in [`Child::stdout`]. Stdout only.
    Pipe,
    /// A pipe the child reads as its stdin; the write end is returned in [`Child::stdin`]. Stdin
    /// only. Where a platform cannot do it (Windows) the child's stdin is null: the reader sees
    /// end of file.
    PipeIn,
}

/// A child to start with [`spawn_tied`]. Not a `Command`: on Windows the process is made by
/// `CreateProcessW` with a job list, which `Command` cannot express, so the pieces a caller
/// may set are spelled out here.
#[derive(Debug)]
pub struct Spawn {
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: Option<PathBuf>,
    stdin: Io,
    stdout: Io,
    stderr: Io,
    soft: bool,
    new_session: bool,
}

impl Spawn {
    pub fn new(program: impl Into<OsString>) -> Self {
        Spawn {
            program: program.into(),
            args: vec![],
            env: vec![],
            cwd: None,
            stdin: Io::Null,
            stdout: Io::Null,
            stderr: Io::Null,
            soft: false,
            new_session: false,
        }
    }
    pub fn arg(mut self, a: impl Into<OsString>) -> Self {
        self.args.push(a.into());
        self
    }
    pub fn args<I, S>(mut self, a: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(a.into_iter().map(Into::into));
        self
    }
    pub fn env(mut self, k: impl Into<OsString>, v: impl Into<OsString>) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }
    pub fn current_dir(mut self, d: impl Into<PathBuf>) -> Self {
        self.cwd = Some(d.into());
        self
    }
    pub fn stdin(mut self, io: Io) -> Self {
        self.stdin = io;
        self
    }
    pub fn stdout(mut self, io: Io) -> Self {
        self.stdout = io;
        self
    }
    pub fn stderr(mut self, io: Io) -> Self {
        self.stderr = io;
        self
    }
    /// Linux: ask the child to stop (`SIGTERM`) when this process dies, so it can leave
    /// cleanly; the default is `SIGKILL`. Windows has only the hard form.
    pub fn soft(mut self) -> Self {
        self.soft = true;
        self
    }
    /// Give the child its own session (Linux `setsid`), so nothing that happens to this
    /// process's terminal reaches it. Windows children always get their own process group.
    pub fn new_session(mut self) -> Self {
        self.new_session = true;
        self
    }
}

/// Start `s` so that it dies with this process. See the module docs for the mechanism. On
/// Windows the error says so when the job cannot be made; the child is never started
/// outside it.
pub fn spawn_tied(s: Spawn) -> io::Result<Child> {
    imp::spawn_tied(s)
}

/// Test hook: when `PRIM_SYS_TEST_ABORT_AFTER_CREATE` is set, the process reports the new
/// child's pid and dies on the spot, between "the child exists" and "spawn returns". A
/// child that is only assigned to its job (or armed) afterwards would survive this.
#[cfg(test)]
fn test_abort_after_create(pid: u32) {
    if std::env::var_os("PRIM_SYS_TEST_ABORT_AFTER_CREATE").is_some() {
        println!("\nCHILD {pid}");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        std::process::abort();
    }
}

/// Run `on_gone` on a helper thread once the process `pid` has ended, provided it is the
/// process with start token `expect` (see [`start_token`]), checked against the very handle or
/// `/proc` entry that is then watched. A pid that names some other process, or none, fires
/// `on_gone` at once. There is deliberately no pid-only form: a pid alone cannot tell a reused
/// pid from the process it named. Ties a process to one that is not its parent (`prim watch` is
/// started by the window but lives exactly as long as the session).
pub fn die_with_exact(pid: u32, expect: &str, on_gone: impl FnOnce() + Send + 'static) {
    imp::die_with(pid, Some(expect.to_string()), Box::new(on_gone))
}

/// A string that, together with the pid, names one process for its whole life: its start
/// time. `None` if there is no such process (or it is already a zombie).
pub fn start_token(pid: u32) -> Option<String> {
    imp::start_token(pid)
}

/// [`start_token`] of this process; `None` if it cannot be read.
pub fn own_start_token() -> Option<String> {
    imp::start_token(std::process::id())
}

/// The environment variable that carries the session's pid to a helper the window starts.
pub const DIE_WITH_ENV: &str = "PRIM_DIE_WITH_PID";

/// Carries the session's [`start_token`], taken from the session itself, so the helper can
/// tell that the pid still names the same process.
pub const DIE_WITH_START_ENV: &str = "PRIM_DIE_WITH_START";

/// If [`DIE_WITH_ENV`] names a process, run `on_gone` once it has ended. Returns whether
/// this process is tied to one. A helper calls this at start; the window sets the variable.
/// Fails closed: the pid without a start token (missing or empty) cannot be pinned to one
/// process, so `on_gone` runs at once.
pub fn die_with_session(on_gone: impl FnOnce() + Send + 'static) -> bool {
    match std::env::var(DIE_WITH_ENV).ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        Some(pid) => {
            match std::env::var(DIE_WITH_START_ENV) {
                Ok(start) if !start.is_empty() => die_with_exact(pid, &start, on_gone),
                _ => on_gone(),
            }
            true
        }
        None => false,
    }
}

/// An OS handle on one specific process (a pidfd on Linux, a process handle on Windows),
/// taken from its pid. It names the process, not the number, so a recycled pid is never
/// mistaken for it: [`Hold::kill`] ends exactly the process the handle was opened on, and does
/// nothing if that process has already gone. `None` from [`Hold::open`] means no such process.
pub struct Hold(imp::HoldRaw);

impl Hold {
    pub fn open(pid: u32) -> Option<Hold> {
        imp::hold_open(pid).map(Hold)
    }
    pub fn kill(&self) {
        imp::hold_kill(&self.0)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        imp::hold_close(&self.0)
    }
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
    use std::os::fd::OwnedFd;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    pub use std::process::ExitStatus;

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

    /// A child started with [`spawn_tied`].
    pub struct Child {
        inner: std::process::Child,
        /// The read end of the child's stdout when it was started with [`Io::Pipe`].
        pub stdout: Option<File>,
        /// The write end of the child's stdin when it was started with [`Io::PipeIn`].
        pub stdin: Option<File>,
    }

    impl Child {
        pub fn id(&self) -> u32 {
            self.inner.id()
        }
        pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.inner.try_wait()
        }
        pub fn wait(&mut self) -> io::Result<ExitStatus> {
            self.inner.wait()
        }
        pub fn kill(&mut self) -> io::Result<()> {
            self.inner.kill()
        }
    }

    fn stdio(io: Io) -> Stdio {
        match io {
            Io::Null => Stdio::null(),
            Io::Inherit => Stdio::inherit(),
            Io::File(f) => Stdio::from(f),
            Io::Pipe | Io::PipeIn => Stdio::piped(),
        }
    }

    pub fn spawn_tied(s: Spawn) -> io::Result<Child> {
        let mut c = Command::new(&s.program);
        c.args(&s.args);
        for (k, v) in &s.env {
            c.env(k, v);
        }
        if let Some(d) = &s.cwd {
            c.current_dir(d);
        }
        let want_pipe = matches!(s.stdout, Io::Pipe);
        let want_stdin = matches!(s.stdin, Io::PipeIn);
        c.stdin(stdio(s.stdin)).stdout(stdio(s.stdout)).stderr(stdio(s.stderr));
        if s.new_session {
            detach(&mut c);
        }
        // SAFETY: getpid is async-signal-safe.
        let parent = unsafe { libc::getpid() };
        let sig = if s.soft { libc::SIGTERM } else { libc::SIGKILL };
        // SAFETY: only async-signal-safe calls (prctl, getppid, _exit) between fork and exec.
        // A test can make the arming fail (a policy that refuses the call) with this variable.
        let force_fail = cfg!(test) && s.env.iter().any(|(k, _)| k == "PRIM_SYS_TEST_FAIL_PDEATHSIG");
        unsafe {
            c.pre_exec(move || {
                if !cfg!(feature = "mutant-no-pdeathsig") {
                    // If the signal cannot be armed the child must not run at all: it would
                    // outlive the session. A failed `pre_exec` makes the spawn fail before exec.
                    let r = if force_fail { -1 } else { libc::prctl(libc::PR_SET_PDEATHSIG, sig as libc::c_ulong) };
                    if r != 0 && !cfg!(feature = "mutant-ignore-pdeathsig-error") {
                        return Err(io::Error::from_raw_os_error(libc::EPERM));
                    }
                }
                // The parent may have died before the signal was armed.
                if !cfg!(feature = "mutant-no-pdeathsig") && libc::getppid() != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        let mut inner = c.spawn()?;
        #[cfg(test)]
        super::test_abort_after_create(inner.id());
        let stdout = if want_pipe { inner.stdout.take().map(|o| File::from(OwnedFd::from(o))) } else { None };
        let stdin = if want_stdin { inner.stdin.take().map(|o| File::from(OwnedFd::from(o))) } else { None };
        Ok(Child { inner, stdout, stdin })
    }

    /// `(state, start time)` from `/proc`: the start time tells a reused pid from the original.
    fn identity(pid: u32) -> Option<(char, String)> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = s.rsplit(')').next()?.trim();
        let mut it = rest.split_whitespace();
        let state = it.next()?.chars().next()?;
        // starttime is field 22; the state was field 3, so it is the 19th after it.
        let start = it.nth(18)?.to_string();
        Some((state, start))
    }

    pub fn start_token(pid: u32) -> Option<String> {
        identity(pid).filter(|(st, _)| *st != 'Z' && *st != 'X').map(|(_, t)| t)
    }

    pub fn die_with(pid: u32, expect: Option<String>, on_gone: Box<dyn FnOnce() + Send>) {
        let pinned = start_token(pid);
        // Not the process the caller meant (or none): it is gone as far as we are concerned.
        let pinned = match (&expect, pinned) {
            (Some(want), Some(got)) if *want == got => Some(got),
            (Some(_), _) => None,
            (None, p) => p,
        };
        std::thread::Builder::new()
            .name("die-with".into())
            .spawn(move || {
                if let Some(start) = pinned {
                    loop {
                        match identity(pid) {
                            Some((st, t)) if t == start && st != 'Z' && st != 'X' => {}
                            _ => break,
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
                on_gone();
            })
            .expect("spawn the die-with thread");
    }

    pub fn terminate(pid: u32) {
        // SAFETY: plain signal to a pid the caller started.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    }

    pub fn kill(pid: u32) {
        // SAFETY: as above.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }

    pub struct HoldRaw(i32);

    pub fn hold_open(pid: u32) -> Option<HoldRaw> {
        // SAFETY: pidfd_open with a pid and no flags: a new fd or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::c_long, 0 as libc::c_long) };
        (fd >= 0).then_some(HoldRaw(fd as i32))
    }

    pub fn hold_kill(h: &HoldRaw) {
        // SAFETY: signals the process the pidfd names (ESRCH once it is gone); no pid is involved.
        unsafe { libc::syscall(libc::SYS_pidfd_send_signal, h.0 as libc::c_long, libc::SIGKILL as libc::c_long, 0 as libc::c_long, 0 as libc::c_long) };
    }

    pub fn hold_close(h: &HoldRaw) {
        // SAFETY: closes the fd `hold_open` returned, once (from `Hold::drop`).
        unsafe { libc::close(h.0) };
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
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::os::windows::process::CommandExt;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{
        CloseHandle, DuplicateHandle, SetHandleInformation, DUPLICATE_SAME_ACCESS, HANDLE, HANDLE_FLAG_INHERIT,
        FILETIME, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Console::GetStdHandle;
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
        GetProcessTimes, InitializeProcThreadAttributeList, OpenProcess, TerminateProcess, UpdateProcThreadAttribute,
        WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
        EXTENDED_STARTUPINFO_PRESENT, INFINITE, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, STARTF_USESTDHANDLES,
        STARTUPINFOEXW,
    };

    const STILL_ACTIVE: u32 = 259;
    const FLAGS: u32 = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;

    pub fn detach(cmd: &mut Command) {
        cmd.creation_flags(FLAGS);
    }

    pub fn own_group(cmd: &mut Command) {
        cmd.creation_flags(FLAGS);
    }

    pub fn survive_parent(cmd: &mut Command) {
        cmd.creation_flags(FLAGS);
    }

    // ---- exit status -----------------------------------------------------------------------

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ExitStatus(u32);

    impl ExitStatus {
        pub fn success(&self) -> bool {
            self.0 == 0
        }
        pub fn code(&self) -> Option<i32> {
            Some(self.0 as i32)
        }
    }

    impl std::fmt::Display for ExitStatus {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "exit code: {}", self.0)
        }
    }

    // ---- handles ---------------------------------------------------------------------------

    struct Owned(HANDLE);
    // SAFETY: a kernel handle is usable from any thread.
    unsafe impl Send for Owned {}
    unsafe impl Sync for Owned {}
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: we own the handle.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn last() -> io::Error {
        io::Error::last_os_error()
    }

    // ---- the job ---------------------------------------------------------------------------

    /// A kill-on-close Job Object. Closing the last handle to it terminates every process
    /// in it, including one whose parent crashed. Outside tests only the process-wide job
    /// below is used.
    pub struct Job(Owned);

    impl Job {
        pub fn new() -> io::Result<Job> {
            // SAFETY: plain Win32 calls with valid arguments; the info struct is zeroed POD.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return Err(last());
                }
                let h = Owned(h);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    h.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    return Err(last());
                }
                Ok(Job(h))
            }
        }

        pub(crate) fn raw(&self) -> HANDLE {
            (self.0).0
        }
    }

    /// The process-wide job. Never closed: it closes when the process ends, which kills
    /// everything in it. This process itself never joins it.
    pub(crate) fn app_job() -> io::Result<&'static Job> {
        static JOB: OnceLock<Result<Job, i32>> = OnceLock::new();
        match JOB.get_or_init(|| Job::new().map_err(|e| e.raw_os_error().unwrap_or(-1))) {
            Ok(j) => Ok(j),
            Err(code) => {
                let e = io::Error::from_raw_os_error(*code);
                Err(io::Error::new(e.kind(), format!("cannot create the Job Object that supervises helpers: {e}")))
            }
        }
    }

    // ---- process creation ------------------------------------------------------------------

    /// One argument as the MSVC runtime (and `CommandLineToArgvW`) reads it back.
    fn push_arg(out: &mut Vec<u16>, arg: &std::ffi::OsStr, force_quote: bool) {
        let w: Vec<u16> = arg.encode_wide().collect();
        let quote = force_quote || w.is_empty() || w.iter().any(|&c| c == b' ' as u16 || c == b'\t' as u16 || c == b'"' as u16);
        if !quote {
            out.extend(w);
            return;
        }
        let bs = |out: &mut Vec<u16>, n: usize| out.extend(std::iter::repeat(b'\\' as u16).take(n));
        out.push(b'"' as u16);
        let mut pending = 0usize;
        for c in w {
            if c == b'\\' as u16 {
                pending += 1;
                continue;
            }
            if c == b'"' as u16 {
                // Double the backslashes before a quote, then escape the quote itself.
                bs(out, pending * 2 + 1);
            } else {
                bs(out, pending);
            }
            pending = 0;
            out.push(c);
        }
        // Backslashes before the closing quote must not escape it.
        bs(out, pending * 2);
        out.push(b'"' as u16);
    }

    pub(crate) fn command_line(program: &std::ffi::OsStr, args: &[OsString]) -> Vec<u16> {
        let mut v = Vec::new();
        push_arg(&mut v, program, true);
        for a in args {
            v.push(b' ' as u16);
            push_arg(&mut v, a, false);
        }
        v.push(0);
        v
    }

    fn environment_block(extra: &[(OsString, OsString)]) -> Vec<u16> {
        let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        for (k, v) in extra {
            vars.retain(|(ek, _)| !ek.to_string_lossy().eq_ignore_ascii_case(&k.to_string_lossy()));
            vars.push((k.clone(), v.clone()));
        }
        vars.sort_by_key(|(k, _)| k.to_string_lossy().to_uppercase());
        let mut b = Vec::new();
        for (k, v) in vars {
            b.extend(k.encode_wide());
            b.push(b'=' as u16);
            b.extend(v.encode_wide());
            b.push(0);
        }
        b.push(0);
        b
    }

    fn inheritable_sa() -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: 1,
        }
    }

    fn nul() -> io::Result<Owned> {
        let name: Vec<u16> = "NUL\0".encode_utf16().collect();
        let sa = inheritable_sa();
        // SAFETY: valid NUL-terminated name and attributes.
        let h = unsafe {
            CreateFileW(name.as_ptr(), 0xC000_0000, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, std::ptr::null_mut())
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(last());
        }
        Ok(Owned(h))
    }

    /// An inheritable duplicate of `h` (the original keeps its flags).
    fn dup_inheritable(h: HANDLE) -> io::Result<Owned> {
        let mut out: HANDLE = std::ptr::null_mut();
        // SAFETY: both process handles are the current-process pseudo handle; `h` is valid.
        let ok = unsafe { DuplicateHandle(GetCurrentProcess(), h, GetCurrentProcess(), &mut out, 0, 1, DUPLICATE_SAME_ACCESS) };
        if ok == 0 {
            return Err(last());
        }
        Ok(Owned(out))
    }

    /// The handle for one standard stream. A pipe's read end we keep goes to `read_end`.
    fn stream(io: Io, std_id: u32, nul_h: &mut Option<Owned>, read_end: &mut Option<File>) -> io::Result<Owned> {
        let null = |nul_h: &mut Option<Owned>| -> io::Result<Owned> {
            if nul_h.is_none() {
                *nul_h = Some(nul()?);
            }
            dup_inheritable(nul_h.as_ref().unwrap().0)
        };
        match io {
            Io::Null => null(nul_h),
            Io::Inherit => {
                // SAFETY: plain query.
                let h = unsafe { GetStdHandle(std_id) };
                if h.is_null() || h == INVALID_HANDLE_VALUE {
                    null(nul_h)
                } else {
                    dup_inheritable(h)
                }
            }
            Io::File(f) => dup_inheritable(f.as_raw_handle() as HANDLE),
            Io::PipeIn => null(nul_h),
            Io::Pipe => {
                let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
                let sa = inheritable_sa();
                // SAFETY: valid out pointers and attributes.
                if unsafe { CreatePipe(&mut r, &mut w, &sa, 0) } == 0 {
                    return Err(last());
                }
                // The end we keep must not leak into the child.
                // SAFETY: `r` is a handle we own.
                unsafe { SetHandleInformation(r, HANDLE_FLAG_INHERIT, 0) };
                // SAFETY: a fresh handle we own, moved into a File.
                *read_end = Some(unsafe { File::from_raw_handle(r as _) });
                Ok(Owned(w))
            }
        }
    }

    pub struct Child {
        process: Owned,
        pid: u32,
        /// The read end of the child's stdout when it was started with [`Io::Pipe`].
        pub stdout: Option<File>,
        /// Always `None` here: [`Io::PipeIn`] is a null stdin on this platform.
        pub stdin: Option<File>,
    }

    impl Child {
        pub fn id(&self) -> u32 {
            self.pid
        }
        pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            // SAFETY: a valid process handle we own.
            let w = unsafe { WaitForSingleObject(self.process.0, 0) };
            if w == WAIT_OBJECT_0 {
                self.exit_code().map(Some)
            } else {
                Ok(None)
            }
        }
        pub fn wait(&mut self) -> io::Result<ExitStatus> {
            // SAFETY: as above.
            unsafe { WaitForSingleObject(self.process.0, INFINITE) };
            self.exit_code()
        }
        pub fn kill(&mut self) -> io::Result<()> {
            // SAFETY: as above.
            if unsafe { TerminateProcess(self.process.0, 1) } == 0 {
                let e = last();
                // Already gone is not a failure.
                if self.try_wait()?.is_some() {
                    return Ok(());
                }
                return Err(e);
            }
            Ok(())
        }
        fn exit_code(&self) -> io::Result<ExitStatus> {
            let mut code = 0u32;
            // SAFETY: a valid handle and out pointer.
            if unsafe { GetExitCodeProcess(self.process.0, &mut code) } == 0 {
                return Err(last());
            }
            Ok(ExitStatus(code))
        }
    }

    pub fn spawn_tied(s: Spawn) -> io::Result<Child> {
        spawn_with(Some(app_job()?), s)
    }

    /// Create the child inside `job`. Nothing runs between "the process exists" and "it is
    /// in the job": the kernel puts it there as part of creating it.
    #[cfg(test)]
    pub(crate) fn spawn_in(job: &Job, s: Spawn) -> io::Result<Child> {
        spawn_with(Some(job), s)
    }

    /// `job: None` exists only for the `mutant-no-job` test build, which proves the tests
    /// notice a child that is not in the job.
    fn spawn_with(job: Option<&Job>, s: Spawn) -> io::Result<Child> {
        // The mutant creates every child outside the job: no JOB_LIST attribute at all.
        let job = if cfg!(feature = "mutant-no-job") { None } else { job };
        let mut nul_h = None;
        let mut read_end = None;
        let sin = stream(s.stdin, STD_INPUT_HANDLE, &mut nul_h, &mut read_end)?;
        let sout = stream(s.stdout, STD_OUTPUT_HANDLE, &mut nul_h, &mut read_end)?;
        let serr = stream(s.stderr, STD_ERROR_HANDLE, &mut nul_h, &mut read_end)?;
        let mut cmdline = command_line(&s.program, &s.args);
        let env = if s.env.is_empty() { None } else { Some(environment_block(&s.env)) };
        let cwd: Option<Vec<u16>> = s.cwd.as_ref().map(|d| d.as_os_str().encode_wide().chain(Some(0)).collect());

        let mut listed: Vec<HANDLE> = vec![sin.0, sout.0, serr.0];
        listed.sort_by_key(|h| *h as usize);
        listed.dedup();

        // The attribute list holds the job and the handles the child may inherit (only its
        // three standard streams, so nothing else of ours leaks into it).
        let count: u32 = if job.is_some() { 2 } else { 1 };
        let mut size = 0usize;
        // SAFETY: the sizing call is expected to fail and report the needed size.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };
        let mut buf = vec![0u64; size.div_ceil(8).max(1)];
        let list = buf.as_mut_ptr() as *mut c_void;
        // SAFETY: `list` has the size the sizing call asked for.
        if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
            return Err(last());
        }
        let job_h: HANDLE = job.map_or(std::ptr::null_mut(), |j| j.raw());
        // SAFETY: `job_h` and `listed` outlive the CreateProcessW call below.
        let upd = unsafe {
            let a = if job.is_some() {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                    &job_h as *const HANDLE as *const c_void,
                    std::mem::size_of::<HANDLE>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            } else {
                1
            };
            let b = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                listed.as_ptr() as *const c_void,
                listed.len() * std::mem::size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if a == 0 || b == 0 {
                Err(last())
            } else {
                Ok(())
            }
        };
        if let Err(e) = upd {
            // SAFETY: initialised above.
            unsafe { DeleteProcThreadAttributeList(list) };
            return Err(e);
        }

        // SAFETY: zeroed POD with its size and flags set as the API requires.
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = sin.0;
        si.StartupInfo.hStdOutput = sout.0;
        si.StartupInfo.hStdError = serr.0;
        si.lpAttributeList = list;
        // SAFETY: zeroed POD output.
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: every pointer is valid for the call; the command line is mutable as required.
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | FLAGS,
                env.as_ref().map_or(std::ptr::null(), |e| e.as_ptr() as *const c_void),
                cwd.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        let err = if ok == 0 { Some(last()) } else { None };
        // SAFETY: initialised above.
        unsafe { DeleteProcThreadAttributeList(list) };
        if let Some(e) = err {
            return Err(io::Error::new(e.kind(), format!("could not start {}: {e}", s.program.to_string_lossy())));
        }
        drop(Owned(pi.hThread));
        #[cfg(test)]
        super::test_abort_after_create(pi.dwProcessId);
        Ok(Child { process: Owned(pi.hProcess), pid: pi.dwProcessId, stdout: read_end, stdin: None })
    }

    // ---- die_with --------------------------------------------------------------------------

    fn creation_token(h: HANDLE) -> Option<String> {
        let mut c: FILETIME = unsafe { std::mem::zeroed() };
        let (mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME) = unsafe { std::mem::zeroed() };
        // SAFETY: a valid process handle and valid out pointers.
        if unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) } == 0 {
            return None;
        }
        Some(format!("{}", ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64))
    }

    pub fn start_token(pid: u32) -> Option<String> {
        // SAFETY: open, read, close.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return None;
            }
            let h = Owned(h);
            if WaitForSingleObject(h.0, 0) != WAIT_TIMEOUT {
                return None;
            }
            creation_token(h.0)
        }
    }

    pub fn die_with(pid: u32, expect: Option<String>, on_gone: Box<dyn FnOnce() + Send>) {
        // Opening the process pins its identity: a reused pid is a different object.
        // SAFETY: plain open.
        let mut h = unsafe { OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        // The expected start time is checked on the handle we then wait on.
        if let Some(want) = &expect {
            if h.is_null() || creation_token(h).as_deref() != Some(want.as_str()) {
                if !h.is_null() {
                    // SAFETY: our own handle.
                    unsafe { CloseHandle(h) };
                }
                h = std::ptr::null_mut();
            }
        }
        let owned = Owned(h);
        std::thread::Builder::new()
            .name("die-with".into())
            .spawn(move || {
                let owned = owned;
                if !owned.0.is_null() {
                    // SAFETY: a valid handle we own.
                    unsafe { WaitForSingleObject(owned.0, INFINITE) };
                }
                on_gone();
            })
            .expect("spawn the die-with thread");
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

    pub struct HoldRaw(HANDLE);
    // SAFETY: a process handle may be used from any thread.
    unsafe impl Send for HoldRaw {}
    unsafe impl Sync for HoldRaw {}

    pub fn hold_open(pid: u32) -> Option<HoldRaw> {
        // SAFETY: open by pid; null means no such process.
        let h = unsafe { OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid) };
        (!h.is_null()).then_some(HoldRaw(h))
    }

    pub fn hold_kill(h: &HoldRaw) {
        // SAFETY: a handle we own; terminate only if the process has not exited.
        unsafe {
            if WaitForSingleObject(h.0, 0) == WAIT_TIMEOUT {
                TerminateProcess(h.0, 1);
            }
        }
    }

    pub fn hold_close(h: &HoldRaw) {
        // SAFETY: closes the handle `hold_open` returned, once (from `Hold::drop`).
        unsafe { CloseHandle(h.0) };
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// The tests re-run this test binary as a helper. `PRIM_SYS_ROLE` picks what it does;
    /// without it `helper_main` is an ordinary no-op test.
    const ROLE: &str = "PRIM_SYS_ROLE";

    fn me_args() -> [&'static str; 4] {
        ["--exact", "proc::tests::helper_main", "--nocapture", "--test-threads=1"]
    }

    fn me(role: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(me_args()).env(ROLE, role);
        c
    }

    fn tied(role: &str) -> Spawn {
        Spawn::new(std::env::current_exe().unwrap()).args(me_args()).env(ROLE, role)
    }

    fn say(line: &str) {
        // libtest leaves its "test ... " prefix on the line: start ours fresh.
        println!("\n{line}");
        std::io::stdout().flush().unwrap();
    }

    #[test]
    fn helper_main() {
        match std::env::var(ROLE).as_deref() {
            Ok("sleeper") => std::thread::sleep(Duration::from_secs(120)),
            Ok("hello") => {
                say("HELLO");
                std::thread::sleep(Duration::from_millis(200));
            }
            Ok("envvar") => say(&format!("VALUE {}", std::env::var("PRIM_SYS_VAL").unwrap_or_default())),
            Ok("args") => say(&format!("ARGS {:?}", std::env::args().skip(5).collect::<Vec<_>>())),
            Ok("middle") => {
                // Spawn a tied sleeper, report its pid, then wait to be killed.
                let child = spawn_tied(tied("sleeper")).unwrap();
                say(&format!("CHILD {}", child.id()));
                std::thread::sleep(Duration::from_secs(120));
            }
            Ok("between") => {
                // Dies inside spawn_tied, after the child exists and before spawn returns.
                std::env::set_var("PRIM_SYS_TEST_ABORT_AFTER_CREATE", "1");
                let _ = spawn_tied(tied("sleeper"));
            }
            #[cfg(windows)]
            Ok("jobprobe") => {
                // The first thing this process does: ask for the limits of the job it is
                // directly in (a null job means "my own"). Only the job `spawn_tied` makes
                // has the kill-on-close limit.
                use windows_sys::Win32::System::JobObjects::{
                    JobObjectExtendedLimitInformation, QueryInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                };
                // SAFETY: zeroed POD out buffer of the declared size.
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
                let ok = unsafe {
                    QueryInformationJobObject(
                        std::ptr::null_mut(),
                        JobObjectExtendedLimitInformation,
                        &mut info as *mut _ as *mut _,
                        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                        std::ptr::null_mut(),
                    )
                };
                let kill = ok != 0 && info.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0;
                // Also: is the process that started us in that same job? A job the harness
                // put both of us in (a shell session's, say) has the limit too, but it also
                // holds the parent; the job `spawn_tied` makes holds only what it started.
                use windows_sys::Win32::System::JobObjects::JobObjectBasicProcessIdList;
                let parent: usize = std::env::var("PRIM_TEST_PARENT").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                let mut buf = [0usize; 258];
                let ok = unsafe {
                    QueryInformationJobObject(
                        std::ptr::null_mut(),
                        JobObjectBasicProcessIdList,
                        buf.as_mut_ptr() as *mut _,
                        std::mem::size_of_val(&buf) as u32,
                        std::ptr::null_mut(),
                    )
                };
                // Header: two u32 counts (assigned, listed), then the ids as usize.
                let listed = (buf[0] >> 32) as usize;
                let parent_in = ok == 0 || buf[1..1 + listed.min(256)].contains(&parent);
                say(&format!("KILLONCLOSE {kill} PARENTIN {parent_in}"));
            }
            Ok("burst") => {
                // Spawn and die in the same breath: the window in which an untied child
                // would be left behind.
                let child = spawn_tied(tied("sleeper")).unwrap();
                say(&format!("CHILD {}", child.id()));
                std::process::abort();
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
            std::thread::sleep(Duration::from_millis(25));
        }
        f()
    }

    /// A process a test started: killed and reaped when the guard goes, even if an
    /// assertion unwinds first. Created at the moment the process starts.
    struct Reap(Option<std::process::Child>);
    impl Reap {
        fn new(c: std::process::Child) -> Self {
            Reap(Some(c))
        }
        fn id(&self) -> u32 {
            self.0.as_ref().unwrap().id()
        }
        fn kill(&mut self) {
            let _ = self.0.as_mut().unwrap().kill();
        }
        fn wait(&mut self) {
            let _ = self.0.as_mut().unwrap().wait();
        }
    }
    impl Drop for Reap {
        fn drop(&mut self) {
            if let Some(c) = &mut self.0 {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// A child this test owns: still unreaped while the guard lives, so its pid cannot be
    /// recycled. Killed and waited on drop unless it was already waited (then nothing is done).
    struct Tied(Child);
    impl std::ops::Deref for Tied {
        type Target = Child;
        fn deref(&self) -> &Child {
            &self.0
        }
    }
    impl std::ops::DerefMut for Tied {
        fn deref_mut(&mut self) -> &mut Child {
            &mut self.0
        }
    }
    impl Drop for Tied {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    /// Kills, on drop, the process a [`Hold`] names (if it still runs): for processes a test
    /// knows only by pid. Taken the moment the pid is reported.
    struct Held(Option<Hold>);
    impl Held {
        fn open(pid: u32) -> Held {
            Held(Hold::open(pid))
        }
    }
    impl Drop for Held {
        fn drop(&mut self) {
            if let Some(h) = &self.0 {
                h.kill();
            }
        }
    }

    /// Run `role` as a plain child with piped stdout and return it with the pid on its
    /// `CHILD` line. For a role that stays alive after reporting (so the pid is pinned while
    /// the handle is taken), both are guarded from the moment they exist.
    fn run_reporting(role: &str) -> (Reap, u32, Held) {
        let (p, pid) = run_reporting_unheld(role);
        (p, pid, Held::open(pid))
    }

    /// Like [`run_reporting`] for roles that die right after reporting (`burst`, `between`),
    /// where the tie itself is under test: the reported child can be gone, and its pid reused,
    /// before any handle opens, so no handle is taken and the caller must not kill by pid.
    /// A child the tie failed to end sleeps for a bounded time and then exits on its own.
    fn run_reporting_unheld(role: &str) -> (Reap, u32) {
        let mut c = me(role);
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        detach(&mut c);
        let mut p = Reap::new(c.spawn().unwrap());
        let mut lines = BufReader::new(p.0.as_mut().unwrap().stdout.take().unwrap()).lines();
        let pid: u32 = loop {
            let l = lines.next().expect("helper exited before reporting").unwrap();
            if let Some(v) = l.trim().strip_prefix("CHILD ") {
                break v.trim().parse().unwrap();
            }
        };
        (p, pid)
    }

    #[test]
    fn terminate_stops_a_child_and_pid_alive_notices() {
        let mut child = Tied(spawn_tied(tied("sleeper")).unwrap());
        let pid = child.id();
        assert!(pid_alive(pid));
        terminate(pid);
        child.wait().unwrap();
        assert!(wait_until(5, || !pid_alive(pid)));
    }

    #[test]
    fn try_wait_and_kill_report_a_running_then_a_dead_child() {
        let mut child = Tied(spawn_tied(tied("sleeper")).unwrap());
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        let st = child.wait().unwrap();
        assert!(!st.success());
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn a_tied_child_dies_when_its_parent_is_killed_hard() {
        let (mut middle, pid, _g) = run_reporting("middle");
        assert!(pid_alive(pid), "the tied child must be running while its parent lives");
        middle.kill();
        middle.wait();
        assert!(wait_until(10, || !pid_alive(pid)), "tied child {pid} outlived its parent");
    }

    /// The parent dies immediately after the child exists. Repeated, because the defect
    /// this guards (a child that exists outside its supervisor's control for a moment) is a
    /// race, not a certainty.
    #[test]
    fn a_child_never_outlives_a_parent_that_dies_right_after_spawning_it() {
        let mut survivors = vec![];
        for _ in 0..25 {
            let (mut p, pid) = run_reporting_unheld("burst");
            p.wait();
            if !wait_until(10, || !pid_alive(pid)) {
                survivors.push(pid);
            }
        }
        assert!(survivors.is_empty(), "children outlived a parent that died right after spawning: {survivors:?}");
    }

    /// A `Hold` ends exactly the process it was opened on, and has nothing to open once that
    /// process is gone and reaped.
    #[test]
    fn a_hold_kills_its_process_and_cannot_be_opened_on_a_reaped_one() {
        let mut child = Reap::new(me("sleeper").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let pid = child.id();
        let hold = Hold::open(pid).expect("a running process can be held");
        hold.kill();
        child.wait();
        assert!(wait_until(10, || !pid_alive(pid)), "the held process did not die");
        // Killing again, after it was reaped, is a no-op rather than an error or a stray signal.
        hold.kill();
        drop(hold);
    }

    /// If the death signal cannot be armed the child must never run: the spawn fails.
    #[cfg(unix)]
    #[test]
    fn a_spawn_fails_closed_when_the_death_signal_cannot_be_armed() {
        let s = Spawn::new("sleep").args(["30"]).env("PRIM_SYS_TEST_FAIL_PDEATHSIG", "1");
        match spawn_tied(s) {
            Err(_) => {}
            Ok(mut c) => {
                let _ = c.kill();
                let _ = c.wait();
                panic!("a child was started although PR_SET_PDEATHSIG could not be armed");
            }
        }
    }

    /// The parent is gone in the instant between "the child exists" and "spawn returns"
    /// (the abort is inside `spawn_tied`). The child must still die: it is already inside
    /// the job / armed when it exists, with nothing left to do afterwards.
    #[test]
    fn a_child_does_not_survive_a_parent_that_dies_inside_spawn() {
        let mut survivors = vec![];
        for _ in 0..15 {
            let (mut p, pid) = run_reporting_unheld("between");
            p.wait();
            if !wait_until(10, || !pid_alive(pid)) {
                survivors.push(pid);
            }
        }
        assert!(survivors.is_empty(), "children outlived a parent that died inside spawn: {survivors:?}");
    }

    #[test]
    fn stdout_pipe_env_and_arguments_reach_the_child() {
        let mut c = spawn_tied(tied("hello").stdout(Io::Pipe)).unwrap();
        let mut s = String::new();
        c.stdout.take().unwrap().read_to_string(&mut s).unwrap();
        assert!(s.contains("HELLO"), "{s:?}");
        c.wait().unwrap();

        let mut c = spawn_tied(tied("envvar").env("PRIM_SYS_VAL", "a b\"c").stdout(Io::Pipe)).unwrap();
        let mut s = String::new();
        c.stdout.take().unwrap().read_to_string(&mut s).unwrap();
        assert!(s.contains("VALUE a b\"c"), "{s:?}");
        c.wait().unwrap();

        let odd = ["plain", "with space", "q\"uote", "back\\", "back \\\\\"x", ""];
        let mut c = spawn_tied(tied("args").args(odd).stdout(Io::Pipe)).unwrap();
        let mut s = String::new();
        c.stdout.take().unwrap().read_to_string(&mut s).unwrap();
        c.wait().unwrap();
        let line = s.lines().find(|l| l.starts_with("ARGS ")).unwrap_or_else(|| panic!("{s:?}"));
        assert_eq!(line, format!("ARGS {:?}", odd.to_vec()));
    }

    #[test]
    fn a_log_file_receives_the_childs_output() {
        let dir = std::env::temp_dir().join(format!("prim-sys-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("out.log");
        let f = File::create(&log).unwrap();
        let mut c = spawn_tied(tied("hello").stdout(Io::File(f))).unwrap();
        c.wait().unwrap();
        let s = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(s.contains("HELLO"), "{s:?}");
    }

    #[test]
    fn die_with_runs_when_the_process_is_gone_and_not_before() {
        let mut p = Reap::new(me("sleeper").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let gone = Arc::new(AtomicBool::new(false));
        let g = gone.clone();
        die_with_exact(p.id(), &start_token(p.id()).unwrap(), move || g.store(true, Ordering::SeqCst));
        std::thread::sleep(Duration::from_millis(500));
        assert!(!gone.load(Ordering::SeqCst), "fired while the process was still running");
        p.kill();
        p.wait();
        assert!(wait_until(5, || gone.load(Ordering::SeqCst)), "did not fire after the process ended");
    }

    #[test]
    fn die_with_fires_at_once_for_a_process_that_is_already_gone() {
        let mut p = Reap::new(me("sleeper").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let pid = p.id();
        let token = start_token(pid).unwrap();
        p.kill();
        p.wait();
        let gone = Arc::new(AtomicBool::new(false));
        let g = gone.clone();
        die_with_exact(pid, &token, move || g.store(true, Ordering::SeqCst));
        assert!(wait_until(5, || gone.load(Ordering::SeqCst)));
    }

    #[cfg(windows)]
    mod win {
        use super::*;
        use std::ffi::OsString;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::IsProcessInJob;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

        fn in_job(pid: u32, job: &imp::Job) -> bool {
            // SAFETY: open, query, close.
            unsafe {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                assert!(!h.is_null(), "cannot open {pid}");
                let mut r = 0i32;
                let ok = IsProcessInJob(h, job.raw(), &mut r);
                CloseHandle(h);
                assert!(ok != 0);
                r != 0
            }
        }

        fn cl(prog: &str, args: &[&str]) -> String {
            let a: Vec<OsString> = args.iter().map(OsString::from).collect();
            let mut v = imp::command_line(std::ffi::OsStr::new(prog), &a);
            v.pop();
            String::from_utf16(&v).unwrap()
        }

        #[test]
        fn a_child_is_in_the_job_the_moment_spawn_returns() {
            let job = imp::Job::new().unwrap();
            let mut c = Tied(imp::spawn_in(&job, tied("sleeper")).unwrap());
            assert!(in_job(c.id(), &job), "the child is not in the job it was created in");
            c.kill().unwrap();
            c.wait().unwrap();
        }

        /// The child itself asks, as its first action, whether it is in a job. A child that is
        /// created first and put in the job afterwards would sometimes answer no.
        #[test]
        fn a_child_is_in_a_job_as_its_first_action() {
            let mut no = 0;
            for _ in 0..40 {
                let mut c = Tied(spawn_tied(tied("jobprobe").env("PRIM_TEST_PARENT", std::process::id().to_string()).stdout(Io::Pipe)).unwrap());
                let mut text = String::new();
                c.stdout.take().unwrap().read_to_string(&mut text).unwrap();
                c.wait().unwrap();
                if !text.contains("KILLONCLOSE true PARENTIN false") {
                    no += 1;
                }
            }
            assert_eq!(no, 0, "{no} of 40 children were not in a job when they first ran");
        }

        #[test]
        fn dropping_the_job_kills_what_is_in_it() {
            let job = imp::Job::new().unwrap();
            let c = Tied(imp::spawn_in(&job, tied("sleeper")).unwrap());
            let pid = c.id();
            assert!(pid_alive(pid));
            drop(job);
            assert!(wait_until(10, || !pid_alive(pid)), "child outlived the closed job");
            drop(c);
        }

        #[test]
        fn spawn_tied_uses_the_process_wide_job() {
            let c = Tied(spawn_tied(tied("sleeper")).unwrap());
            let pid = c.id();
            assert!(in_job(pid, imp::app_job().unwrap()), "spawn_tied created a child outside the job");
        }

        #[test]
        fn the_process_itself_never_joins_the_job() {
            let _ = spawn_tied(tied("hello")).unwrap();
            let job = imp::app_job().unwrap();
            // SAFETY: query our own pseudo handle.
            let mut r = 0i32;
            unsafe {
                windows_sys::Win32::System::JobObjects::IsProcessInJob(
                    windows_sys::Win32::System::Threading::GetCurrentProcess(),
                    job.raw(),
                    &mut r,
                )
            };
            assert_eq!(r, 0, "the session must not be inside the job it supervises with");
        }

        #[test]
        fn command_lines_round_trip_the_msvc_rules() {
            assert_eq!(cl("C:\\a b\\p.exe", &["x"]), "\"C:\\a b\\p.exe\" x");
            assert_eq!(cl("p", &["a b"]), "\"p\" \"a b\"");
            assert_eq!(cl("p", &[""]), "\"p\" \"\"");
            assert_eq!(cl("p", &["q\"x"]), "\"p\" \"q\\\"x\"");
            assert_eq!(cl("p", &["back\\"]), "\"p\" back\\");
            assert_eq!(cl("p", &["a b\\"]), "\"p\" \"a b\\\\\"");
            assert_eq!(cl("p", &["a\\\\\"b c"]), "\"p\" \"a\\\\\\\\\\\"b c\"");
        }
    }
}
