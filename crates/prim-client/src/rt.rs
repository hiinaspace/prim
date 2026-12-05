//! The listener's head pose to the voice process, at the rate the head is read.
//!
//! The room daemon's realtime socket (`rt.sock`, `SOCK_SEQPACKET`, docs/room/VOICE.md)
//! takes the head pose of whoever holds the `tracking_source` lease and forwards it to
//! `prim voice`, which renders every talker relative to it. The 20 Hz `member/<id>/pose`
//! record is for other people's screens; the ears get the pose here, once per frame.
//!
//! [`RtTracker`] holds that lease for a client (Godot's `PrimRt` wraps it). A worker thread
//! connects, handshakes, keeps the lease alive and reconnects; [`RtTracker::set_pose`] sends
//! from the caller's thread without waiting (a full socket drops the pose: a newer one follows).
//! Poses are in the room frame, Godot convention, the same frame as the pose record. The
//! voice client reads that frame unless it was started with `--seat-frame`.

use std::io;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use room_core::rt::{Pose, Role, RtMsg, RT_MAX_MESSAGE, RT_PROTO};

/// Monotonic microseconds: the clock the daemon, the voice client and pose stamps share on
/// one host.
pub fn mono_us() -> u64 {
    prim_sys::clock::mono_us()
}

#[derive(PartialEq, Eq)]
enum Sent {
    Ok,
    Full,
    Closed,
}

#[cfg(unix)]
mod sock {
    use super::*;

    pub struct Sock {
        fd: OwnedFd,
    }

    impl Sock {
        pub fn connect(path: &Path) -> io::Result<Sock> {
            use std::os::unix::ffi::OsStrExt;
            let bytes = path.as_os_str().as_bytes();
            // SAFETY: plain libc calls; the fd is wrapped at once so it cannot leak.
            unsafe {
                let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let fd = OwnedFd::from_raw_fd(fd);
                let mut addr: libc::sockaddr_un = std::mem::zeroed();
                addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
                if bytes.len() >= addr.sun_path.len() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket path too long"));
                }
                for (i, b) in bytes.iter().enumerate() {
                    addr.sun_path[i] = *b as libc::c_char;
                }
                let len = std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1;
                if libc::connect(fd.as_raw_fd(), &addr as *const _ as *const libc::sockaddr, len as libc::socklen_t) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Sock { fd })
            }
        }

        pub fn send(&self, m: &RtMsg) -> Sent {
            let b = m.encode();
            // SAFETY: `b` is valid for its length for the call.
            let r = unsafe {
                libc::send(self.fd.as_raw_fd(), b.as_ptr() as *const libc::c_void, b.len(), libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL)
            };
            if r >= 0 {
                return Sent::Ok;
            }
            match io::Error::last_os_error().kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Sent::Full,
                _ => Sent::Closed,
            }
        }

        /// One message within `timeout`; `Ok(None)` is a timeout, a closed peer is an error.
        pub fn recv(&self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            let n = unsafe { libc::poll(&mut pfd, 1, timeout.as_millis().min(i32::MAX as u128) as i32) };
            if n < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::Interrupted { Ok(None) } else { Err(e) };
            }
            if n == 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; RT_MAX_MESSAGE + 64];
            // SAFETY: `buf` is valid for its length.
            let r = unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), libc::MSG_DONTWAIT) };
            if r < 0 {
                let e = io::Error::last_os_error();
                return if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) { Ok(None) } else { Err(e) };
            }
            if r == 0 {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "realtime socket closed"));
            }
            buf.truncate(r as usize);
            Ok(Some(buf))
        }

        pub fn shutdown(&self) {
            // SAFETY: shutdown on an fd we own.
            unsafe { libc::shutdown(self.fd.as_raw_fd(), libc::SHUT_RDWR) };
        }
    }
}

/// Windows: the realtime voice lane is not built yet (W2), so no tracking lease can be taken.
#[cfg(not(unix))]
mod sock {
    use super::*;

    pub struct Sock;

    impl Sock {
        pub fn connect(_: &Path) -> io::Result<Sock> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "the realtime voice socket is not available on Windows yet"))
        }
        pub fn send(&self, _: &RtMsg) -> Sent {
            Sent::Closed
        }
        pub fn recv(&self, _: Duration) -> io::Result<Option<Vec<u8>>> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "no realtime socket"))
        }
        pub fn shutdown(&self) {}
    }
}
use sock::Sock;

/// Take the tracking lease on a fresh connection: `Welcome` means held.
fn acquire(path: &Path, takeover: bool) -> Result<Sock, String> {
    let s = Sock::connect(path).map_err(|e| format!("connect: {e}"))?;
    let hello = RtMsg::Hello { proto: RT_PROTO, role: Role::TrackingSource, takeover, incarnation: 0, flags: 0 };
    if s.send(&hello) != Sent::Ok {
        return Err("send Hello".into());
    }
    let deadline = mono_us() + 3_000_000;
    loop {
        let left = deadline.saturating_sub(mono_us());
        if left == 0 {
            return Err("no Welcome within 3 s".into());
        }
        match s.recv(Duration::from_micros(left)) {
            Ok(None) => continue,
            Ok(Some(b)) => match RtMsg::decode(&b) {
                Ok(RtMsg::Welcome { .. }) => return Ok(s),
                Ok(RtMsg::Refused { reason }) => return Err(format!("refused ({reason})")),
                Ok(RtMsg::Revoked { reason }) => return Err(format!("revoked ({reason})")),
                _ => continue,
            },
            Err(e) => return Err(format!("recv: {e}")),
        }
    }
}

struct Inner {
    path: PathBuf,
    takeover: bool,
    sock: Mutex<Option<Arc<Sock>>>,
    stop: AtomicBool,
    held: AtomicBool,
    seq: AtomicU32,
    last_send_us: AtomicU64,
    sent: AtomicU64,
    dropped: AtomicU64,
    leases: AtomicU64,
    last_error: Mutex<String>,
}

/// Holds the `tracking_source` lease on the daemon's realtime socket and sends poses.
pub struct RtTracker {
    inner: Arc<Inner>,
    worker: Option<JoinHandle<()>>,
}

impl Inner {
    fn drop_sock(&self, s: &Arc<Sock>) {
        let mut g = self.sock.lock().unwrap();
        if g.as_ref().is_some_and(|c| Arc::ptr_eq(c, s)) {
            *g = None;
            self.held.store(false, Ordering::SeqCst);
        }
        s.shutdown();
    }

    fn nap(&self, d: Duration) {
        let mut left = d;
        while !left.is_zero() && !self.stop.load(Ordering::Relaxed) {
            let s = left.min(Duration::from_millis(20));
            std::thread::sleep(s);
            left -= s;
        }
    }

    fn run(self: Arc<Self>) {
        while !self.stop.load(Ordering::Relaxed) {
            let sock = match acquire(&self.path, self.takeover) {
                Ok(s) => Arc::new(s),
                Err(e) => {
                    *self.last_error.lock().unwrap() = e;
                    self.nap(Duration::from_millis(500));
                    continue;
                }
            };
            self.last_send_us.store(mono_us(), Ordering::Relaxed);
            *self.sock.lock().unwrap() = Some(sock.clone());
            self.held.store(true, Ordering::SeqCst);
            self.leases.fetch_add(1, Ordering::Relaxed);
            // Keep the lease alive and notice the end of it.
            while !self.stop.load(Ordering::Relaxed) {
                match sock.recv(Duration::from_millis(100)) {
                    Ok(Some(b)) => {
                        if let Ok(RtMsg::Revoked { reason }) = RtMsg::decode(&b) {
                            *self.last_error.lock().unwrap() = format!("revoked ({reason})");
                            break;
                        }
                    }
                    Ok(None) => {
                        if mono_us().saturating_sub(self.last_send_us.load(Ordering::Relaxed)) > 200_000 {
                            let _ = sock.send(&RtMsg::Keepalive);
                            self.last_send_us.store(mono_us(), Ordering::Relaxed);
                        }
                    }
                    Err(e) => {
                        *self.last_error.lock().unwrap() = format!("recv: {e}");
                        break;
                    }
                }
            }
            self.drop_sock(&sock);
            self.nap(Duration::from_millis(250));
        }
    }
}

impl RtTracker {
    /// Start holding the lease on `path` (connects and reconnects in the background).
    /// `takeover` evicts a current holder; leave it off unless the user asked.
    pub fn start(path: impl Into<PathBuf>, takeover: bool) -> RtTracker {
        let inner = Arc::new(Inner {
            path: path.into(),
            takeover,
            sock: Mutex::new(None),
            stop: AtomicBool::new(false),
            held: AtomicBool::new(false),
            seq: AtomicU32::new(0),
            last_send_us: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            leases: AtomicU64::new(0),
            last_error: Mutex::new(String::new()),
        });
        let w = inner.clone();
        let worker = std::thread::Builder::new()
            .name("prim-rt-tracker".into())
            .spawn(move || w.run())
            .expect("spawn prim-rt-tracker thread");
        RtTracker { inner, worker: Some(worker) }
    }

    /// Whether the daemon has granted the lease and the socket is up.
    pub fn held(&self) -> bool {
        self.inner.held.load(Ordering::SeqCst)
    }

    /// Send the head pose now (room frame, Godot convention). Returns false when it did
    /// not go out (no lease yet, or the socket is full).
    pub fn set_pose(&self, pos: [f32; 3], rot: [f32; 4]) -> bool {
        self.set_pose_at(pos, rot, mono_us())
    }

    /// As [`set_pose`](Self::set_pose) with the pose's own `mono_us` stamp (when the head
    /// was read), so voice can tell how old it is.
    pub fn set_pose_at(&self, pos: [f32; 3], rot: [f32; 4], source_mono_us: u64) -> bool {
        let Some(s) = self.inner.sock.lock().unwrap().clone() else {
            self.inner.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        let seq = self.inner.seq.fetch_add(1, Ordering::Relaxed);
        match s.send(&RtMsg::PoseOut { source_mono_us, seq, pose: Pose { pos, rot } }) {
            Sent::Ok => {
                self.inner.last_send_us.store(mono_us(), Ordering::Relaxed);
                self.inner.sent.fetch_add(1, Ordering::Relaxed);
                true
            }
            Sent::Full => {
                self.inner.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
            Sent::Closed => {
                self.inner.dropped.fetch_add(1, Ordering::Relaxed);
                self.inner.drop_sock(&s);
                false
            }
        }
    }

    /// (poses sent, poses not sent, leases taken so far)
    pub fn counts(&self) -> (u64, u64, u64) {
        let i = &self.inner;
        (i.sent.load(Ordering::Relaxed), i.dropped.load(Ordering::Relaxed), i.leases.load(Ordering::Relaxed))
    }

    pub fn last_error(&self) -> String {
        self.inner.last_error.lock().unwrap().clone()
    }

    pub fn close(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.inner.sock.lock().unwrap().take() {
            s.shutdown();
        }
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Drop for RtTracker {
    fn drop(&mut self) {
        self.close();
    }
}
