//! The local control transport between Prim processes on one machine: the room daemon's
//! API (`room.sock`) and the session supervisor's (`session.sock`).
//!
//! A path names an *endpoint*. On Linux it is a Unix domain socket, exactly as before.
//! On Windows the path is an ordinary file that holds `prim-ipc1 <127.0.0.1:port> <secret>`:
//! the server binds a loopback TCP port, writes the file (atomically) under the user's
//! profile, and every client reads it, connects, and sends the secret before anything
//! else; a connection that does not start with the secret is dropped. Reading the file
//! needs the user's own profile permissions, which is the same access check the 0600
//! socket gave. The stream types are the platform's own (`UnixStream` or `TcpStream`), so
//! duplicating a handle, shutting down to unblock a reader, timeouts and `TCP_NODELAY`
//! all keep their usual meaning. (Named pipes were the alternative; see
//! `windows-w1.md` for why not: a synchronous duplex named pipe serialises a blocked read
//! against writes on the same handle, which the blocking `Conn` contract forbids.)
//!
//! [`aio`] is the same thing for tokio. A *stale* endpoint (its owner died) is detected
//! by a failed connect; callers replace it, as they did with stale socket files.

use std::io;
use std::path::Path;

pub use imp::{bind, connect, Listener, Stream};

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
        Listener::bind(path)
    }

    pub mod aio {
        use super::*;
        pub use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
        pub use tokio::net::{UnixListener as Listener, UnixStream as Stream};

        pub async fn connect(path: &Path) -> io::Result<Stream> {
            Stream::connect(path).await
        }

        /// Must be called inside a tokio runtime.
        pub fn bind(path: &Path) -> io::Result<Listener> {
            Listener::bind(path)
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::time::Duration;

    pub type Stream = TcpStream;

    const MAGIC: &str = "prim-ipc1";
    const SECRET_HEX: usize = 64;
    const HELLO_TIMEOUT: Duration = Duration::from_secs(2);

    fn new_secret() -> io::Result<String> {
        let mut b = [0u8; SECRET_HEX / 2];
        getrandom::fill(&mut b).map_err(|e| io::Error::other(format!("entropy: {e}")))?;
        Ok(b.iter().map(|x| format!("{x:02x}")).collect())
    }

    fn ct_eq(a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
    }

    /// Publish `addr`+`secret` at `path`, replacing any older file in one step.
    fn write_endpoint(path: &Path, addr: SocketAddr, secret: &str) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, format!("{MAGIC} {addr} {secret}\n"))?;
        std::fs::rename(&tmp, path)
    }

    fn read_endpoint(path: &Path) -> io::Result<(SocketAddr, String)> {
        let text = std::fs::read_to_string(path)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a prim endpoint", path.display()));
        let mut it = text.split_whitespace();
        if it.next() != Some(MAGIC) {
            return Err(bad());
        }
        let addr = it.next().and_then(|a| a.parse().ok()).ok_or_else(bad)?;
        let secret = it.next().filter(|s| s.len() == SECRET_HEX).ok_or_else(bad)?.to_string();
        Ok((addr, secret))
    }

    fn hello(secret: &str) -> Vec<u8> {
        let mut v = secret.as_bytes().to_vec();
        v.push(b'\n');
        v
    }

    pub fn connect(path: &Path) -> io::Result<Stream> {
        let (addr, secret) = read_endpoint(path)?;
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
        s.set_nodelay(true)?;
        s.write_all(&hello(&secret))?;
        Ok(s)
    }

    /// Remove our endpoint file on drop, unless a newer server has replaced it.
    struct Owned {
        path: std::path::PathBuf,
        secret: String,
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            if read_endpoint(&self.path).is_ok_and(|(_, s)| s == self.secret) {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    pub struct Listener {
        tcp: TcpListener,
        secret: String,
        _owned: Owned,
    }

    pub fn bind(path: &Path) -> io::Result<Listener> {
        let tcp = TcpListener::bind(("127.0.0.1", 0))?;
        let secret = new_secret()?;
        write_endpoint(path, tcp.local_addr()?, &secret)?;
        Ok(Listener { tcp, secret: secret.clone(), _owned: Owned { path: path.to_path_buf(), secret } })
    }

    impl Listener {
        pub fn set_nonblocking(&self, nb: bool) -> io::Result<()> {
            self.tcp.set_nonblocking(nb)
        }

        /// The next client that presented the secret. A client that did not is dropped and
        /// reported as `PermissionDenied`; the caller just accepts again.
        pub fn accept(&self) -> io::Result<(Stream, SocketAddr)> {
            let (mut s, a) = self.tcp.accept()?;
            s.set_nonblocking(false)?;
            s.set_read_timeout(Some(HELLO_TIMEOUT))?;
            let mut got = [0u8; SECRET_HEX + 1];
            s.read_exact(&mut got)
                .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, format!("no hello: {e}")))?;
            if !ct_eq(&got, &hello(&self.secret)) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong secret"));
            }
            s.set_read_timeout(None)?;
            s.set_nodelay(true)?;
            Ok((s, a))
        }
    }

    #[cfg(test)]
    pub fn __read_endpoint_for_tests(p: &Path) -> io::Result<(SocketAddr, String)> {
        read_endpoint(p)
    }

    #[cfg(test)]
    pub fn __ct_eq_for_tests(a: &[u8], b: &[u8]) -> bool {
        ct_eq(a, b)
    }

    pub mod aio {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        pub use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
        pub use tokio::net::TcpStream as Stream;

        pub async fn connect(path: &Path) -> io::Result<Stream> {
            let (addr, secret) = read_endpoint(path)?;
            let mut s = tokio::time::timeout(Duration::from_secs(2), Stream::connect(addr))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
            s.set_nodelay(true)?;
            s.write_all(&hello(&secret)).await?;
            Ok(s)
        }

        pub struct Listener {
            tcp: tokio::net::TcpListener,
            secret: String,
            _owned: Owned,
        }

        /// Must be called inside a tokio runtime.
        pub fn bind(path: &Path) -> io::Result<Listener> {
            let std_l = TcpListener::bind(("127.0.0.1", 0))?;
            std_l.set_nonblocking(true)?;
            let secret = new_secret()?;
            write_endpoint(path, std_l.local_addr()?, &secret)?;
            Ok(Listener {
                tcp: tokio::net::TcpListener::from_std(std_l)?,
                secret: secret.clone(),
                _owned: Owned { path: path.to_path_buf(), secret },
            })
        }

        impl Listener {
            /// The next client that presented the secret; others are dropped silently.
            pub async fn accept(&self) -> io::Result<(Stream, SocketAddr)> {
                loop {
                    let (mut s, a) = self.tcp.accept().await?;
                    let mut got = [0u8; SECRET_HEX + 1];
                    let ok = matches!(
                        tokio::time::timeout(HELLO_TIMEOUT, s.read_exact(&mut got)).await,
                        Ok(Ok(_))
                    ) && ct_eq(&got, &hello(&self.secret));
                    if ok {
                        s.set_nodelay(true)?;
                        return Ok((s, a));
                    }
                }
            }
        }
    }
}

/// Does something answer at `path` right now?
pub fn alive(path: &Path) -> bool {
    connect(path).is_ok()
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
        let reader = std::thread::spawn(move || {
            let mut b = [0u8; 1];
            r.read(&mut b).unwrap_or(0)
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        c.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(reader.join().unwrap(), 0);
        server.join().unwrap();
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn nothing_listening_is_an_error_not_a_hang() {
        let p = endpoint("none");
        assert!(connect(&p).is_err());
        assert!(!alive(&p));
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_dead_listener_is_detected_as_stale() {
        let p = endpoint("stale");
        let l = bind(&p).unwrap();
        assert!(alive(&p));
        // Drain the probe's connection so the drop below is the only thing that changes.
        l.set_nonblocking(true).unwrap();
        drop(l);
        assert!(!alive(&p), "after the listener is gone the endpoint must not answer");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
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
        });
        let mut c = aio::connect(&p).await.unwrap();
        c.write_all(&[1, 2, 3]).await.unwrap();
        let mut got = [0u8; 3];
        c.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [3, 2, 1]);
        server.await.unwrap();
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// The Windows endpoint is a TCP port: a client that does not know the secret must
    /// not get a session, and must not stop real clients from connecting afterwards.
    #[cfg(windows)]
    #[test]
    fn wrong_secret_is_refused_and_does_not_block_the_next_client() {
        let p = endpoint("secret");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let server = std::thread::spawn(move || {
            let first = l.accept();
            assert_eq!(first.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 2];
            s.read_exact(&mut b).unwrap();
            assert_eq!(&b, b"ok");
        });
        let mut bad = std::net::TcpStream::connect(addr).unwrap();
        bad.write_all(&[b'x'; 65]).unwrap();
        let mut good = connect(&p).unwrap();
        good.write_all(b"ok").unwrap();
        server.join().unwrap();
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// Fault check for the test above: with the secret check removed the bad client would
    /// be accepted. Kept as a plain unit test of the comparison it depends on.
    #[cfg(windows)]
    #[test]
    fn secret_comparison_rejects_off_by_one() {
        use super::imp::__ct_eq_for_tests as eq;
        assert!(eq(b"abc", b"abc"));
        assert!(!eq(b"abc", b"abd"));
        assert!(!eq(b"abc", b"ab"));
    }
}
