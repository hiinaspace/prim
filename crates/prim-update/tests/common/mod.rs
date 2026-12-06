//! Shared test support: a feed writer, a fault-injecting server, and an install to run the
//! updater against (a copy of `sh` standing in for the AppImage runtime, so the identity checks
//! see a real parent process whose executable is "the image").

#![allow(dead_code)]

pub mod feed;
pub mod server;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub use feed::{Feed, Key, Pkg};
pub use server::{Behavior, Server};

pub fn driver() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_prim-update-driver"))
}

const FAKE_UPDATER: &str = r#"#!/bin/sh
# Stand-in for Velopack's UpdateNix: records the order of events, then "installs" by replacing the
# image with a copy that ends in the package's version.
pkg=""
while [ $# -gt 0 ]; do
  case "$1" in --package) pkg="$2"; shift ;; esac
  shift
done
ver=$(grep -a -o '<version>[^<]*' "$pkg" | head -n 1 | sed 's/<version>//')
echo "begin $$ $ver $(date +%s%N)" >> "$FAKE_LOG"
if [ -n "$FAKE_HANG" ]; then sleep 600 & sleep 600; fi
if [ -n "$FAKE_FAIL" ]; then echo "fail $$ $ver" >> "$FAKE_LOG"; exit 3; fi
sleep "${FAKE_SLEEP:-0.3}"
cp "$APPIMAGE" "$APPIMAGE.new" && printf '\n%s\n' "$ver" >> "$APPIMAGE.new" && mv "$APPIMAGE.new" "$APPIMAGE"
echo "end $$ $ver $(date +%s%N)" >> "$FAKE_LOG"
"#;

pub struct Run {
    pub out: String,
    pub code: i32,
    pub elapsed: Duration,
}

impl Run {
    pub fn has(&self, s: &str) -> bool {
        self.out.contains(s)
    }
}

/// An install on disk: `apps/<pack>.AppImage` (a copy of `sh`), and a mount directory holding the
/// driver and a stand-in `UpdateNix`.
pub struct Site {
    pub dir: tempfile::TempDir,
    pub base: PathBuf,
    pub image: PathBuf,
    pub appdir: PathBuf,
    pub token: String,
    pub channel: String,
    pub pack: String,
    pub current: String,
    /// Processes found still holding a finished child's pipes (and killed): counted as leftovers.
    pub leaked: std::sync::Mutex<Vec<u32>>,
}

impl Site {
    pub fn new(channel: &str, pack: &str, current: &str) -> Site {
        let dir = tempfile::Builder::new().prefix("prim-upd-").tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let apps = base.join("apps");
        std::fs::create_dir(&apps).unwrap();
        std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(0o700)).unwrap();
        let image = apps.join(format!("{pack}.AppImage"));
        std::fs::copy("/bin/sh", &image).unwrap();
        std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o755)).unwrap();
        let appdir = base.join("mnt");
        let bin = appdir.join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(driver(), bin.join("prim-update-driver")).unwrap();
        std::fs::write(bin.join("UpdateNix"), FAKE_UPDATER).unwrap();
        std::fs::set_permissions(bin.join("UpdateNix"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let token = format!("{}-{}", std::process::id(), feed::now() * 1000 + (apps.as_os_str().len() as i64));
        Site { dir, base, image, appdir, token: format!("{token}-{:x}", rand_u32()), channel: channel.into(), pack: pack.into(), current: current.into(), leaked: Default::default() }
    }

    pub fn log_path(&self) -> PathBuf {
        self.base.join("apply.log")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.image.parent().unwrap().join(format!(".{}.update", self.image.file_name().unwrap().to_string_lossy()))
    }

    /// The apply log: (event, pid, version, nanoseconds).
    pub fn log(&self) -> Vec<(String, String, String, u128)> {
        std::fs::read_to_string(self.log_path())
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let p: Vec<&str> = l.split_whitespace().collect();
                (p[0].to_string(), p[1].to_string(), p.get(2).unwrap_or(&"").to_string(), p.get(3).and_then(|n| n.parse().ok()).unwrap_or(0))
            })
            .collect()
    }

    /// The version the image says it is: the last line of the file.
    pub fn image_version(&self) -> String {
        let b = std::fs::read(&self.image).unwrap();
        let tail = &b[b.len().saturating_sub(40)..];
        String::from_utf8_lossy(tail).lines().rev().find(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c.is_ascii_alphabetic())).unwrap_or("").to_string()
    }

    pub fn args(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = vec![self.appdir.join("usr/bin/prim-update-driver").to_string_lossy().to_string(), mode.into()];
        for (k, val) in [("--root", root.to_string_lossy().to_string()), ("--feed", srv.url.clone()), ("--channel", self.channel.clone()), ("--pack", self.pack.clone()), ("--current", self.current.clone())] {
            v.push(k.into());
            v.push(val);
        }
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    }

    pub fn write_root(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.base.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    /// Start the driver the way the AppImage runtime would: as a child of the image's own process.
    pub fn spawn(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> std::process::Child {
        let mut cmd = Command::new(&self.image);
        cmd.args(["-c", "\"$@\"; rc=$?; exit $rc", "sh"]).args(self.args(srv, root, mode, extra));
        cmd.env("APPIMAGE", &self.image).env("APPDIR", &self.appdir).env("PRIM_TEST_TOKEN", &self.token).env("FAKE_LOG", self.log_path());
        // A different cache root per run: the updater must not care.
        cmd.env("XDG_CACHE_HOME", self.base.join(format!("cache-{}", rand_u32())));
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd.spawn().unwrap()
    }

    /// Wait for the child, with a limit. On the limit the child's whole process group is killed, and
    /// the output is drained by threads that are given a bounded time, so descendants that inherited
    /// the pipes cannot hang the test.
    pub fn wait(&self, mut child: std::process::Child, limit: Duration) -> Run {
        use std::io::Read;
        let t0 = Instant::now();
        let end = t0 + limit;
        let pgid = child.id() as i32;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)].into_iter().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut s = String::new();
                let mut p = pipe;
                let mut buf = Vec::new();
                let _ = p.read_to_end(&mut buf);
                s.push_str(&String::from_utf8_lossy(&buf));
                let _ = tx.send(s);
            });
        }
        drop(tx);
        let mut out = String::new();
        let code = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st.code().unwrap_or(-1);
            }
            if Instant::now() > end {
                // SAFETY: signalling the process group this test created for the child.
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
                let _ = child.wait();
                out.push_str("TEST-TIMEOUT\n");
                break -2;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // Output of a finished child arrives at once; a descendant that still holds the pipe does not
        // get to hold the test: it is recorded as a leak and its group killed.
        let mut got = 0;
        let until = Instant::now() + Duration::from_secs(3);
        while got < 2 {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(s) => {
                    out.push_str(&s);
                    got += 1;
                }
                Err(_) => break,
            }
        }
        if got < 2 && !out.contains("TEST-TIMEOUT") {
            let held = self.leftover();
            self.leaked.lock().unwrap().extend(held);
            out.push_str("TEST-PIPES-HELD\n");
        }
        // SAFETY: as above; a stale group id is harmless.
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        while let Ok(s) = rx.recv_timeout(Duration::from_millis(500)) {
            out.push_str(&s);
        }
        Run { out, code, elapsed: t0.elapsed() }
    }

    pub fn run(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> Run {
        let c = self.spawn(srv, root, mode, extra, env);
        self.wait(c, Duration::from_secs(90))
    }

    /// Processes still carrying this site's token in their environment (the test itself excluded).
    pub fn leftover(&self) -> Vec<u32> {
        let needle = format!("PRIM_TEST_TOKEN={}", self.token).into_bytes();
        let me = std::process::id();
        let mut v = Vec::new();
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            if pid == me {
                continue;
            }
            let Ok(env) = std::fs::read(format!("/proc/{pid}/environ")) else { continue };
            if env.split(|b| *b == 0).any(|kv| kv == needle.as_slice()) {
                // A zombie keeps its entry but not its environment; reading it failed above.
                v.push(pid);
            }
        }
        v.extend(self.leaked.lock().unwrap().iter().copied());
        v.sort();
        v.dedup();
        v
    }

    /// Wait (briefly) for processes that are exiting, then report who is left.
    pub fn leftover_after_grace(&self) -> Vec<u32> {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            let l = self.leftover();
            if l.is_empty() || Instant::now() > end {
                return l;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        for pid in self.leftover() {
            // SAFETY: killing a process of this test.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
    }
}

fn rand_u32() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    (feed::now() as u32).wrapping_mul(2654435761).wrapping_add(N.fetch_add(1, Ordering::Relaxed)).wrapping_add(std::process::id())
}

/// A feed served from a fresh directory.
pub fn serve(feed: &mut Feed) -> (Server, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    feed.write(d.path());
    (Server::start(d.path().to_path_buf()), d)
}

pub fn parse_outcome(s: &str) -> String {
    s.lines().find(|l| l.starts_with("OUTCOME") || l.starts_with("ERROR") || l.starts_with("REPORT") || l.starts_with("REFUSED") || l.starts_with("OK") || l.starts_with("APPLIED")).unwrap_or("").to_string()
}

impl Site {
    /// `signed.version` of a saved metadata file, `None` if it is not saved.
    pub fn saved(&self, name: &str) -> Option<u64> {
        let b = std::fs::read(self.state_dir().join("tuf").join(name)).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
        v["signed"]["version"].as_u64()
    }

    pub fn saved_bytes(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.state_dir().join("tuf").join(name)).ok()
    }

    pub fn staged(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.state_dir().join("stage")).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    pub fn check(&self, srv: &Server, root: &[u8]) -> Run {
        let r = self.write_root("root.json", root);
        self.run(srv, &r, "check", &[], &[])
    }
}

impl Site {
    /// Start the driver directly (no image process above it), with the given environment.
    pub fn spawn_plain(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> std::process::Child {
        let a = self.args(srv, root, mode, extra);
        let mut cmd = Command::new(&a[0]);
        cmd.args(&a[1..]);
        cmd.env("PRIM_TEST_TOKEN", &self.token).env("FAKE_LOG", self.log_path());
        cmd.env_remove("APPIMAGE").env_remove("APPDIR");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd.spawn().unwrap()
    }

    /// A stand-in for the AppImage's mount daemon: the image file as an executable, holding
    /// `marker` open the way the daemon holds /dev/fuse. It lives until the guard drops.
    pub fn fake_daemon(&self, marker: &Path) -> Daemon {
        let mut c = Command::new(&self.image);
        c.args(["-c", "exec 3<\"$1\"; echo up; read x", "sh"]).arg(marker);
        c.env("PRIM_TEST_TOKEN", &self.token).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = c.spawn().unwrap();
        use std::io::BufRead;
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "up");
        Daemon { child: Some(child), group: false }
    }
}

impl Site {
    /// Like `fake_daemon`, but the process holding the marker is a grandchild of the test: its parent
    /// is a shell that no program started by the test is a descendant of. This is the shape of
    /// another launch's mount daemon.
    pub fn fake_unrelated_daemon(&self, marker: &Path) -> Daemon {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "\"$0\" -c 'exec 3<\"$1\"; echo up; read x' sh \"$1\" & wait"]).arg(&self.image).arg(marker);
        c.env("PRIM_TEST_TOKEN", &self.token).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut child = c.spawn().unwrap();
        use std::io::BufRead;
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "up");
        Daemon { child: Some(child), group: true }
    }
}

pub struct Daemon {
    child: Option<std::process::Child>,
    group: bool,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            if self.group {
                // SAFETY: the group this guard's child leads.
                unsafe { libc::kill(-(c.id() as i32), libc::SIGKILL) };
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
