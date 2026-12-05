//! The client end of mpv's JSON IPC (`--input-ipc-server`): a Unix socket on Linux, a named
//! pipe on Windows.
//!
//! A synchronous named-pipe handle serialises a blocked `ReadFile` against `WriteFile` on the
//! same handle (and on its duplicates), so a reader thread parked in `read` would stall every
//! command. The Windows [`Conn`] therefore never blocks inside `read`: it asks the pipe how
//! many bytes are waiting (`PeekNamedPipe`) and sleeps a millisecond when there are none.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Where mpv should serve its IPC for a client with this `pid`, given the directory the
/// session's other sockets use. (Windows ignores the directory: pipes live in `\\.\pipe\`.)
pub fn endpoint(dir: &Path, pid: u32) -> PathBuf {
    imp::endpoint(dir, pid)
}

/// Connect to a running mpv. Errors until mpv has created the endpoint: callers retry.
pub fn connect(path: &Path) -> io::Result<Conn> {
    imp::connect(path).map(Conn)
}

/// Like [`connect`], for an mpv this process started as `child_pid`: on Windows the pipe's
/// server must be that process (or one it started), so a stranger that created a pipe of
/// the same name first cannot receive our commands. On Linux the socket lives in a
/// directory only this user can enter, so this is [`connect`].
pub fn connect_child(path: &Path, child_pid: u32) -> io::Result<Conn> {
    imp::connect_child(path, child_pid).map(Conn)
}

/// One connection to mpv: read events and replies from one clone, write commands to another.
pub struct Conn(imp::Conn);

impl Conn {
    pub fn try_clone(&self) -> io::Result<Conn> {
        self.0.try_clone().map(Conn)
    }

    /// Make a reader blocked on any clone return end-of-file.
    pub fn shutdown(&self) {
        self.0.shutdown()
    }
}

impl Read for Conn {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}

impl Write for Conn {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::net::UnixStream;

    pub struct Conn(UnixStream);

    pub fn endpoint(dir: &Path, pid: u32) -> PathBuf {
        dir.join(format!("mpv-{pid}.sock"))
    }

    pub fn connect(path: &Path) -> io::Result<Conn> {
        UnixStream::connect(path).map(Conn)
    }

    pub fn connect_child(path: &Path, _child_pid: u32) -> io::Result<Conn> {
        connect(path)
    }

    impl Conn {
        pub fn try_clone(&self) -> io::Result<Conn> {
            self.0.try_clone().map(Conn)
        }
        pub fn shutdown(&self) {
            let _ = self.0.shutdown(std::net::Shutdown::Both);
        }
    }
    impl Read for Conn {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Conn {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe};

    pub struct Conn {
        f: File,
        closed: Arc<AtomicBool>,
    }

    pub fn endpoint(_: &Path, pid: u32) -> PathBuf {
        PathBuf::from(format!(r"\\.\pipe\prim-mpv-{pid}-{}", random_hex()))
    }

    /// 128 random bits as hex, so the pipe name cannot be guessed from the pid.
    fn random_hex() -> String {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).expect("the OS random source");
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    pub fn connect_child(path: &Path, child_pid: u32) -> io::Result<Conn> {
        let c = connect(path)?;
        let mut server = 0u32;
        // SAFETY: a valid pipe handle and one valid out pointer.
        if unsafe { GetNamedPipeServerProcessId(c.f.as_raw_handle() as _, &mut server) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if server == child_pid || descends_from(server, child_pid) {
            Ok(c)
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("the pipe is served by process {server}, not by the mpv this process started ({child_pid})"),
            ))
        }
    }

    /// True when `pid` was started (directly or not) by `ancestor`, by walking the parent
    /// links of a process snapshot.
    fn descends_from(pid: u32, ancestor: u32) -> bool {
        // SAFETY: the snapshot handle is closed below; the entry struct is zeroed POD with
        // its size field set as the API requires.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap as isize == -1 || snap.is_null() {
                return false;
            }
            let mut parent = std::collections::HashMap::new();
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                parent.insert(e.th32ProcessID, e.th32ParentProcessID);
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
            let mut cur = pid;
            for _ in 0..16 {
                match parent.get(&cur) {
                    Some(&p) if p == ancestor => return true,
                    Some(&p) if p != 0 && p != cur => cur = p,
                    _ => return false,
                }
            }
            false
        }
    }

    pub fn connect(path: &Path) -> io::Result<Conn> {
        let f = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Conn { f, closed: Arc::new(AtomicBool::new(false)) })
    }

    impl Conn {
        pub fn try_clone(&self) -> io::Result<Conn> {
            Ok(Conn { f: self.f.try_clone()?, closed: self.closed.clone() })
        }
        pub fn shutdown(&self) {
            self.closed.store(true, Ordering::SeqCst);
        }

        /// Bytes waiting in the pipe; `Err` once the other end has gone.
        fn available(&self) -> io::Result<u32> {
            let mut n = 0u32;
            // SAFETY: a valid pipe handle and one valid out pointer; the others are optional.
            let ok = unsafe {
                PeekNamedPipe(
                    self.f.as_raw_handle() as _,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(n)
            }
        }
    }

    impl Read for Conn {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            loop {
                if self.closed.load(Ordering::SeqCst) {
                    return Ok(0);
                }
                match self.available() {
                    // Broken pipe: mpv closed its end. That is end-of-file.
                    Err(_) => return Ok(0),
                    Ok(0) => std::thread::sleep(Duration::from_millis(1)),
                    Ok(_) => return (&self.f).read(b),
                }
            }
        }
    }

    impl Write for Conn {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            (&self.f).write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: &str = "{\"command\":[\"get_property\",\"pause\"]}";

    #[test]
    fn endpoint_names_the_pid() {
        let e = endpoint(Path::new("dir"), 4242);
        assert!(e.to_string_lossy().contains("4242"), "{e:?}");
    }

    #[test]
    fn connecting_to_nothing_is_an_error() {
        let e = endpoint(&std::env::temp_dir(), u32::MAX - 7);
        assert!(connect(&e).is_err());
    }

    /// A fake mpv: a server that answers one JSON line with one JSON line, while the
    /// client's reader thread is already parked in `read`. The write must get through
    /// (on Windows this is the property the polling read exists for).
    #[cfg(unix)]
    #[test]
    fn a_parked_reader_does_not_block_a_writer() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("prim-sys-mpv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = endpoint(&dir, std::process::id());
        let l = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let mut w = s;
            writeln!(w, "{{\"reply\":{}}}", line.trim().len()).unwrap();
        });
        let mut w = connect(&path).unwrap();
        let r = w.try_clone().unwrap();
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(r).read_line(&mut line).unwrap();
            line
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        w.write_all(format!("{CMD}\n").as_bytes()).unwrap();
        assert_eq!(reader.join().unwrap().trim(), format!("{{\"reply\":{}}}", CMD.len()));
        server.join().unwrap();
        w.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(all(test, windows))]
mod pipe_identity_tests {
    use super::*;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};

    #[test]
    fn endpoint_names_are_not_guessable_from_the_pid() {
        let a = endpoint(Path::new(""), 4242);
        let b = endpoint(Path::new(""), 4242);
        assert_ne!(a, b, "two endpoints for one pid must differ: the name carries a random part");
        let tail = a.to_string_lossy().rsplit('-').next().unwrap().to_string();
        assert!(tail.len() >= 16, "random part too short: {a:?}");
    }

    /// A pipe of the right name served by some process that is not the mpv we started.
    #[test]
    fn a_pipe_served_by_a_stranger_is_refused() {
        let path = endpoint(Path::new(""), std::process::id());
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        // SAFETY: valid NUL-terminated name; byte-mode blocking single-instance pipe.
        let h = unsafe {
            CreateNamedPipeW(wide.as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 4096, 4096, 0, std::ptr::null())
        };
        assert!(!h.is_null() && h as isize != -1, "{}", io::Error::last_os_error());
        let hv = h as usize;
        let server = std::thread::spawn(move || {
            let h = hv as *mut std::ffi::c_void;
            // SAFETY: the handle was just created and is used by this thread only.
            unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) };
            let _f = unsafe { std::fs::File::from_raw_handle(h) };
            std::thread::sleep(std::time::Duration::from_millis(800));
        });
        // The "child" we expect is some other pid; the server here is this test process.
        let r = connect_child(&path, u32::MAX - 11);
        assert!(r.is_err(), "connected to a pipe whose server is not our mpv");
        drop(r);
        let _ = server.join();
    }
}

#[cfg(all(test, windows))]
mod pipe_tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};

    /// A fake mpv on a real named pipe: reads one line, answers with the line's length. The
    /// client's reader is parked in `read` before the command is written.
    #[test]
    fn a_parked_reader_does_not_block_a_writer_on_a_named_pipe() {
        let path = endpoint(Path::new(""), std::process::id());
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        // SAFETY: valid NUL-terminated name; a byte-mode, blocking, single-instance pipe.
        let h = unsafe {
            CreateNamedPipeW(wide.as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 4096, 4096, 0, std::ptr::null())
        };
        assert!(!h.is_null() && h as isize != -1, "{}", io::Error::last_os_error());
        let server = std::thread::spawn({
            let h = h as usize;
            move || {
                let h = h as *mut std::ffi::c_void;
                // SAFETY: the handle was just created and is used by this thread only.
                unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) };
                let f = unsafe { std::fs::File::from_raw_handle(h) };
                let mut line = String::new();
                BufReader::new(&f).read_line(&mut line).unwrap();
                let mut w = &f;
                writeln!(w, "{{\"reply\":{}}}", line.trim().len()).unwrap();
                // Let the client read the reply before the pipe goes away.
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
        let mut w = connect(&path).unwrap();
        let r = w.try_clone().unwrap();
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(r).read_line(&mut line).unwrap();
            line
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        w.write_all(format!("{CMD}\n").as_bytes()).unwrap();
        assert_eq!(reader.join().unwrap().trim(), format!("{{\"reply\":{}}}", CMD.len()));
        server.join().unwrap();
    }

    const CMD: &str = "{\"command\":[\"get_property\",\"pause\"]}";
}
