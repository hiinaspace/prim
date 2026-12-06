//! The transport seam. **Frozen at the end of round L0**: later rounds only add
//! implementations (the Windows endpoint), never change these two traits.
//!
//! A transport yields a connection to the daemon's local API. A connection is a blocking
//! byte stream that can be duplicated, so one thread can read while others write, and
//! shut down from any thread to unblock the reader.

use std::io::{Read, Write};

/// One live connection to the daemon.
pub trait Conn: Read + Write + Send {
    /// A second handle to the same stream (the worker reads from one, callers write to
    /// the other).
    fn try_clone_box(&self) -> std::io::Result<Box<dyn Conn>>;
    /// Close both directions; a blocked `read` on any handle returns.
    fn shutdown(&self);
}

/// A way to reach the daemon. Cheap to call repeatedly: the client reconnects with it.
pub trait Transport: Send + Sync + 'static {
    fn connect(&self) -> std::io::Result<Box<dyn Conn>>;
    /// For logs ("unix:/run/user/1000/prim/room.sock").
    fn describe(&self) -> String;
}

/// The daemon's local endpoint (a Unix socket, or on Windows an owner-only named pipe;
/// see `prim_sys::ipc`).
pub struct LocalTransport {
    pub path: std::path::PathBuf,
    /// When set, every connection is refused unless the process serving the endpoint is
    /// exactly this one (for commands that must reach only a process we started).
    pub expect_pid: Option<u32>,
}

impl LocalTransport {
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        Self { path: path.into(), expect_pid: None }
    }

    /// Only ever talk to the process `pid`; any other server is refused before a byte is sent.
    pub fn expecting(mut self, pid: u32) -> Self {
        self.expect_pid = Some(pid);
        self
    }
}

/// The name this type had when it was Linux-only; kept so existing callers still build.
pub type UnixTransport = LocalTransport;

struct LocalConn(prim_sys::ipc::Stream);

impl Read for LocalConn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Write for LocalConn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
impl Conn for LocalConn {
    fn try_clone_box(&self) -> std::io::Result<Box<dyn Conn>> {
        Ok(Box::new(LocalConn(self.0.try_clone()?)))
    }
    fn shutdown(&self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

impl Transport for LocalTransport {
    fn connect(&self) -> std::io::Result<Box<dyn Conn>> {
        let s = match self.expect_pid {
            Some(pid) => prim_sys::ipc::connect_expecting(&self.path, pid)?,
            None => prim_sys::ipc::connect(&self.path)?,
        };
        Ok(Box::new(LocalConn(s)))
    }
    fn describe(&self) -> String {
        // Logs and tools grep for the old `unix:` prefix on Linux; keep it there.
        let scheme = if cfg!(unix) { "unix" } else { "local" };
        format!("{scheme}:{}", self.path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_public_name_still_works() {
        let t = UnixTransport::new("/x/room.sock");
        assert!(t.describe().ends_with("/x/room.sock"));
    }

    /// Logs and tools grep for the old prefix on Linux.
    #[test]
    fn describe_keeps_its_platform_prefix() {
        let t = LocalTransport::new(std::path::PathBuf::from("/x/room.sock"));
        let d = t.describe();
        if cfg!(unix) {
            assert!(d.starts_with("unix:"), "{d}");
        } else {
            assert!(d.starts_with("local:"), "{d}");
        }
    }
}
