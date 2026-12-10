//! The `SOCK_SEQPACKET` byte layer of the realtime voice lane (Linux). `rt.rs` holds the lane
//! itself and sees only [`SeqSocket`], [`SeqListener`] and [`bind_listener`]; a Windows build
//! gets `rt_seq_stub.rs`, whose sockets cannot be opened.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;

use room_core::rt::{RtMsg, RT_MAX_MESSAGE};
use tokio::io::unix::AsyncFd;

const SOCK_BUF: libc::c_int = 64 * 1024;

fn sockaddr_un(path: &Path) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: sockaddr_un is plain old data; all-zero is a valid value.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socket path too long",
        ));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
        *d = *s as libc::c_char;
    }
    Ok((
        addr,
        std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
    ))
}

fn new_seqpacket() -> io::Result<OwnedFd> {
    // SAFETY: plain syscall; the fd is wrapped immediately.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a fresh, owned descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn set_bufs(fd: RawFd) {
    for opt in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
        // SAFETY: valid fd, pointer to a c_int of the stated size.
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                opt,
                &SOCK_BUF as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
}

fn raw_recv(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for `buf.len()` bytes.
    let n = unsafe {
        libc::recv(
            fd,
            buf.as_mut_ptr() as *mut _,
            buf.len(),
            libc::MSG_DONTWAIT,
        )
    };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn raw_send(fd: RawFd, data: &[u8]) -> io::Result<()> {
    // SAFETY: `data` is valid for `data.len()` bytes.
    let n = unsafe {
        libc::send(
            fd,
            data.as_ptr() as *const _,
            data.len(),
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
        )
    };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// One connected `SOCK_SEQPACKET` endpoint: one message per packet.
pub struct SeqSocket {
    fd: AsyncFd<OwnedFd>,
}

impl SeqSocket {
    fn from_fd(fd: OwnedFd) -> io::Result<SeqSocket> {
        set_bufs(fd.as_raw_fd());
        // SAFETY: the AsyncFd takes ownership of `fd`; nothing else holds, closes or replaces
        // that descriptor while it is registered.
        let fd = unsafe { AsyncFd::register(fd) }?;
        Ok(SeqSocket { fd })
    }

    /// Connect to a daemon's `rt.sock` (clients and tests).
    pub fn connect(path: &Path) -> io::Result<SeqSocket> {
        let fd = new_seqpacket()?;
        let (addr, len) = sockaddr_un(path)?;
        // SAFETY: `addr` is a valid sockaddr_un of length `len`.
        let r = unsafe { libc::connect(fd.as_raw_fd(), &addr as *const _ as *const _, len) };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        SeqSocket::from_fd(fd)
    }

    /// The next message; `None` once the peer closed.
    pub async fn recv_raw(&self) -> io::Result<Option<Vec<u8>>> {
        let mut buf = vec![0u8; RT_MAX_MESSAGE + 1];
        loop {
            let mut g = self.fd.readable().await?;
            match g.try_io(|f| raw_recv(f.as_raw_fd(), &mut buf)) {
                Ok(Ok(0)) => return Ok(None),
                Ok(Ok(n)) => {
                    buf.truncate(n);
                    return Ok(Some(buf));
                }
                Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionReset => return Ok(None),
                Ok(Err(e)) => return Err(e),
                Err(_would_block) => continue,
            }
        }
    }

    /// The next decoded message. A message that fails to decode is an `InvalidData` error.
    pub async fn recv_msg(&self) -> io::Result<Option<RtMsg>> {
        match self.recv_raw().await? {
            None => Ok(None),
            Some(b) => RtMsg::decode(&b)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
        }
    }

    /// Send one message, waiting while the socket buffer is full.
    pub async fn send_msg(&self, m: &RtMsg) -> io::Result<()> {
        let b = m.encode();
        loop {
            let mut g = self.fd.writable().await?;
            match g.try_io(|f| raw_send(f.as_raw_fd(), &b)) {
                Ok(r) => return r,
                Err(_would_block) => continue,
            }
        }
    }

    /// Non-blocking send; `Ok(false)` when the buffer is full.
    pub fn try_send_msg(&self, m: &RtMsg) -> io::Result<bool> {
        match raw_send(self.fd.as_raw_fd(), &m.encode()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }
}

pub(crate) struct SeqListener {
    fd: AsyncFd<OwnedFd>,
}

/// Bind (blocking, before the lane thread starts): create the directory (0700), replace
/// a stale socket file, refuse to steal a live one.
pub(crate) fn bind_listener(path: &Path) -> io::Result<ListenerFd> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if path.exists() {
        if SeqSocket::connect_blocking_probe(path) {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("a daemon is already listening on {}", path.display()),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let fd = new_seqpacket()?;
    let (addr, len) = sockaddr_un(path)?;
    // SAFETY: valid fd and sockaddr.
    if unsafe { libc::bind(fd.as_raw_fd(), &addr as *const _ as *const _, len) } < 0 {
        return Err(io::Error::last_os_error());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    // SAFETY: valid fd.
    if unsafe { libc::listen(fd.as_raw_fd(), 16) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ListenerFd(fd))
}

impl SeqSocket {
    fn connect_blocking_probe(path: &Path) -> bool {
        let Ok(fd) = new_seqpacket() else {
            return false;
        };
        let Ok((addr, len)) = sockaddr_un(path) else {
            return false;
        };
        // SAFETY: valid fd and sockaddr.
        unsafe { libc::connect(fd.as_raw_fd(), &addr as *const _ as *const _, len) == 0 }
    }
}

/// A bound, listening descriptor not yet registered with the lane's runtime.
pub(crate) struct ListenerFd(OwnedFd);

impl SeqListener {
    pub(crate) fn register(l: ListenerFd) -> io::Result<SeqListener> {
        // SAFETY: the AsyncFd takes ownership of the descriptor; nothing else holds, closes or
        // replaces it while it is registered.
        Ok(SeqListener { fd: unsafe { AsyncFd::register(l.0) }? })
    }

    pub(crate) async fn accept(&self) -> io::Result<SeqSocket> {
        loop {
            let mut g = self.fd.readable().await?;
            let r = g.try_io(|f| {
                // SAFETY: accept4 with null address pointers is allowed.
                let fd = unsafe {
                    libc::accept4(
                        f.as_raw_fd(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                    )
                };
                if fd < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    // SAFETY: fresh descriptor.
                    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
                }
            });
            match r {
                Ok(Ok(fd)) => return SeqSocket::from_fd(fd),
                Ok(Err(e)) => return Err(e),
                Err(_would_block) => continue,
            }
        }
    }
}


/// A socket the runtime reported writable: one attempt to send whole message.
pub(crate) struct Writable<'a>(tokio::io::unix::AsyncFdReadyGuard<'a, OwnedFd>);

impl SeqSocket {
    pub(crate) async fn writable(&self) -> io::Result<Writable<'_>> {
        Ok(Writable(self.fd.writable().await?))
    }
}

impl Writable<'_> {
    /// `None`: the socket was not really writable (the readiness is cleared); wait again.
    pub(crate) fn try_send(&mut self, bytes: &[u8]) -> Option<io::Result<()>> {
        self.0.try_io(|f| raw_send(f.as_raw_fd(), bytes)).ok()
    }
}
