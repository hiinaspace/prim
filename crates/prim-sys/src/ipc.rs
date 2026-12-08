//! The local control transport between Prim processes on one machine: the room daemon's
//! API (`room.sock`) and the session supervisor's (`session.sock`).
//!
//! A path names an *endpoint*. On Linux it is a Unix domain socket (mode 0600), as always.
//! On Windows it is only a name: the endpoint is an owner-only named pipe (see `pipe.rs`
//! for the details), so no file exists at the path, no secret is exchanged, nothing is
//! left behind when the server dies, and the first pipe instance is both the
//! single-instance lock and the liveness answer. The client checks who runs the server
//! before it sends anything.
//!
//! [`aio`] is the same thing for tokio.

use std::io;
use std::path::Path;

pub use imp::{bind, connect, connect_expecting, Listener, Stream};

/// The process on the other end of a connection this process accepted, as the kernel reports it
/// (Linux: `SO_PEERCRED`). `None` where that is not known (Windows pipes here).
pub fn peer_pid(s: &Stream) -> Option<u32> {
    imp::peer_pid(s)
}

/// Tokio flavour of the same endpoints.
pub mod aio {
    pub use super::imp::aio::*;
}

#[cfg(unix)]
mod imp {
    use super::*;
    pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

    pub fn connect(path: &Path) -> io::Result<Stream> {
        Stream::connect(path)
    }

    pub fn bind(path: &Path) -> io::Result<Listener> {
        let l = Listener::bind(path)?;
        crate::fs::restrict_file(path)?;
        Ok(l)
    }

    pub fn alive(path: &Path) -> bool {
        connect(path).is_ok()
    }

    pub fn peer_pid(s: &Stream) -> Option<u32> {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: a valid socket and a correctly sized out buffer.
        let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut libc::c_void, &mut len) };
        (r == 0 && cred.pid > 0).then_some(cred.pid as u32)
    }

    /// Connect only if the process serving the socket is `pid` (kernel-reported peer
    /// credentials), so a command meant for a process we started never reaches another.
    pub fn connect_expecting(path: &Path, pid: u32) -> io::Result<Stream> {
        use std::os::fd::AsRawFd;
        let s = connect(path)?;
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: a valid socket and a correctly sized out buffer.
        let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut libc::c_void, &mut len) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        if cred.pid as u32 != pid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("the socket is served by pid {}, not by the process this program started (pid {pid})", cred.pid),
            ));
        }
        Ok(s)
    }

    pub fn unlink(path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    pub mod aio {
        use super::*;
        pub use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
        pub use tokio::net::{UnixListener as Listener, UnixStream as Stream};

        pub async fn connect(path: &Path) -> io::Result<Stream> {
            Stream::connect(path).await
        }

        /// Connect only if the process serving the socket is `pid` (kernel-reported peer
        /// credentials), checked on the connection that is then used.
        pub async fn connect_expecting(path: &Path, pid: u32) -> io::Result<Stream> {
            let s = Stream::connect(path).await?;
            let got = s.peer_cred()?.pid();
            if got != Some(pid as i32) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("the socket is served by pid {got:?}, not by the process this program started (pid {pid})"),
                ));
            }
            Ok(s)
        }

        /// Must be called inside a tokio runtime.
        pub fn bind(path: &Path) -> io::Result<Listener> {
            let l = Listener::bind(path)?;
            crate::fs::restrict_file(path)?;
            Ok(l)
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    pub use crate::pipe::{bind, connect, connect_expecting, Listener, Stream};

    pub fn alive(path: &Path) -> bool {
        crate::pipe::alive(path)
    }

    /// Not known on a pipe here: a caller that needs it is refused (there is no tray to hide to).
    pub fn peer_pid(_: &Stream) -> Option<u32> {
        None
    }

    /// Nothing to remove: a pipe name exists exactly as long as its server does.
    pub fn unlink(_: &Path) -> io::Result<()> {
        Ok(())
    }

    pub use crate::pipe::aio;
}

/// Forget the endpoint at `path` as its owner is gone (Linux: the stale socket file is
/// removed). On Windows this does nothing: the pipe name goes with its last handle.
pub fn unlink(path: &Path) -> io::Result<()> {
    imp::unlink(path)
}

/// Does something answer at `path` right now? On Windows this never connects, so asking
/// cannot disturb the server or make a start fail.
pub fn alive(path: &Path) -> bool {
    imp::alive(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn endpoint(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prim-sys-ipc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("e.sock")
    }

    #[test]
    fn a_connection_bound_to_a_pid_is_refused_when_another_process_serves() {
        let p = endpoint("expect");
        let l = bind(&p).unwrap();
        let server = std::thread::spawn(move || {
            // Everything any client sent, until the one that is allowed through has written.
            // (A refused client may or may not be seen here at all: one that left before it
            // was served is dropped. Either way it must have sent nothing.)
            let mut got = Vec::new();
            loop {
                let (mut s, _) = l.accept().unwrap();
                let mut b = Vec::new();
                let _ = s.read_to_end(&mut b);
                let done = !b.is_empty();
                got.push(b);
                if done {
                    return got;
                }
            }
        });
        let wrong = std::process::id().wrapping_add(1);
        let e = connect_expecting(&p, wrong).err().expect("a server with another pid must be refused");
        assert_ne!(e.kind(), std::io::ErrorKind::NotFound, "{e}");
        let mut c = connect_expecting(&p, std::process::id()).unwrap();
        c.write_all(b"ok").unwrap();
        drop(c);
        let got = server.join().unwrap();
        let (last, before) = got.split_last().unwrap();
        assert_eq!(last, b"ok");
        assert!(before.iter().all(|b| b.is_empty()), "bytes reached a server that was not the expected process: {before:?}");
    }

    #[test]
    fn blocking_round_trip_and_clone_shutdown_unblocks_reader() {
        let p = endpoint("rt");
        let l = bind(&p).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 5];
            s.read_exact(&mut b).unwrap();
            s.write_all(&b).unwrap();
            // Keep the connection open until the client goes away.
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest);
        });
        let mut c = connect(&p).unwrap();
        c.write_all(b"hello").unwrap();
        let mut r = c.try_clone().unwrap();
        let mut got = [0u8; 5];
        r.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello");
        // A reader blocked on one handle returns when another handle shuts the stream down.
        let (done, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut b = [0u8; 1];
            let _ = done.send(r.read(&mut b).unwrap_or(0));
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        c.shutdown(std::net::Shutdown::Both).unwrap();
        let n = done_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("a reader stayed blocked after shutdown");
        assert_eq!(n, 0);
        drop(c);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn nothing_listening_is_an_error_not_a_hang() {
        let p = endpoint("none");
        assert!(connect(&p).is_err());
        assert!(!alive(&p));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_dead_listener_is_detected_as_stale() {
        let p = endpoint("stale");
        let l = bind(&p).unwrap();
        assert!(alive(&p));
        drop(l);
        assert!(!alive(&p), "after the listener is gone the endpoint must not answer");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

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
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_unix_endpoint_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let p = endpoint("mode");
        let _l = bind(&p).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
