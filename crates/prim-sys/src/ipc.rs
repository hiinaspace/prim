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

    pub fn alive(path: &Path) -> bool {
        connect(path).is_ok()
    }

    pub fn clean_stale(_: &Path) -> bool {
        false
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
    use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    pub type Stream = TcpStream;

    const MAGIC: &str = "prim-ipc1";
    const SECRET_HEX: usize = 64;
    const NONCE: usize = 16;
    const MAC: usize = 32;
    /// The whole handshake, both directions, must finish inside this.
    const HANDSHAKE_TOTAL: Duration = Duration::from_secs(3);
    /// A peer must send its first 16 bytes within this, or it is a stall, not a client.
    const HELLO: Duration = Duration::from_secs(1);
    /// Connections still being authenticated. When the table is full the oldest one that
    /// has not even said hello is cut off to make room (then the oldest of the rest), so
    /// a flood of silent connections can never keep a real client out: a real client is
    /// through the handshake in milliseconds and is always the newest entry.
    const MAX_PENDING: usize = 32;

    pub struct Pending {
        id: u64,
        hello: Arc<AtomicBool>,
        kill: Box<dyn Fn() + Send>,
    }

    #[derive(Default)]
    pub struct Table {
        next: std::sync::atomic::AtomicU64,
        v: Mutex<Vec<Pending>>,
    }

    impl Table {
        pub fn admit(&self, hello: Arc<AtomicBool>, kill: Box<dyn Fn() + Send>) -> u64 {
            let id = self.next.fetch_add(1, Ordering::SeqCst);
            let victim = {
                let mut v = self.v.lock().unwrap();
                let victim = (v.len() >= MAX_PENDING).then(|| {
                    let i = v.iter().position(|p| !p.hello.load(Ordering::SeqCst)).unwrap_or(0);
                    v.remove(i)
                });
                v.push(Pending { id, hello, kill });
                victim
            };
            if let Some(p) = victim {
                (p.kill)();
            }
            id
        }

        fn done(&self, id: u64) {
            self.v.lock().unwrap().retain(|p| p.id != id);
        }
    }

    // ---- the handshake ------------------------------------------------------------------
    //
    // client -> server: cn                    (16 random bytes)
    // server -> client: sn || H(server, cn, sn)   (16 random bytes, 32-byte keyed hash)
    // client -> server: H(client, cn, sn)
    //
    // H is keyed BLAKE3 under the endpoint secret. The secret itself never goes on the wire,
    // each side proves it holds it over a challenge the other chose, and the two roles hash
    // different messages so a reply cannot be reflected. The client therefore learns that
    // the thing on the port is the daemon that wrote the endpoint file before it sends a
    // single command byte; a stranger that picked up a dead daemon's port learns nothing.

    fn new_secret() -> io::Result<String> {
        let mut b = [0u8; SECRET_HEX / 2];
        random(&mut b)?;
        Ok(b.iter().map(|x| format!("{x:02x}")).collect())
    }

    pub(crate) fn random(b: &mut [u8]) -> io::Result<()> {
        getrandom::fill(b).map_err(|e| io::Error::other(format!("entropy: {e}")))
    }

    fn key_of(secret: &str) -> io::Result<[u8; 32]> {
        let mut k = [0u8; 32];
        if secret.len() != SECRET_HEX {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad endpoint secret"));
        }
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(&secret[2 * i..2 * i + 2], 16)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad endpoint secret"))?;
        }
        Ok(k)
    }

    fn mac(key: &[u8; 32], role: &str, cn: &[u8], sn: &[u8]) -> blake3::Hash {
        let mut h = blake3::Hasher::new_keyed(key);
        h.update(MAGIC.as_bytes()).update(role.as_bytes()).update(&[0]).update(cn).update(sn);
        h.finalize()
    }

    fn denied(why: &str) -> io::Error {
        io::Error::new(io::ErrorKind::PermissionDenied, why.to_string())
    }

    fn read_by(s: &mut TcpStream, buf: &mut [u8], deadline: Instant) -> io::Result<()> {
        let mut off = 0;
        while off < buf.len() {
            let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
            let Some(left) = left else { return Err(io::ErrorKind::TimedOut.into()) };
            s.set_read_timeout(Some(left))?;
            match s.read(&mut buf[off..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => off += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    return Err(io::ErrorKind::TimedOut.into())
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn write_by(s: &mut TcpStream, buf: &[u8], deadline: Instant) -> io::Result<()> {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
        let Some(left) = left else { return Err(io::ErrorKind::TimedOut.into()) };
        s.set_write_timeout(Some(left))?;
        s.write_all(buf)
    }

    fn client_handshake(s: &mut TcpStream, key: &[u8; 32], deadline: Instant) -> io::Result<()> {
        let mut cn = [0u8; NONCE];
        random(&mut cn)?;
        write_by(s, &cn, deadline)?;
        let mut reply = [0u8; NONCE + MAC];
        read_by(s, &mut reply, deadline)?;
        let (sn, theirs) = reply.split_at(NONCE);
        let theirs: [u8; MAC] = theirs.try_into().unwrap();
        // blake3::Hash compares in constant time.
        if blake3::Hash::from(theirs) != mac(key, "server", &cn, sn) {
            return Err(denied("the endpoint's owner did not prove it holds the secret"));
        }
        write_by(s, mac(key, "client", &cn, sn).as_bytes(), deadline)?;
        s.set_read_timeout(None)?;
        s.set_write_timeout(None)
    }

    fn server_handshake(s: &mut TcpStream, key: &[u8; 32], deadline: Instant, hello: &AtomicBool) -> io::Result<()> {
        let mut cn = [0u8; NONCE];
        read_by(s, &mut cn, deadline.min(Instant::now() + HELLO))?;
        hello.store(true, Ordering::SeqCst);
        let mut sn = [0u8; NONCE];
        random(&mut sn)?;
        let mut reply = Vec::with_capacity(NONCE + MAC);
        reply.extend_from_slice(&sn);
        reply.extend_from_slice(mac(key, "server", &cn, &sn).as_bytes());
        write_by(s, &reply, deadline)?;
        let mut theirs = [0u8; MAC];
        read_by(s, &mut theirs, deadline)?;
        if blake3::Hash::from(theirs) != mac(key, "client", &cn, &sn) {
            return Err(denied("client does not hold the secret"));
        }
        s.set_read_timeout(None)?;
        s.set_write_timeout(None)
    }

    // ---- the endpoint file ---------------------------------------------------------------

    /// Publish `addr`+`secret` at `path`, replacing any older file in one step. The
    /// temporary file is created exclusively (unique name) and owner-only from its first
    /// byte, so the secret is never readable by another account, not even briefly.
    fn write_endpoint(path: &Path, addr: SocketAddr, secret: &str) -> io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut tag = [0u8; 8];
        random(&mut tag)?;
        let tmp = dir.join(format!(".{name}.{}.tmp", tag.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        let mut f = crate::fs::create_private_new(&tmp)?;
        let r = f.write_all(format!("{MAGIC} {addr} {secret}\n").as_bytes()).and_then(|_| f.flush());
        drop(f);
        let r = r.and_then(|_| {
            // A client reading the old file at this instant can make the rename fail briefly.
            let mut last = None;
            for _ in 0..50 {
                match std::fs::rename(&tmp, path) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        last = Some(e);
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
            Err(last.unwrap())
        });
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    }

    fn read_endpoint(path: &Path) -> io::Result<(SocketAddr, String)> {
        let text = std::fs::read_to_string(path)?;
        let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a prim endpoint ({why})", path.display()));
        let mut it = text.split_whitespace();
        if it.next() != Some(MAGIC) {
            return Err(bad("magic"));
        }
        let addr: SocketAddr = it.next().and_then(|a| a.parse().ok()).ok_or_else(|| bad("address"))?;
        // A daemon only ever listens on loopback; anything else in this file is not ours.
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(bad("not a loopback address"));
        }
        let secret = it.next().filter(|s| s.len() == SECRET_HEX).ok_or_else(|| bad("secret"))?.to_string();
        key_of(&secret)?;
        Ok((addr, secret))
    }

    /// Does a live daemon hold this endpoint? Its lifetime lock is held exactly while it
    /// runs (the OS drops it on a crash), so a free lock proves the file is stale without
    /// dialling a port that something else may have taken since.
    fn owner_running(path: &Path) -> bool {
        crate::fs::is_locked(&lock_path(path))
    }

    fn no_owner(path: &Path) -> io::Error {
        io::Error::new(io::ErrorKind::NotFound, format!("no daemon owns {}", path.display()))
    }

    pub fn alive(path: &Path) -> bool {
        owner_running(path) && connect(path).is_ok()
    }

    /// Remove an endpoint file whose owner is provably gone: its lifetime lock is free, and
    /// we hold it while removing, so a daemon starting right now cannot have published.
    pub fn clean_stale(path: &Path) -> bool {
        if owner_running(path) || !path.exists() {
            return false;
        }
        match crate::fs::lock_exclusive(&lock_path(path)) {
            Some(_lock) => std::fs::remove_file(path).is_ok(),
            None => false,
        }
    }

    pub fn connect(path: &Path) -> io::Result<Stream> {
        let (addr, secret) = read_endpoint(path)?;
        if !owner_running(path) {
            return Err(no_owner(path));
        }
        let key = key_of(&secret)?;
        let deadline = Instant::now() + HANDSHAKE_TOTAL;
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
        s.set_nodelay(true)?;
        client_handshake(&mut s, &key, deadline)?;
        Ok(s)
    }

    // ---- ownership -----------------------------------------------------------------------

    /// Remove our endpoint file on drop, unless it is no longer ours. Held under the
    /// listener's lifetime lock, so nobody else can have published in between.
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

    fn lock_path(path: &Path) -> std::path::PathBuf {
        let mut n = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
        n.push(".bind");
        path.with_file_name(n)
    }

    /// Everything `bind` does before the first byte is published, in the one order that is
    /// safe: take the lifetime lock for this endpoint name (a second daemon fails here, it
    /// never probes, replaces or deletes anything), then open the port.
    fn prepare(path: &Path) -> io::Result<(std::fs::File, TcpListener, String)> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let lock = crate::fs::lock_exclusive(&lock_path(path)).ok_or_else(|| {
            io::Error::new(io::ErrorKind::AddrInUse, format!("another process owns the endpoint {}", path.display()))
        })?;
        let tcp = TcpListener::bind(("127.0.0.1", 0))?;
        Ok((lock, tcp, new_secret()?))
    }

    // ---- blocking listener ---------------------------------------------------------------

    pub struct Listener {
        rx: Mutex<Receiver<(Stream, SocketAddr)>>,
        nonblocking: AtomicBool,
        stop: Arc<AtomicBool>,
        addr: SocketAddr,
        acceptor: Option<std::thread::JoinHandle<()>>,
        // Dropped in this order: the endpoint file goes before the lock that guards it.
        _owned: Owned,
        _lock: std::fs::File,
    }

    pub fn bind(path: &Path) -> io::Result<Listener> {
        let (lock, tcp, secret) = prepare(path)?;
        let key = key_of(&secret)?;
        let addr = tcp.local_addr()?;
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        tcp.set_nonblocking(true)?;
        let acceptor = {
            let stop = stop.clone();
            std::thread::Builder::new().name("ipc-accept".into()).spawn(move || accept_loop(tcp, key, tx, stop))?
        };
        if let Err(e) = write_endpoint(path, addr, &secret) {
            stop.store(true, Ordering::SeqCst);
            let _ = acceptor.join();
            return Err(e);
        }
        Ok(Listener {
            rx: Mutex::new(rx),
            nonblocking: AtomicBool::new(false),
            stop,
            addr,
            acceptor: Some(acceptor),
            _owned: Owned { path: path.to_path_buf(), secret },
            _lock: lock,
        })
    }

    /// Accept raw connections and authenticate each on its own thread under a total
    /// deadline, so a client that connects and stalls costs nobody else anything. The
    /// listener is polled (not blocked in `accept`), so `stop` always takes effect.
    fn accept_loop(tcp: TcpListener, key: [u8; 32], tx: Sender<(Stream, SocketAddr)>, stop: Arc<AtomicBool>) {
        let table = Arc::new(Table::default());
        while !stop.load(Ordering::SeqCst) {
            let mut s = match tcp.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
            };
            if s.set_nonblocking(false).is_err() {
                continue;
            }
            let hello = Arc::new(AtomicBool::new(false));
            let Ok(killer) = s.try_clone() else { continue };
            let id = table.admit(hello.clone(), Box::new(move || {
                let _ = killer.shutdown(Shutdown::Both);
            }));
            let (tx, table2) = (tx.clone(), table.clone());
            let spawned = std::thread::Builder::new().name("ipc-auth".into()).spawn(move || {
                let peer = s.peer_addr();
                let ok = server_handshake(&mut s, &key, Instant::now() + HANDSHAKE_TOTAL, &hello).is_ok()
                    && s.set_nodelay(true).is_ok();
                if let (true, Ok(peer)) = (ok, peer) {
                    let _ = tx.send((s, peer));
                }
                table2.done(id);
            });
            if spawned.is_err() {
                table.done(id);
            }
        }
    }

    impl Listener {
        pub fn set_nonblocking(&self, nb: bool) -> io::Result<()> {
            self.nonblocking.store(nb, Ordering::SeqCst);
            Ok(())
        }

        /// The next client that proved it holds the secret (others never appear here).
        /// Non-blocking mode returns `WouldBlock` at once when there is none.
        pub fn accept(&self) -> io::Result<(Stream, SocketAddr)> {
            let rx = self.rx.lock().unwrap();
            if self.nonblocking.load(Ordering::SeqCst) {
                return match rx.try_recv() {
                    Ok(x) => Ok(x),
                    Err(TryRecvError::Empty) => Err(io::ErrorKind::WouldBlock.into()),
                    Err(TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
                };
            }
            rx.recv().map_err(|_| io::ErrorKind::BrokenPipe.into())
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // The acceptor polls `stop`, so it ends within a few milliseconds and its port
            // closes with it. Wait for that, but never indefinitely.
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.acceptor.take() {
                let end = Instant::now() + Duration::from_secs(2);
                while !t.is_finished() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if t.is_finished() {
                    let _ = t.join();
                }
            }
        }
    }

    #[cfg(test)]
    pub fn __pending_table_for_tests() -> Table {
        Table::default()
    }

    #[cfg(test)]
    pub fn __read_endpoint_for_tests(p: &Path) -> io::Result<(SocketAddr, String)> {
        read_endpoint(p)
    }

    #[cfg(test)]
    pub fn __mac_for_tests(secret: &str, role: &str, cn: &[u8], sn: &[u8]) -> [u8; 32] {
        *mac(&key_of(secret).unwrap(), role, cn, sn).as_bytes()
    }

    pub fn unlink(_: &Path) -> io::Result<()> {
        Ok(())
    }

    // ---- tokio flavour -------------------------------------------------------------------

    pub mod aio {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        pub use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
        pub use tokio::net::TcpStream as Stream;

        async fn client_hs(s: &mut Stream, key: &[u8; 32]) -> io::Result<()> {
            let mut cn = [0u8; NONCE];
            random(&mut cn)?;
            s.write_all(&cn).await?;
            let mut reply = [0u8; NONCE + MAC];
            s.read_exact(&mut reply).await?;
            let (sn, theirs) = reply.split_at(NONCE);
            let theirs: [u8; MAC] = theirs.try_into().unwrap();
            if blake3::Hash::from(theirs) != mac(key, "server", &cn, sn) {
                return Err(denied("the endpoint's owner did not prove it holds the secret"));
            }
            s.write_all(mac(key, "client", &cn, sn).as_bytes()).await
        }

        async fn server_hs(s: &mut Stream, key: &[u8; 32], hello: &AtomicBool) -> io::Result<()> {
            let mut cn = [0u8; NONCE];
            tokio::time::timeout(HELLO, s.read_exact(&mut cn))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
            hello.store(true, Ordering::SeqCst);
            let mut sn = [0u8; NONCE];
            random(&mut sn)?;
            let mut reply = Vec::with_capacity(NONCE + MAC);
            reply.extend_from_slice(&sn);
            reply.extend_from_slice(mac(key, "server", &cn, &sn).as_bytes());
            s.write_all(&reply).await?;
            let mut theirs = [0u8; MAC];
            s.read_exact(&mut theirs).await?;
            if blake3::Hash::from(theirs) != mac(key, "client", &cn, &sn) {
                return Err(denied("client does not hold the secret"));
            }
            Ok(())
        }

        pub async fn connect(path: &Path) -> io::Result<Stream> {
            let (addr, secret) = read_endpoint(path)?;
            if !owner_running(path) {
                return Err(no_owner(path));
            }
            let key = key_of(&secret)?;
            let timed = |_| io::Error::new(io::ErrorKind::TimedOut, "endpoint did not answer in time");
            tokio::time::timeout(HANDSHAKE_TOTAL, async {
                let mut s = Stream::connect(addr).await?;
                s.set_nodelay(true)?;
                client_hs(&mut s, &key).await?;
                Ok(s)
            })
            .await
            .map_err(timed)?
        }

        pub struct Listener {
            rx: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<(Stream, SocketAddr)>>,
            acceptor: tokio::task::JoinHandle<()>,
            _owned: Owned,
            _lock: std::fs::File,
        }

        /// Must be called inside a tokio runtime.
        pub fn bind(path: &Path) -> io::Result<Listener> {
            let (lock, std_l, secret) = prepare(path)?;
            std_l.set_nonblocking(true)?;
            let key = key_of(&secret)?;
            let addr = std_l.local_addr()?;
            let tcp = tokio::net::TcpListener::from_std(std_l)?;
            write_endpoint(path, addr, &secret)?;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let table = Arc::new(Table::default());
            let acceptor = tokio::spawn(async move {
                loop {
                    let Ok((mut s, peer)) = tcp.accept().await else {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        continue;
                    };
                    let hello = Arc::new(AtomicBool::new(false));
                    let cut = Arc::new(tokio::sync::Notify::new());
                    let cut2 = cut.clone();
                    let id = table.admit(hello.clone(), Box::new(move || cut2.notify_one()));
                    let (tx, table2) = (tx.clone(), table.clone());
                    tokio::spawn(async move {
                        let ok = {
                            let hs = async {
                                matches!(tokio::time::timeout(HANDSHAKE_TOTAL, server_hs(&mut s, &key, &hello)).await, Ok(Ok(())))
                            };
                            tokio::select! {
                                ok = hs => ok,
                                _ = cut.notified() => false,
                            }
                        } && s.set_nodelay(true).is_ok();
                        if ok {
                            let _ = tx.send((s, peer));
                        }
                        table2.done(id);
                    });
                }
            });
            Ok(Listener {
                rx: tokio::sync::Mutex::new(rx),
                acceptor,
                _owned: Owned { path: path.to_path_buf(), secret },
                _lock: lock,
            })
        }

        impl Listener {
            /// The next client that proved it holds the secret; others never appear.
            pub async fn accept(&self) -> io::Result<(Stream, SocketAddr)> {
                self.rx.lock().await.recv().await.ok_or_else(|| io::ErrorKind::BrokenPipe.into())
            }
        }

        impl Drop for Listener {
            fn drop(&mut self) {
                // Closes the port (the task owns it) before the endpoint file goes.
                self.acceptor.abort();
            }
        }
    }
}

/// Forget the endpoint at `path` as its owner is gone (Linux: the stale socket file is
/// removed). On Windows this does nothing: a listener removes its own endpoint if it is
/// still the owner when it closes, and a new one replaces a stale file under its lock, so
/// no caller ever deletes a file another daemon may have just published.
pub fn unlink(path: &Path) -> io::Result<()> {
    imp::unlink(path)
}

/// Does something answer at `path` right now? On Windows a stale endpoint (its daemon
/// is gone) is recognised without dialling, so this does not wait on a reused port.
pub fn alive(path: &Path) -> bool {
    imp::alive(path)
}

/// Remove an endpoint file whose daemon is provably gone. Returns whether it removed one.
/// Linux: false, a stale socket is replaced by the next `bind`. Windows: only when the
/// endpoint's lifetime lock is free, and under that lock, so a daemon starting at that
/// moment is never affected.
pub fn clean_stale(path: &Path) -> bool {
    imp::clean_stale(path)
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
    fn a_client_without_the_secret_never_reaches_accept_and_does_not_block_the_next() {
        let p = endpoint("secret");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 2];
            s.read_exact(&mut b).unwrap();
            assert_eq!(&b, b"ok");
        });
        let mut bad = std::net::TcpStream::connect(addr).unwrap();
        bad.write_all(&[b'x'; 80]).unwrap();
        let mut good = connect(&p).unwrap();
        good.write_all(b"ok").unwrap();
        server.join().unwrap();
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// The raw secret is never sent: a server that logs everything it receives sees
    /// nonces and a keyed hash only.
    #[cfg(windows)]
    #[test]
    fn the_secret_itself_never_crosses_the_wire() {
        let p = endpoint("nowire");
        let l = bind(&p).unwrap();
        let (_, secret) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        // A man in the middle on the port: speak the protocol as a client with a wrong
        // secret, record what the real server answers.
        let mut c = std::net::TcpStream::connect(addr).unwrap();
        let cn = [7u8; 16];
        c.write_all(&cn).unwrap();
        let mut reply = [0u8; 48];
        c.read_exact(&mut reply).unwrap();
        let text = String::from_utf8_lossy(&reply).into_owned();
        assert!(!text.contains(&secret));
        // And the server's proof is exactly the keyed hash for its role.
        let want = super::imp::__mac_for_tests(&secret, "server", &cn, &reply[..16]);
        assert_eq!(&reply[16..], &want);
        drop(l);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}

#[cfg(all(test, windows))]
mod hardening_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Barrier, Mutex};
    use std::time::{Duration, Instant};

    fn endpoint(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prim-sys-ipcH-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("e.sock")
    }

    /// A crash leaves the endpoint file behind; later something else owns the port. The
    /// client must neither call that "alive" nor hand it any secret.
    #[test]
    fn a_stale_endpoint_whose_port_was_reused_is_not_alive_and_gets_no_secret() {
        let p = endpoint("reuse");
        let l = bind(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let (addr, secret) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        drop(l);
        std::fs::write(&p, &text).unwrap(); // what a crash leaves
        let dummy = TcpListener::bind(addr).unwrap();
        dummy.set_nonblocking(true).unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let t = {
            let got = got.clone();
            std::thread::spawn(move || {
                let end = Instant::now() + Duration::from_secs(4);
                while Instant::now() < end {
                    if let Ok((mut s, _)) = dummy.accept() {
                        s.set_nonblocking(false).unwrap();
                        s.set_read_timeout(Some(Duration::from_millis(800))).unwrap();
                        let mut b = [0u8; 256];
                        while let Ok(n) = s.read(&mut b) {
                            if n == 0 {
                                break;
                            }
                            got.lock().unwrap().extend_from_slice(&b[..n]);
                        }
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        };
        assert!(!alive(&p), "an impostor on the old port must not count as the daemon");
        t.join().unwrap();
        let seen = String::from_utf8_lossy(&got.lock().unwrap()).into_owned();
        assert!(!seen.contains(&secret), "the endpoint secret was sent to a stranger: {seen:?}");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_endpoint_that_names_a_non_loopback_address_is_rejected() {
        let p = endpoint("remote");
        std::fs::write(&p, format!("prim-ipc1 192.0.2.7:9 {}\n", "ab".repeat(32))).unwrap();
        let t = Instant::now();
        let e = connect(&p).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
        assert!(t.elapsed() < Duration::from_millis(500), "must not even dial it");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn two_concurrent_binds_one_wins_and_the_loser_leaves_the_winners_endpoint_alone() {
        for round in 0..8 {
            let p = endpoint(&format!("race{round}"));
            let gate = Arc::new(Barrier::new(2));
            let ts: Vec<_> = (0..2)
                .map(|_| {
                    let (p, gate) = (p.clone(), gate.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        bind(&p)
                    })
                })
                .collect();
            let r: Vec<_> = ts.into_iter().map(|t| t.join().unwrap()).collect();
            let wins: Vec<_> = r.into_iter().filter_map(Result::ok).collect();
            assert_eq!(wins.len(), 1, "round {round}: exactly one daemon may own the endpoint");
            let l = wins.into_iter().next().unwrap();
            let server = std::thread::spawn(move || {
                let _ = l.accept();
                l
            });
            assert!(connect(&p).is_ok(), "round {round}: the loser's exit must not have removed the winner's endpoint");
            drop(server.join().unwrap());
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        }
    }

    /// A client that connects and says nothing must not hold up the next client.
    #[test]
    fn a_stalled_hello_does_not_delay_a_real_client() {
        let p = endpoint("stall");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let mut stalled = TcpStream::connect(addr).unwrap();
        stalled.write_all(b"partial").unwrap();
        let start = Instant::now();
        let server = std::thread::spawn(move || loop {
            if let Ok(x) = l.accept() {
                return (x, start.elapsed());
            }
        });
        let _c = connect(&p).unwrap();
        let (_, took) = server.join().unwrap();
        assert!(took < Duration::from_millis(1000), "the real client waited {took:?} behind a stalled one");
        drop(stalled);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// The session polls a non-blocking accept so it can see its quit flag.
    #[test]
    fn a_non_blocking_accept_returns_at_once_even_with_a_stalled_client_waiting() {
        let p = endpoint("poll");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let mut stalled = TcpStream::connect(addr).unwrap();
        stalled.write_all(b"x").unwrap();
        l.set_nonblocking(true).unwrap();
        let mut worst = Duration::ZERO;
        for _ in 0..20 {
            let t = Instant::now();
            let r = l.accept();
            worst = worst.max(t.elapsed());
            assert!(r.is_err());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(worst < Duration::from_millis(300), "one accept call took {worst:?}");
        drop(stalled);
        drop(l);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// The endpoint holds the live secret: only its owner may read it, from the first byte.
    #[test]
    fn the_published_endpoint_file_is_readable_by_the_current_user_only() {
        let p = endpoint("acl");
        let _l = bind(&p).unwrap();
        let r = crate::acl_test::report(&p);
        let me = crate::acl_test::current_sid();
        assert!(r.protected, "the DACL must not inherit from the directory");
        assert_eq!(r.entries, vec![(me, "Allow".to_string())]);
        // No leftovers from the temporary file used to publish it.
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.ends_with(".tmp")), "{names:?}");
        drop(_l);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    // ---- follow-up round: starvation, stale fast path, junk/reflected proofs, async ------

    fn rewrite_endpoint(p: &std::path::Path, addr: std::net::SocketAddr, secret: &str) {
        std::fs::write(p, format!("prim-ipc1 {addr} {secret}\n")).unwrap();
    }

    /// Any local account can open connections to a loopback port. Silent ones must not
    /// keep a real client out, however many there are.
    #[test]
    fn many_silent_connections_do_not_lock_out_a_real_client() {
        let p = endpoint("flood");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let silent: Vec<_> = (0..48).filter_map(|_| TcpStream::connect(addr).ok()).collect();
        assert!(silent.len() >= 40);
        let server = std::thread::spawn(move || loop {
            if let Ok(x) = l.accept() {
                return x;
            }
        });
        let t = Instant::now();
        let c = connect(&p);
        assert!(c.is_ok(), "a real client was refused behind {} silent connections: {:?}", silent.len(), c.err());
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        drop(server.join().unwrap());
        drop(silent);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn many_silent_connections_do_not_lock_out_a_real_async_client() {
        let p = endpoint("floodA");
        let l = aio::bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let mut silent = Vec::new();
        for _ in 0..48 {
            if let Ok(s) = tokio::net::TcpStream::connect(addr).await {
                silent.push(s);
            }
        }
        let server = tokio::spawn(async move { l.accept().await.map(|_| ()) });
        let c = aio::connect(&p).await;
        assert!(c.is_ok(), "a real async client was refused behind silent connections: {:?}", c.err());
        server.await.unwrap().unwrap();
        drop(silent);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// A crash leaves the endpoint file; nobody owns the endpoint any more. Even if some
    /// other program answers slowly on the old port, the probe must say "not alive" at
    /// once, not after the handshake deadline: the window asks every second or so.
    #[test]
    fn a_stale_endpoint_is_recognised_without_dialling_it() {
        let p = endpoint("fast");
        let l = bind(&p).unwrap();
        let (addr, secret) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        drop(l);
        rewrite_endpoint(&p, addr, &secret);
        let _silent = TcpListener::bind(addr).unwrap(); // accepts into its backlog, never replies
        let t = Instant::now();
        assert!(!alive(&p));
        assert!(t.elapsed() < Duration::from_millis(400), "the stale probe took {:?}", t.elapsed());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// Run `serve` against whatever connects to a fresh port while a real daemon owns the
    /// endpoint; point the endpoint file at that port, and return what `connect` said.
    fn connect_to_impostor(name: &str, serve: impl FnOnce(TcpStream, &str) + Send + 'static) -> io::Result<()> {
        let p = endpoint(name);
        let real = bind(&p).unwrap();
        let (_, secret) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let dummy = TcpListener::bind("127.0.0.1:0").unwrap();
        rewrite_endpoint(&p, dummy.local_addr().unwrap(), &secret);
        let sec = secret.clone();
        let t = std::thread::spawn(move || {
            if let Ok((s, _)) = dummy.accept() {
                serve(s, &sec);
            }
        });
        let r = connect(&p).map(|_| ());
        t.join().unwrap();
        drop(real);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        r
    }

    #[test]
    fn a_server_that_answers_with_junk_is_refused() {
        let r = connect_to_impostor("junk", |mut s, _| {
            let mut cn = [0u8; 16];
            s.read_exact(&mut cn).unwrap();
            s.write_all(&[0x5a; 48]).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        });
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    /// A server that hands back the proof the *client* role would make is refused.
    #[test]
    fn a_server_that_answers_with_the_client_role_proof_is_refused() {
        let r = connect_to_impostor("reflect", |mut s, secret| {
            let mut cn = [0u8; 16];
            s.read_exact(&mut cn).unwrap();
            let sn = [9u8; 16];
            let m = super::imp::__mac_for_tests(secret, "client", &cn, &sn);
            s.write_all(&sn).unwrap();
            s.write_all(&m).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        });
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    /// The server must not accept its own proof played back to it as the client's.
    #[test]
    fn a_client_that_plays_the_servers_proof_back_never_reaches_accept() {
        let p = endpoint("roles");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(&[3u8; 16]).unwrap();
        let mut reply = [0u8; 48];
        c.read_exact(&mut reply).unwrap();
        c.write_all(&reply[16..]).unwrap(); // the server's own MAC, as the "client" proof
        l.set_nonblocking(true).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(l.accept().is_err(), "the reflected proof was accepted");
        let mut b = [0u8; 1];
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert!(matches!(c.read(&mut b), Ok(0) | Err(_)), "the server kept talking");
        drop(l);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn an_async_client_refuses_a_server_that_answers_with_junk() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let p = endpoint("ajunk");
        let real = bind(&p).unwrap();
        let (_, secret) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let dummy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        rewrite_endpoint(&p, dummy.local_addr().unwrap(), &secret);
        let t = tokio::spawn(async move {
            let (mut s, _) = dummy.accept().await.unwrap();
            let mut cn = [0u8; 16];
            s.read_exact(&mut cn).await.unwrap();
            s.write_all(&[0x5a; 48]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
        });
        let r = aio::connect(&p).await;
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        t.await.unwrap();
        drop(real);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn an_async_server_does_not_accept_a_client_with_a_wrong_proof() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let p = endpoint("abad");
        let l = aio::bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(&[3u8; 16]).await.unwrap();
        let mut reply = [0u8; 48];
        c.read_exact(&mut reply).await.unwrap();
        c.write_all(&reply[16..]).await.unwrap(); // reflected
        let got = tokio::time::timeout(Duration::from_millis(500), l.accept()).await;
        assert!(got.is_err(), "the async server accepted a reflected proof");
        // And a real client still gets through afterwards.
        let server = tokio::spawn(async move { l.accept().await.map(|_| ()) });
        aio::connect(&p).await.unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// An antivirus scanner or backup tool that merely opens the lock file must not make
    /// the daemon think another daemon owns the endpoint.
    #[test]
    fn a_program_that_merely_opens_the_lock_file_does_not_block_bind() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = endpoint("scanner");
        let lock = p.with_file_name("e.sock.bind");
        std::fs::write(&lock, b"").unwrap();
        let _scanner = std::fs::OpenOptions::new().read(true).share_mode(7).open(&lock).unwrap();
        let l = bind(&p);
        assert!(l.is_ok(), "bind refused because a scanner had the lock file open: {:?}", l.err());
        drop(l);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// Dropping a listener must finish, and close the port, without relying on any
    /// wake-up connection reaching it.
    #[test]
    fn dropping_a_blocking_listener_is_bounded_and_closes_the_port() {
        let p = endpoint("dropb");
        let l = bind(&p).unwrap();
        let (addr, _) = super::imp::__read_endpoint_for_tests(&p).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(l);
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_secs(3)).is_ok(), "Listener::drop hung");
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err(), "the port is still open");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn clean_stale_removes_only_a_provably_stale_endpoint() {
        let p = endpoint("clean");
        let l = bind(&p).unwrap();
        assert!(!clean_stale(&p), "removed the endpoint of a running daemon");
        assert!(p.exists());
        let text = std::fs::read_to_string(&p).unwrap();
        drop(l);
        std::fs::write(&p, &text).unwrap(); // what a crash leaves
        assert!(clean_stale(&p));
        assert!(!p.exists());
        assert!(!clean_stale(&p));
        // And a new daemon can start in the same place afterwards.
        drop(bind(&p).unwrap());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// The table makes room by cutting off silent connections first, oldest first.
    #[test]
    fn the_pending_table_evicts_silent_connections_before_progressing_ones() {
        let t = super::imp::__pending_table_for_tests();
        let cut = std::sync::Arc::new(Mutex::new(Vec::new()));
        let mut hellos = Vec::new();
        for i in 0..32u64 {
            let hello = Arc::new(std::sync::atomic::AtomicBool::new(i % 2 == 0)); // evens said hello
            hellos.push(hello.clone());
            let cut = cut.clone();
            t.admit(hello, Box::new(move || cut.lock().unwrap().push(i)));
        }
        let hello = Arc::new(std::sync::atomic::AtomicBool::new(false));
        t.admit(hello, Box::new(|| {}));
        assert_eq!(*cut.lock().unwrap(), vec![1], "the oldest silent one goes first");
    }
}

