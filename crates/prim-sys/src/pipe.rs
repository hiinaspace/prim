//! Windows control transport: an owner-only named pipe. (Compiled on Windows only.)
//!
//! * **Name.** `\\.\pipe\prim-<hash of the user SID>-<hash of the lower-cased endpoint
//!   path>`. The endpoint path is only a name here: no file exists at it.
//! * **Server.** The first instance is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`, so a
//!   second server for the same name cannot exist: the pipe *is* the single-instance lock,
//!   and it is gone the moment its last handle closes (no stale state, nothing to clean).
//!   `PIPE_REJECT_REMOTE_CLIENTS` keeps it off the network. The DACL admits only the
//!   current user; other accounts get "access denied" on open. After each accept the next
//!   instance is created before the connected one is handed out, and the connecting
//!   process's owner is checked again (fail closed) as a second line.
//! * **Client.** Before sending a byte it asks which process serves the pipe
//!   (`GetNamedPipeServerProcessId`) and refuses unless that process runs as the current
//!   user: the namespace is shared by every account, so any account could have created a
//!   pipe of this name first. It opens at `SECURITY_IDENTIFICATION`, so a server cannot
//!   act as us either.
//! * **Blocking streams** use overlapped handles. A synchronous pipe handle serialises a
//!   blocked read against writes on the same handle; here every operation is its own
//!   overlapped request, so a parked reader never holds up a writer, and `shutdown` wakes
//!   both. Clones share one handle.
//! * **Liveness** is `WaitNamedPipeW`, which never connects, so a probe cannot take an
//!   instance from the server or make a start fail.

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING,
    ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PeekNamedPipe,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::fs::acl;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const BUF: u32 = 64 * 1024;
/// How long a client waits for a busy pipe (every instance connected, the next not yet made).
const CONNECT_TOTAL: Duration = Duration::from_secs(5);

fn last() -> io::Error {
    io::Error::last_os_error()
}

pub(crate) struct Handle(pub(crate) HANDLE);
// SAFETY: a kernel handle may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: we own the handle.
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn event(manual: bool) -> io::Result<Handle> {
    // SAFETY: plain call; unnamed event.
    let h = unsafe { CreateEventW(std::ptr::null(), manual as i32, 0, std::ptr::null()) };
    if h.is_null() {
        return Err(last());
    }
    Ok(Handle(h))
}

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

// ---- naming ------------------------------------------------------------------------------

fn me() -> io::Result<&'static str> {
    static ME: OnceLock<Result<String, i32>> = OnceLock::new();
    match ME.get_or_init(|| acl::user_sid().map_err(|e| e.raw_os_error().unwrap_or(-1))) {
        Ok(s) => Ok(s),
        Err(c) => Err(io::Error::from_raw_os_error(*c)),
    }
}

/// The pipe name for the endpoint `path`.
pub(crate) fn pipe_name(path: &Path) -> io::Result<String> {
    let who = blake3::hash(me()?.as_bytes()).to_hex();
    let key = path.to_string_lossy().to_lowercase().replace('/', "\\");
    let key = blake3::hash(key.as_bytes()).to_hex();
    Ok(format!(r"\\.\pipe\prim-{}-{}", &who[..16], &key[..32]))
}

// ---- who is on the other end ---------------------------------------------------------------

/// The decision, free of any OS call so a test can feed it any owner: the process at the
/// other end must run as `me`. Failing to find out is a refusal.
///
/// The pid is bound to the pipe, not trusted as a number: it is read from the pipe, the
/// process it names is opened and its owner read (`owner_of` also refuses a process that
/// has already exited), `settled` confirms the pipe's other end is still held, and the pid
/// is read from the same pipe again. A pid that changed between the two reads, or a pipe
/// whose far end is gone (so the number may now name an unrelated process), is a refusal.
pub(crate) fn check_peer(
    what: &str,
    read_pid: &dyn Fn() -> io::Result<u32>,
    me: &str,
    owner_of: &dyn Fn(u32) -> io::Result<String>,
    settled: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let denied = |why: String| io::Error::new(io::ErrorKind::PermissionDenied, why);
    let pid = read_pid().map_err(|e| denied(format!("cannot tell which process is the {what}: {e}")))?;
    let owner = owner_of(pid).map_err(|e| denied(format!("cannot tell who runs the {what} (pid {pid}): {e}")))?;
    if owner != me {
        return Err(denied(format!("the {what} (pid {pid}) is run by another user ({owner}), not by you")));
    }
    settled().map_err(|e| denied(format!("the {what} (pid {pid}) is no longer on the pipe: {e}")))?;
    match read_pid() {
        Ok(again) if again == pid => Ok(()),
        Ok(again) => Err(denied(format!("the {what} changed from pid {pid} to {again} while it was being checked"))),
        Err(e) => Err(denied(format!("cannot tell which process is the {what}: {e}"))),
    }
}

/// The pipe's other end is still held by someone (a closed far end reads as broken).
fn still_connected(h: HANDLE) -> io::Result<()> {
    // SAFETY: a valid pipe handle; all out pointers are null (a bare probe).
    if unsafe { PeekNamedPipe(h, std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
        return Err(last());
    }
    Ok(())
}

fn server_pid(h: HANDLE) -> io::Result<u32> {
    let mut pid = 0u32;
    // SAFETY: a valid pipe handle and out pointer.
    if unsafe { GetNamedPipeServerProcessId(h, &mut pid) } == 0 {
        return Err(last());
    }
    Ok(pid)
}

fn client_pid(h: HANDLE) -> io::Result<u32> {
    let mut pid = 0u32;
    // SAFETY: as above.
    if unsafe { GetNamedPipeClientProcessId(h, &mut pid) } == 0 {
        return Err(last());
    }
    Ok(pid)
}

/// Client side: refuse a pipe whose server is not run by the current user, and, when
/// `expect` is given, one whose server is not that exact process.
pub(crate) fn verify_server(h: HANDLE, owner_of: &dyn Fn(u32) -> io::Result<String>, expect: Option<u32>) -> io::Result<()> {
    if cfg!(feature = "mutant-skip-owner-check") {
        return Ok(());
    }
    if let Some(want) = expect {
        let got = server_pid(h)?;
        if got != want {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("the pipe is served by pid {got}, not by the process this program started (pid {want})"),
            ));
        }
    }
    check_peer("server of this pipe", &|| server_pid(h), me()?, owner_of, &|| still_connected(h))
}

/// Server side: a second line behind the DACL.
pub(crate) fn verify_client(h: HANDLE) -> io::Result<()> {
    check_peer("client of this pipe", &|| client_pid(h), me()?, &acl::process_user_sid, &|| Ok(()))
}

// ---- server instances ----------------------------------------------------------------------

/// `AddrInUse` for "the name is already served" (a second first-instance), as a Unix bind
/// reports it.
pub(crate) fn bind_error(e: io::Error, name: &str) -> io::Error {
    match e.raw_os_error().map(|c| c as u32) {
        Some(ERROR_ACCESS_DENIED) | Some(ERROR_PIPE_BUSY) => {
            io::Error::new(io::ErrorKind::AddrInUse, format!("something already serves {name}"))
        }
        _ => e,
    }
}

pub(crate) fn open_mode(first: bool) -> u32 {
    let mut m = PIPE_ACCESS_DUPLEX;
    if !cfg!(feature = "mutant-sync-handle") {
        m |= FILE_FLAG_OVERLAPPED;
    }
    if first && !cfg!(feature = "mutant-no-first-instance") {
        m |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    m
}

fn create_instance(name: &str, first: bool) -> io::Result<Handle> {
    let sd = acl::pipe_sd()?;
    let sa = acl::attrs(&sd);
    let w = wide(name);
    // SAFETY: NUL-terminated name; the attributes (and the descriptor they point to) outlive the call.
    let h = unsafe {
        CreateNamedPipeW(
            w.as_ptr(),
            open_mode(first),
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUF,
            BUF,
            0,
            &sa,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(bind_error(last(), name));
    }
    Ok(Handle(h))
}

// ---- the blocking stream -------------------------------------------------------------------

struct Inner {
    h: Handle,
    /// Manual-reset event set by `shutdown`: wakes every parked operation.
    stop: Handle,
    read_timeout_ms: AtomicU64,
    write_timeout_ms: AtomicU64,
    nonblocking: AtomicBool,
}

/// A connected pipe. Clones share the handle.
pub struct Stream {
    inner: Arc<Inner>,
}

impl Stream {
    fn new(h: Handle) -> io::Result<Stream> {
        Ok(Stream {
            inner: Arc::new(Inner {
                h,
                stop: event(true)?,
                read_timeout_ms: AtomicU64::new(0),
                write_timeout_ms: AtomicU64::new(0),
                nonblocking: AtomicBool::new(false),
            }),
        })
    }

    pub fn try_clone(&self) -> io::Result<Stream> {
        Ok(Stream { inner: self.inner.clone() })
    }

    /// Wake everything parked on this stream; later reads see end of stream and writes fail.
    /// The pipe itself closes when the last clone is dropped.
    pub fn shutdown(&self, _how: Shutdown) -> io::Result<()> {
        if !cfg!(feature = "mutant-no-shutdown-wake") {
            // SAFETY: a valid event handle.
            unsafe { SetEvent(self.inner.stop.0) };
        }
        Ok(())
    }

    pub fn set_nonblocking(&self, nb: bool) -> io::Result<()> {
        self.inner.nonblocking.store(nb, Ordering::SeqCst);
        Ok(())
    }

    pub fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.read_timeout_ms.store(ms(t), Ordering::SeqCst);
        Ok(())
    }

    pub fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.inner.write_timeout_ms.store(ms(t), Ordering::SeqCst);
        Ok(())
    }
}

fn ms(t: Option<Duration>) -> u64 {
    t.map_or(0, |d| (d.as_millis() as u64).max(1))
}

impl Inner {
    fn stopped(&self) -> bool {
        // SAFETY: a valid event handle.
        unsafe { WaitForSingleObject(self.stop.0, 0) == WAIT_OBJECT_0 }
    }

    /// One read or write as its own overlapped request, so it never waits on another
    /// operation of the same handle.
    fn op(&self, write: bool, buf: *mut u8, len: usize) -> io::Result<usize> {
        if len == 0 {
            return Ok(0);
        }
        let closed = |w: bool| if w { Err(io::Error::from(io::ErrorKind::BrokenPipe)) } else { Ok(0) };
        if self.stopped() {
            return closed(write);
        }
        let len = len.min(1 << 20) as u32;
        let ev = event(true)?;
        // SAFETY: zeroed POD; the event is set below.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev.0;
        // SAFETY: `buf` is valid for `len` bytes and `ov` lives until the request has
        // completed or been cancelled and reaped below.
        let ok = unsafe {
            if write {
                WriteFile(self.h.0, buf as *const u8, len, std::ptr::null_mut(), &mut ov)
            } else {
                ReadFile(self.h.0, buf as *mut u8, len, std::ptr::null_mut(), &mut ov)
            }
        };
        if ok == 0 {
            // SAFETY: reads the calling thread's last error.
            let e = unsafe { GetLastError() };
            if e != ERROR_IO_PENDING {
                return self.failed(write, e);
            }
            let nb = self.nonblocking.load(Ordering::SeqCst);
            let t = if write { &self.write_timeout_ms } else { &self.read_timeout_ms }.load(Ordering::SeqCst);
            let wait = if nb {
                0
            } else if t == 0 {
                INFINITE
            } else {
                t as u32
            };
            let waits = [ev.0, self.stop.0];
            // SAFETY: two valid handles.
            let w = unsafe { WaitForMultipleObjects(2, waits.as_ptr(), 0, wait) };
            if w != WAIT_OBJECT_0 {
                // Timed out or shut down: cancel, then wait for the cancelled request to be
                // reaped, because the kernel still holds `ov` and the buffer until then.
                let mut n = 0u32;
                // SAFETY: cancels our own request; the wait is for that same request.
                let done = unsafe {
                    CancelIoEx(self.h.0, &ov);
                    GetOverlappedResult(self.h.0, &ov, &mut n, 1)
                };
                if done != 0 && n > 0 {
                    return Ok(n as usize); // it finished just before the cancel
                }
                return if w == WAIT_OBJECT_0 + 1 {
                    closed(write)
                } else if nb {
                    Err(io::ErrorKind::WouldBlock.into())
                } else {
                    Err(io::ErrorKind::TimedOut.into())
                };
            }
        }
        let mut n = 0u32;
        // SAFETY: the request completed (the event is set).
        if unsafe { GetOverlappedResult(self.h.0, &ov, &mut n, 0) } == 0 {
            // SAFETY: as above.
            return self.failed(write, unsafe { GetLastError() });
        }
        Ok(n as usize)
    }

    fn failed(&self, write: bool, e: u32) -> io::Result<usize> {
        match e {
            ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA => {
                if write {
                    Err(io::ErrorKind::BrokenPipe.into())
                } else {
                    Ok(0)
                }
            }
            _ => Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.op(false, buf.as_mut_ptr(), buf.len())
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.op(true, buf.as_ptr() as *mut u8, buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---- client --------------------------------------------------------------------------------

/// Connect, checking the server's owner with `owner_of` before anything is sent.
pub(crate) fn connect_with(path: &Path, owner_of: &dyn Fn(u32) -> io::Result<String>) -> io::Result<Stream> {
    connect_checked(path, owner_of, None)
}

pub(crate) fn connect_checked(path: &Path, owner_of: &dyn Fn(u32) -> io::Result<String>, expect: Option<u32>) -> io::Result<Stream> {
    let name = pipe_name(path)?;
    let w = wide(&name);
    let end = Instant::now() + CONNECT_TOTAL;
    loop {
        let mut flags = SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        if !cfg!(feature = "mutant-sync-handle") {
            flags |= FILE_FLAG_OVERLAPPED;
        }
        // SAFETY: NUL-terminated name, no security attributes (not inheritable).
        let h = unsafe { CreateFileW(w.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, flags, std::ptr::null_mut()) };
        if h != INVALID_HANDLE_VALUE {
            let h = Handle(h);
            verify_server(h.0, owner_of, expect)?;
            return Stream::new(h);
        }
        let e = last();
        if e.raw_os_error().map(|c| c as u32) == Some(ERROR_PIPE_BUSY) && Instant::now() < end {
            // Every instance is connected and the server has not yet made the next.
            // SAFETY: NUL-terminated name.
            unsafe { WaitNamedPipeW(w.as_ptr(), 100) };
            continue;
        }
        return Err(match e.raw_os_error().map(|c| c as u32) {
            Some(ERROR_FILE_NOT_FOUND) => io::Error::new(io::ErrorKind::NotFound, format!("nothing serves {name}")),
            _ => e,
        });
    }
}

/// Connect only if the server is the process `pid` (the one the caller started).
pub fn connect_expecting(path: &Path, pid: u32) -> io::Result<Stream> {
    connect_checked(path, &acl::process_user_sid, Some(pid))
}

pub fn connect(path: &Path) -> io::Result<Stream> {
    connect_with(path, &acl::process_user_sid)
}

/// Does a server hold this name? `WaitNamedPipeW` never connects, so asking does not use up
/// an instance, wake the server's accept loop, or race a start. (Busy still means alive.)
pub fn alive(path: &Path) -> bool {
    let Ok(name) = pipe_name(path) else { return false };
    let w = wide(&name);
    // SAFETY: NUL-terminated name.
    if unsafe { WaitNamedPipeW(w.as_ptr(), 1) } != 0 {
        return true;
    }
    // SAFETY: reads the calling thread's last error.
    unsafe { GetLastError() != ERROR_FILE_NOT_FOUND }
}

// ---- server (blocking) ---------------------------------------------------------------------

/// What `accept` reports about the peer (nothing: the owner check has already passed).
pub type PeerAddr = ();

pub struct Listener {
    rx: Mutex<mpsc::Receiver<Stream>>,
    nonblocking: AtomicBool,
    stop: Arc<Handle>,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub fn bind(path: &Path) -> io::Result<Listener> {
    let name = pipe_name(path)?;
    // Created here, not on the acceptor thread, so a second server for the name fails *this* call.
    let first = create_instance(&name, true)?;
    let stop = Arc::new(event(true)?);
    let (tx, rx) = mpsc::channel();
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new().name("pipe-accept".into()).spawn(move || accept_loop(name, first, stop2, tx))?;
    Ok(Listener { rx: Mutex::new(rx), nonblocking: AtomicBool::new(false), stop, thread: Some(thread) })
}

fn accept_loop(name: String, first: Handle, stop: Arc<Handle>, tx: mpsc::Sender<Stream>) {
    let mut cur = first;
    loop {
        match wait_for_client(&cur, &stop) {
            Wait::Stop => return,
            Wait::Retry => {
                // A client that opened and left before we looked leaves the instance in the
                // "disconnected" state, where every connect fails at once. Reset it and
                // try again; this must never spin past a stop request.
                if !cfg!(feature = "mutant-no-reset-on-vanish") {
                    // SAFETY: a server instance we own.
                    unsafe { DisconnectNamedPipe(cur.0) };
                }
                // SAFETY: a valid event handle.
                if unsafe { WaitForSingleObject(stop.0, 20) } == WAIT_OBJECT_0 {
                    return;
                }
                continue;
            }
            Wait::Connected => {}
        }
        // The next instance exists before this one is handed out, so a client arriving in
        // between finds the name served.
        let next = loop {
            match create_instance(&name, false) {
                Ok(h) => break h,
                Err(_) => {
                    // SAFETY: a valid event handle.
                    if unsafe { WaitForSingleObject(stop.0, 50) } == WAIT_OBJECT_0 {
                        return;
                    }
                }
            }
        };
        let accepted = std::mem::replace(&mut cur, next);
        if verify_client(accepted.0).is_err() {
            // SAFETY: a connected server instance we own.
            unsafe { DisconnectNamedPipe(accepted.0) };
            continue;
        }
        let Ok(s) = Stream::new(accepted) else { continue };
        if tx.send(s).is_err() {
            return;
        }
    }
}

enum Wait {
    Connected,
    Retry,
    Stop,
}

fn wait_for_client(inst: &Handle, stop: &Handle) -> Wait {
    let Ok(ev) = event(true) else { return Wait::Retry };
    // SAFETY: zeroed POD with an event.
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = ev.0;
    // SAFETY: `ov` outlives the request: every path below reaps it before returning.
    let ok = unsafe { ConnectNamedPipe(inst.0, &mut ov) };
    if ok != 0 {
        return Wait::Connected;
    }
    // SAFETY: reads the calling thread's last error.
    match unsafe { GetLastError() } {
        ERROR_PIPE_CONNECTED => Wait::Connected,
        ERROR_IO_PENDING => {
            let waits = [ev.0, stop.0];
            // SAFETY: two valid handles.
            let w = unsafe { WaitForMultipleObjects(2, waits.as_ptr(), 0, INFINITE) };
            if w == WAIT_OBJECT_0 {
                let mut n = 0u32;
                // SAFETY: the request completed.
                if unsafe { GetOverlappedResult(inst.0, &ov, &mut n, 0) } != 0 {
                    return Wait::Connected;
                }
                return Wait::Retry;
            }
            let mut n = 0u32;
            // SAFETY: cancel and reap our own request.
            unsafe {
                CancelIoEx(inst.0, &ov);
                GetOverlappedResult(inst.0, &ov, &mut n, 1);
            }
            Wait::Stop
        }
        _ => Wait::Retry,
    }
}

impl Listener {
    /// With `true`, `accept` returns `WouldBlock` when nobody is waiting.
    pub fn set_nonblocking(&self, nb: bool) -> io::Result<()> {
        self.nonblocking.store(nb, Ordering::SeqCst);
        Ok(())
    }

    pub fn accept(&self) -> io::Result<(Stream, PeerAddr)> {
        let rx = self.rx.lock().unwrap_or_else(|p| p.into_inner());
        if self.nonblocking.load(Ordering::SeqCst) {
            return match rx.try_recv() {
                Ok(s) => Ok((s, ())),
                Err(mpsc::TryRecvError::Empty) => Err(io::ErrorKind::WouldBlock.into()),
                Err(mpsc::TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
            };
        }
        rx.recv().map(|s| (s, ())).map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: a valid event handle.
        unsafe { SetEvent(self.stop.0) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---- tokio flavour -------------------------------------------------------------------------

pub mod aio {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};

    pub type OwnedReadHalf = tokio::io::ReadHalf<Stream>;
    pub type OwnedWriteHalf = tokio::io::WriteHalf<Stream>;

    /// A connected pipe, from either end.
    pub enum Stream {
        Server(NamedPipeServer),
        Client(NamedPipeClient),
    }

    impl Stream {
        pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) {
            tokio::io::split(self)
        }
    }

    impl AsyncRead for Stream {
        fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            match self.get_mut() {
                Stream::Server(s) => Pin::new(s).poll_read(cx, buf),
                Stream::Client(c) => Pin::new(c).poll_read(cx, buf),
            }
        }
    }

    impl AsyncWrite for Stream {
        fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            match self.get_mut() {
                Stream::Server(s) => Pin::new(s).poll_write(cx, buf),
                Stream::Client(c) => Pin::new(c).poll_write(cx, buf),
            }
        }
        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            match self.get_mut() {
                Stream::Server(s) => Pin::new(s).poll_flush(cx),
                Stream::Client(c) => Pin::new(c).poll_flush(cx),
            }
        }
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            match self.get_mut() {
                Stream::Server(s) => Pin::new(s).poll_shutdown(cx),
                Stream::Client(c) => Pin::new(c).poll_shutdown(cx),
            }
        }
    }

    fn create_server(name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let sd = acl::pipe_sd()?;
        let mut sa = acl::attrs(&sd);
        let mut o = ServerOptions::new();
        o.first_pipe_instance(first && !cfg!(feature = "mutant-no-first-instance")).reject_remote_clients(true);
        // SAFETY: `sa` and the descriptor it points to outlive the call.
        unsafe { o.create_with_security_attributes_raw(name, &mut sa as *mut _ as *mut c_void) }.map_err(|e| bind_error(e, name))
    }

    pub struct Listener {
        name: String,
        next: tokio::sync::Mutex<NamedPipeServer>,
    }

    /// Must be called inside a tokio runtime.
    pub fn bind(path: &Path) -> io::Result<Listener> {
        let name = pipe_name(path)?;
        let first = create_server(&name, true)?;
        Ok(Listener { name, next: tokio::sync::Mutex::new(first) })
    }

    impl Listener {
        pub async fn accept(&self) -> io::Result<(Stream, PeerAddr)> {
            let mut g = self.next.lock().await;
            loop {
                match g.connect().await {
                    Ok(()) => {}
                    // The client opened and left before we looked: reset the instance and wait again.
                    Err(e)
                        if !cfg!(feature = "mutant-no-reset-on-vanish")
                            && matches!(
                            e.raw_os_error().map(|c| c as u32),
                            Some(ERROR_NO_DATA) | Some(ERROR_PIPE_NOT_CONNECTED) | Some(ERROR_BROKEN_PIPE)
                        ) =>
                    {
                        let _ = g.disconnect();
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                // The next instance exists before this one is handed out.
                let next = create_server(&self.name, false)?;
                let ready = std::mem::replace(&mut *g, next);
                if verify_client(ready.as_raw_handle() as HANDLE).is_err() {
                    let _ = ready.disconnect();
                    continue;
                }
                return Ok((Stream::Server(ready), ()));
            }
        }
    }

    pub async fn connect(path: &Path) -> io::Result<Stream> {
        connect_with(path, &acl::process_user_sid).await
    }

    /// Connect only if the server is the process `pid`.
    pub async fn connect_expecting(path: &Path, pid: u32) -> io::Result<Stream> {
        connect_checked(path, &acl::process_user_sid, Some(pid)).await
    }

    pub(crate) async fn connect_with(path: &Path, owner_of: &dyn Fn(u32) -> io::Result<String>) -> io::Result<Stream> {
        connect_checked(path, owner_of, None).await
    }

    pub(crate) async fn connect_checked(path: &Path, owner_of: &dyn Fn(u32) -> io::Result<String>, expect: Option<u32>) -> io::Result<Stream> {
        let name = pipe_name(path)?;
        let end = Instant::now() + CONNECT_TOTAL;
        loop {
            let mut o = ClientOptions::new();
            o.read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT);
            match o.open(&name) {
                Ok(c) => {
                    verify_server(c.as_raw_handle() as HANDLE, owner_of, expect)?;
                    return Ok(Stream::Client(c));
                }
                Err(e) if e.raw_os_error().map(|c| c as u32) == Some(ERROR_PIPE_BUSY) && Instant::now() < end => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(e) if e.raw_os_error().map(|c| c as u32) == Some(ERROR_FILE_NOT_FOUND) => {
                    return Err(io::Error::new(io::ErrorKind::NotFound, format!("nothing serves {name}")));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn endpoint(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("prim-pipe-{}-{name}", std::process::id())).join("e.sock")
    }

    /// Run `f` on a thread and fail if it takes longer than `secs`: a hung blocking call
    /// must be a failed test, not a hung run.
    fn within<T: Send + 'static>(secs: u64, what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(secs)).unwrap_or_else(|_| panic!("{what}: still blocked after {secs}s"))
    }

    fn me_owner(pid: u32) -> io::Result<String> {
        acl::process_user_sid(pid)
    }

    // ---- the decision ----

    #[test]
    fn the_peer_check_accepts_only_the_current_user() {
        let me = "S-1-5-21-1-2-3-1001";
        let other = |_: u32| -> io::Result<String> { Ok("S-1-5-21-1-2-3-1002".to_string()) };
        let same = |_: u32| -> io::Result<String> { Ok("S-1-5-21-1-2-3-1001".to_string()) };
        let cannot = |_: u32| -> io::Result<String> { Err(io::Error::from(io::ErrorKind::PermissionDenied)) };
        assert!(check_peer("server", &|| Ok(7), me, &same, &|| Ok(())).is_ok());
        assert_eq!(check_peer("server", &|| Ok(7), me, &other, &|| Ok(())).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(check_peer("server", &|| Ok(7), me, &cannot, &|| Ok(())).unwrap_err().kind(), io::ErrorKind::PermissionDenied, "not knowing is a refusal");
        let no_pid = || -> io::Result<u32> { Err(io::Error::from(io::ErrorKind::NotFound)) };
        assert_eq!(check_peer("server", &no_pid, me, &same, &|| Ok(())).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    /// PID reuse: the number read from the pipe must be the same on a second read, and the
    /// far end must still be on the pipe. Each of these is accepted by a check that looks
    /// the pid up once.
    #[test]
    fn a_pid_that_changes_or_a_far_end_that_left_is_refused() {
        use std::cell::Cell;
        let me = "S-1-5-21-1-2-3-1001";
        let same = |_: u32| -> io::Result<String> { Ok("S-1-5-21-1-2-3-1001".to_string()) };
        let reads = Cell::new(0u32);
        let changing = || -> io::Result<u32> {
            reads.set(reads.get() + 1);
            Ok(if reads.get() == 1 { 7 } else { 8 })
        };
        let e = check_peer("server", &changing, me, &same, &|| Ok(())).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("changed from pid 7 to 8"), "{e}");
        let gone = || -> io::Result<()> { Err(io::Error::from(io::ErrorKind::BrokenPipe)) };
        let e = check_peer("server", &|| Ok(7), me, &same, &gone).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("no longer on the pipe"), "{e}");
    }

    /// The real lookup refuses a process that has exited (its number may be reused).
    #[test]
    fn the_owner_lookup_refuses_a_process_that_has_exited() {
        let mut c = std::process::Command::new("cmd").args(["/C", "exit 0"]).spawn().unwrap();
        let pid = c.id();
        // Keep a handle so the pid stays valid and resolvable while the process is gone.
        // SAFETY: open and close.
        let keep = unsafe { windows_sys::Win32::System::Threading::OpenProcess(0x0010_0000, 0, pid) };
        assert!(!keep.is_null());
        c.wait().unwrap();
        let r = acl::process_user_sid(pid);
        // SAFETY: close our own handle.
        unsafe { CloseHandle(keep) };
        assert!(r.is_err(), "an exited process was accepted as an owner: {r:?}");
    }

    #[test]
    fn the_name_depends_on_the_user_and_the_path_but_not_its_case() {
        let a = pipe_name(Path::new(r"C:\Users\x\run\Room.sock")).unwrap();
        assert_eq!(a, pipe_name(Path::new(r"c:\users\x\run\room.sock")).unwrap());
        assert_ne!(a, pipe_name(Path::new(r"C:\Users\x\run\other.sock")).unwrap());
        assert!(a.starts_with(r"\\.\pipe\prim-"));
    }

    // ---- one server per name ----

    #[test]
    fn a_second_server_for_the_same_name_is_refused() {
        let p = endpoint("first");
        let _l = bind(&p).unwrap();
        let e = bind(&p).err().expect("a second blocking server was created");
        assert_eq!(e.kind(), io::ErrorKind::AddrInUse, "{e}");
    }

    #[tokio::test]
    async fn a_second_async_server_for_the_same_name_is_refused() {
        let p = endpoint("firstaio");
        let _l = aio::bind(&p).unwrap();
        let e = aio::bind(&p).err().expect("a second async server was created");
        assert_eq!(e.kind(), io::ErrorKind::AddrInUse, "{e}");
        assert!(bind(&p).is_err(), "a blocking server joined an async one");
    }

    #[test]
    fn the_name_is_free_again_once_the_server_is_gone() {
        let p = endpoint("gone");
        let l = bind(&p).unwrap();
        assert!(alive(&p));
        drop(l);
        assert!(!alive(&p), "a closed server must not answer");
        assert_eq!(connect(&p).err().unwrap().kind(), io::ErrorKind::NotFound);
        let _again = bind(&p).unwrap();
    }

    /// Asking whether a server is there never makes a valid start fail and never shows up
    /// as a client.
    #[test]
    fn probing_while_binding_never_fails_the_bind() {
        let stop = Arc::new(AtomicBool::new(false));
        let p = endpoint("probe");
        let probers: Vec<_> = (0..4)
            .map(|_| {
                let (p, stop) = (p.clone(), stop.clone());
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        let _ = alive(&p);
                    }
                })
            })
            .collect();
        for i in 0..300 {
            let l = bind(&p).unwrap_or_else(|e| panic!("bind {i} failed while probed: {e}"));
            l.set_nonblocking(true).unwrap();
            assert_eq!(l.accept().err().map(|e| e.kind()), Some(io::ErrorKind::WouldBlock), "a probe appeared as a client");
            drop(l);
        }
        stop.store(true, Ordering::SeqCst);
        for t in probers {
            t.join().unwrap();
        }
    }

    /// A client that opens the pipe and goes away at once (a probe, a crashed program)
    /// must not wedge the listener: the next real client is still served, and dropping the
    /// listener still returns.
    #[test]
    fn a_client_that_connects_and_vanishes_does_not_wedge_the_listener() {
        let p = endpoint("vanish");
        let l = bind(&p).unwrap();
        let name = wide(&pipe_name(&p).unwrap());
        for _ in 0..50 {
            // SAFETY: valid name; the handle is closed at once. READ_CONTROL only: a bare open.
            let h = unsafe { CreateFileW(name.as_ptr(), 0x2_0000, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            if h != INVALID_HANDLE_VALUE {
                drop(Handle(h));
            }
        }
        let mut c = within(10, "connecting after clients that vanished", {
            let p = p.clone();
            move || connect(&p)
        })
        .expect("a real client was not connected after clients that vanished");
        c.write_all(b"ping").unwrap();
        // The vanished ones may be handed out first (they read as end of stream); the real one follows.
        let l = within(10, "serving the real client after clients that vanished", move || loop {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut b = [0u8; 4];
            if s.read_exact(&mut b).is_ok() && &b == b"ping" {
                return l;
            }
        });
        drop(c);
        within(10, "dropping a listener that had clients vanish", move || drop(l));
    }

    #[tokio::test]
    async fn an_async_listener_survives_clients_that_connect_and_vanish() {
        let p = endpoint("vanishaio");
        let l = aio::bind(&p).unwrap();
        let (got_tx, mut got_rx) = tokio::sync::mpsc::unbounded_channel();
        let _accepting = tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let tx = got_tx.clone();
                tokio::spawn(async move {
                    use tokio::io::AsyncReadExt;
                    let mut b = [0u8; 4];
                    if s.read_exact(&mut b).await.is_ok() {
                        let _ = tx.send(b);
                    }
                });
            }
        });
        let name = wide(&pipe_name(&p).unwrap());
        for _ in 0..50 {
            // SAFETY: valid name; the handle is closed at once. READ_CONTROL only.
            let h = unsafe { CreateFileW(name.as_ptr(), 0x2_0000, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            if h != INVALID_HANDLE_VALUE {
                drop(Handle(h));
            }
        }
        use tokio::io::AsyncWriteExt;
        let mut c = aio::connect(&p).await.expect("a real client was not connected after clients that vanished");
        c.write_all(b"ping").await.unwrap();
        let got = tokio::time::timeout(Duration::from_secs(10), got_rx.recv()).await.expect("the real client was never served");
        assert_eq!(got, Some(*b"ping"));
    }

    // ---- who may talk ----

    #[test]
    fn a_client_refuses_a_pipe_whose_server_is_another_user_and_sends_nothing() {
        let p = endpoint("impostor");
        // The impostor is a bare server instance that checks nothing, as a real one would not.
        let inst = create_instance(&pipe_name(&p).unwrap(), true).unwrap();
        // The impostor counts what reaches it.
        let (parked, parked_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let stop = event(true).unwrap();
            parked.send(()).unwrap();
            // Connected, or already connected and gone again: either way, count what arrived.
            let _ = wait_for_client(&inst, &stop);
            let mut s = Stream::new(inst).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut got = 0usize;
            let mut b = [0u8; 64];
            loop {
                match s.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got += n,
                }
            }
            got
        });
        // The same real pipe, but the client is told the server runs as someone else.
        parked_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let stub = |_pid: u32| -> io::Result<String> { Ok("S-1-5-21-9-9-9-9999".to_string()) };
        let e = connect_with(&p, &stub).err().expect("connected to a pipe served by another user");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        assert_eq!(server.join().unwrap(), 0, "bytes reached a server that is not the current user");
        // And with the true owner, the same pipe is accepted.
        let l = bind(&endpoint("impostor2")).unwrap();
        let ok = connect_with(&endpoint("impostor2"), &me_owner);
        assert!(ok.is_ok(), "{:?}", ok.err());
        drop(l);
    }

    #[tokio::test]
    async fn an_async_client_refuses_a_pipe_whose_server_is_another_user() {
        let p = endpoint("impostoraio");
        let l = aio::bind(&p).unwrap();
        // Keep accepting, so each client gets a fresh instance to open.
        let _accepting = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = l.accept().await {
                held.push(s);
            }
        });
        let stub = |_pid: u32| -> io::Result<String> { Ok("S-1-5-21-9-9-9-9999".to_string()) };
        let e = aio::connect_with(&p, &stub).await.err().expect("connected to a pipe served by another user");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        assert!(aio::connect_with(&p, &me_owner).await.is_ok());
    }

    /// The pipe's descriptor is exactly: this user, full access, nothing inherited, nobody else.
    #[test]
    fn the_pipe_grants_only_the_current_user() {
        use windows_sys::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        };
        use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
        let p = endpoint("dacl");
        let _l = bind(&p).unwrap();
        let name = wide(&pipe_name(&p).unwrap());
        // READ_CONTROL (0x20000) only: we are looking, not talking.
        // SAFETY: valid name; the handle is closed below.
        let h = unsafe { CreateFileW(name.as_ptr(), 0x2_0000, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
        assert!(h != INVALID_HANDLE_VALUE, "{}", last());
        let h = Handle(h);
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: valid handle and out pointer; the descriptor is freed below.
        let err = unsafe {
            GetSecurityInfo(h.0, SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut sd)
        };
        assert_eq!(err, 0);
        let mut s: *mut u16 = std::ptr::null_mut();
        // SAFETY: valid descriptor; the string is freed below.
        let ok = unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut s, std::ptr::null_mut()) };
        assert!(ok != 0);
        // SAFETY: NUL-terminated string from the call above.
        let text = unsafe {
            let mut n = 0;
            while *s.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(s, n))
        };
        // SAFETY: both allocated by the calls above.
        unsafe {
            windows_sys::Win32::Foundation::LocalFree(s as _);
            windows_sys::Win32::Foundation::LocalFree(sd as _);
        }
        // GENERIC_ALL is mapped to FILE_ALL_ACCESS ("FA") when the descriptor is stored.
        assert_eq!(text, format!("D:P(A;;FA;;;{})", acl::user_sid().unwrap()));
    }

    /// Another account cannot even open the pipe. Needs a second local account, so it runs
    /// only when `PRIM_TEST_OTHER_USER` and `PRIM_TEST_OTHER_PASS` name one.
    #[test]
    fn another_local_account_cannot_open_the_pipe() {
        use windows_sys::Win32::Security::{ImpersonateLoggedOnUser, LogonUserW, RevertToSelf, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT};
        let (Ok(user), Ok(pass)) = (std::env::var("PRIM_TEST_OTHER_USER"), std::env::var("PRIM_TEST_OTHER_PASS")) else {
            eprintln!("skipped: no second local account (set PRIM_TEST_OTHER_USER / PRIM_TEST_OTHER_PASS)");
            return;
        };
        let p = endpoint("other");
        let _l = bind(&p).unwrap();
        let name = wide(&pipe_name(&p).unwrap());
        let (u, d, pw) = (wide(&user), wide("."), wide(&pass));
        let mut tok: HANDLE = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated strings and out pointer.
        let ok = unsafe { LogonUserW(u.as_ptr(), d.as_ptr(), pw.as_ptr(), LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, &mut tok) };
        assert!(ok != 0, "cannot log the second account on: {}", last());
        let tok = Handle(tok);
        let r = std::thread::spawn(move || {
            let tok = tok;
            // SAFETY: impersonate on this thread only, open, revert.
            unsafe {
                assert!(ImpersonateLoggedOnUser(tok.0) != 0);
                let h = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
                let e = GetLastError();
                RevertToSelf();
                if h != INVALID_HANDLE_VALUE {
                    CloseHandle(h);
                    return None;
                }
                Some(e)
            }
        })
        .join()
        .unwrap();
        assert_eq!(r, Some(ERROR_ACCESS_DENIED), "the other account's open was not denied: {r:?}");
        // The owner is unaffected.
        assert!(connect(&p).is_ok());
    }

    // ---- blocking behaviour ----

    fn pair(name: &str) -> (Stream, Stream) {
        let p = endpoint(name);
        let l = bind(&p).unwrap();
        let t = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            (s, l)
        });
        let c = connect(&p).unwrap();
        let (s, l) = t.join().unwrap();
        std::mem::forget(l); // keep the name for the duration of the test process
        (c, s)
    }

    #[test]
    fn blocking_round_trip_in_both_directions() {
        let (mut c, mut s) = pair("rt");
        c.write_all(b"hello").unwrap();
        let mut b = [0u8; 5];
        s.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"hello");
        s.write_all(b"world").unwrap();
        c.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"world");
        let big: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let want = big.clone();
        let t = std::thread::spawn(move || {
            s.write_all(&big).unwrap();
            s
        });
        let mut got = vec![0u8; want.len()];
        c.read_exact(&mut got).unwrap();
        assert_eq!(got, want);
        t.join().unwrap();
    }

    /// The defect a synchronous pipe handle has: while one thread is parked in a read, a
    /// write on the same handle waits for it. Here the reader parks first, then the write
    /// must still go through promptly.
    #[test]
    fn a_parked_reader_does_not_block_a_writer() {
        let (c, mut s) = pair("parked");
        let mut reader = c.try_clone().unwrap();
        let mut writer = c;
        std::thread::spawn(move || {
            let mut b = [0u8; 1];
            let _ = reader.read(&mut b); // parks: the server sends nothing
        });
        std::thread::sleep(Duration::from_millis(300));
        let t = within(5, "a write while a read is parked on the same pipe", move || {
            writer.write_all(b"ping").unwrap();
            let mut b = [0u8; 4];
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            s.read_exact(&mut b).unwrap();
            b
        });
        assert_eq!(&t, b"ping");
    }

    #[test]
    fn shutdown_unblocks_a_parked_reader_and_a_later_read_ends() {
        let (c, _s) = pair("shut");
        let mut reader = c.try_clone().unwrap();
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 1];
            let n = reader.read(&mut b);
            let again = reader.read(&mut b);
            (n.ok(), again.ok())
        });
        std::thread::sleep(Duration::from_millis(300));
        c.shutdown(Shutdown::Both).unwrap();
        let r = within(5, "a reader parked on a pipe that was shut down", move || t.join().unwrap());
        assert_eq!(r, (Some(0), Some(0)));
        let mut w = c.try_clone().unwrap();
        assert_eq!(w.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn a_closed_peer_reads_as_end_of_stream() {
        let (mut c, s) = pair("eof");
        drop(s);
        let mut b = [0u8; 4];
        assert_eq!(c.read(&mut b).unwrap(), 0);
    }

    #[test]
    fn read_timeouts_and_nonblocking_report_instead_of_hanging() {
        let (mut c, mut s) = pair("timeout");
        c.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let t0 = Instant::now();
        let e = c.read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t0.elapsed() < Duration::from_secs(3));
        c.set_nonblocking(true).unwrap();
        assert_eq!(c.read(&mut [0u8; 1]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        // A timed-out read loses nothing: the next one gets what is sent after.
        c.set_nonblocking(false).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(b"z").unwrap();
        let mut b = [0u8; 1];
        c.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"z");
    }

    /// 64 clients that connect and say nothing must not keep a real client out.
    #[test]
    fn a_flood_of_parked_opens_by_the_owner_does_not_stop_a_real_client() {
        let p = endpoint("flood");
        let l = bind(&p).unwrap();
        std::thread::spawn(move || {
            while let Ok((mut s, _)) = l.accept() {
                std::thread::spawn(move || {
                    let mut b = [0u8; 2];
                    if s.read_exact(&mut b).is_ok() {
                        let _ = s.write_all(&b);
                    }
                });
            }
        });
        let parked: Vec<Stream> = (0..64).map(|_| connect(&p).unwrap()).collect();
        let p2 = p.clone();
        let echoed = within(10, "a real client behind 64 parked ones", move || {
            let mut c = connect(&p2).unwrap();
            c.write_all(b"ok").unwrap();
            let mut b = [0u8; 2];
            c.read_exact(&mut b).unwrap();
            b
        });
        assert_eq!(&echoed, b"ok");
        drop(parked);
    }

    // ---- tokio ----

    #[tokio::test]
    async fn async_round_trip_with_split_halves() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let p = endpoint("aio");
        let l = aio::bind(&p).unwrap();
        let server = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let (mut rd, mut wr) = s.into_split();
            let mut b = [0u8; 3];
            rd.read_exact(&mut b).await.unwrap();
            wr.write_all(&[b[2], b[1], b[0]]).await.unwrap();
            // keep the listener (and so the name) until the client is done
            let mut rest = Vec::new();
            let _ = rd.read_to_end(&mut rest).await;
        });
        let mut c = aio::connect(&p).await.unwrap();
        c.write_all(&[1, 2, 3]).await.unwrap();
        let mut got = [0u8; 3];
        c.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [3, 2, 1]);
        drop(c);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn the_blocking_client_talks_to_the_async_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let p = endpoint("mixed");
        let l = aio::bind(&p).unwrap();
        let server = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0u8; 2];
            s.read_exact(&mut b).await.unwrap();
            s.write_all(&b).await.unwrap();
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest).await;
        });
        let p2 = p.clone();
        let r = tokio::task::spawn_blocking(move || {
            let mut c = connect(&p2).unwrap();
            c.write_all(b"hi").unwrap();
            let mut b = [0u8; 2];
            c.read_exact(&mut b).unwrap();
            b
        })
        .await
        .unwrap();
        assert_eq!(&r, b"hi");
        server.await.unwrap();
    }
}
