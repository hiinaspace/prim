//! Shared test support: a feed writer, a fault-injecting server, and an install on disk to run the
//! updater against. The install's "AppImage" is a stub ELF header followed by a real squashfs that
//! holds Velopack's manifest (`usr/bin/sq.version`), so the updater reads the same thing from it
//! that it reads from a real one.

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

/// A nuspec the way Velopack writes one.
pub fn nuspec(id: &str, version: &str, channel: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<package xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"><metadata><id>{id}</id><version>{version}</version><channel>{channel}</channel></metadata></package>"
    )
}

/// An image that says it is `id` `version` on `channel`: an ELF header whose section table ends at
/// 4096, then a squashfs holding `usr/bin/sq.version`.
pub fn make_image(path: &Path, id: &str, channel: &str, version: &str) {
    make_image_with(path, &nuspec(id, version, channel))
}

pub fn make_image_with(path: &Path, manifest: &str) {
    use backhand::{FilesystemWriter, NodeHeader};
    let mut w = FilesystemWriter::default();
    w.push_dir_all("/usr/bin", NodeHeader::default()).unwrap();
    w.push_file(std::io::Cursor::new(manifest.as_bytes().to_vec()), "/usr/bin/sq.version", NodeHeader::default()).unwrap();
    let mut sq = std::io::Cursor::new(Vec::new());
    w.write(&mut sq).unwrap();
    let mut out = vec![0u8; 4096];
    out[..4].copy_from_slice(b"\x7fELF");
    out[4] = 2; // 64-bit
    out[5] = 1; // little endian
    out[0x28..0x30].copy_from_slice(&4096u64.to_le_bytes()); // e_shoff
    out[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    out[0x3c..0x3e].copy_from_slice(&0u16.to_le_bytes()); // e_shnum
    out.extend(sq.into_inner());
    std::fs::write(path, out).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const FAKE_UPDATER: &str = r#"#!/bin/sh
# Stand-in for Velopack's UpdateNix: records the order of events, then "installs" by replacing the
# image ($APPIMAGE) with the prepared image, the way the real helper replaces it (rename).
pkg=""
while [ $# -gt 0 ]; do
  case "$1" in --package) pkg="$2"; shift ;; esac
  shift
done
ver=$(grep -a -o '<version>[^<]*' "$pkg" | head -n 1 | sed 's/<version>//')
echo "begin $$ $ver $(date +%s%N) $pkg" >> "$FAKE_LOG"
if [ -n "$FAKE_HANG" ]; then sleep 600 & sleep 600; fi
if [ -n "$FAKE_FAIL" ]; then echo "fail $$ $ver" >> "$FAKE_LOG"; exit 3; fi
sleep "${FAKE_SLEEP:-0.2}"
if [ -z "$FAKE_NOOP" ]; then
  cp "$FAKE_NEW_IMAGE" "$APPIMAGE.new" && mv -f "$APPIMAGE.new" "$APPIMAGE"
fi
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

/// An install on disk: `apps/<pack>.AppImage` and a directory holding the driver and a stand-in
/// `UpdateNix` (where `prim` and `UpdateNix` sit inside a mounted image).
pub struct Site {
    pub dir: tempfile::TempDir,
    pub base: PathBuf,
    pub apps: PathBuf,
    pub image: PathBuf,
    pub bin: PathBuf,
    pub token: String,
    pub channel: String,
    pub pack: String,
    pub current: String,
}

impl Site {
    pub fn new(channel: &str, pack: &str, current: &str) -> Site {
        let dir = tempfile::Builder::new().prefix("prim-upd-").tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let apps = base.join("apps");
        std::fs::create_dir(&apps).unwrap();
        std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(0o700)).unwrap();
        let image = apps.join(format!("{pack}.AppImage"));
        make_image(&image, pack, channel, current);
        let bin = base.join("mnt/usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(driver(), bin.join("prim-update-driver")).unwrap();
        std::fs::write(bin.join("UpdateNix"), FAKE_UPDATER).unwrap();
        std::fs::set_permissions(bin.join("UpdateNix"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let token = format!("{}-{:x}", std::process::id(), feed::now() as u64 ^ (apps.as_os_str().len() as u64) << 40);
        let s = Site { dir, base, apps, image, bin, token, channel: channel.into(), pack: pack.into(), current: current.into() };
        // What the helper will install, for any version a test might offer.
        s
    }

    /// Prepare the image the stand-in helper installs for `version`.
    pub fn replacement(&self, version: &str) -> PathBuf {
        let p = self.base.join(format!("new-{version}.AppImage"));
        make_image(&p, &self.pack, &self.channel, version);
        p
    }

    pub fn log_path(&self) -> PathBuf {
        self.base.join("apply.log")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.apps.join(format!(".{}.update", self.image.file_name().unwrap().to_string_lossy()))
    }

    /// The helper's log: (event, pid, version, ...).
    pub fn log(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.log_path()).unwrap_or_default().lines().map(|l| l.split_whitespace().map(String::from).collect()).collect()
    }

    pub fn helper_runs(&self) -> usize {
        self.log().iter().filter(|l| l[0] == "begin").count()
    }

    /// The version the image says it is.
    pub fn image_version(&self) -> String {
        image_version(&self.image)
    }

    pub fn args(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = vec![self.bin.join("prim-update-driver").to_string_lossy().to_string(), mode.into()];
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

    /// Start the driver the way `prim` runs: `$APPIMAGE` set to the install, in its own process group.
    pub fn spawn(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> std::process::Child {
        let a = self.args(srv, root, mode, extra);
        let mut cmd = Command::new(&a[0]);
        cmd.args(&a[1..]);
        cmd.env("APPIMAGE", &self.image).env("PRIM_TEST_TOKEN", &self.token).env("FAKE_LOG", self.log_path()).env("FAKE_NEW_IMAGE", self.base.join("new-2.0.0.AppImage"));
        for (k, v) in env {
            if v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd.spawn().unwrap()
    }

    /// Wait for the child, for at most `limit`. When the limit passes, or once the child is done, its
    /// whole process group is killed; output is read by threads that are given a bounded time, so
    /// nothing that inherited the pipes can hold the test past it.
    pub fn wait(&self, mut child: std::process::Child, limit: Duration) -> Run {
        use std::io::Read;
        let t0 = Instant::now();
        let end = t0 + limit;
        let pgid = child.id() as i32;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)].into_iter().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut p = pipe;
                let _ = p.read_to_end(&mut buf);
                let _ = tx.send(String::from_utf8_lossy(&buf).to_string());
            });
        }
        drop(tx);
        let mut out = String::new();
        let code = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st.code().unwrap_or(-1);
            }
            if Instant::now() > end {
                out.push_str("TEST-TIMEOUT\n");
                kill_group(pgid);
                let _ = child.wait();
                break -2;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        kill_group(pgid);
        let until = Instant::now() + Duration::from_secs(3);
        let mut got = 0;
        while got < 2 {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(s) => {
                    out.push_str(&s);
                    got += 1;
                }
                Err(_) => break,
            }
        }
        Run { out, code, elapsed: t0.elapsed() }
    }

    pub fn run(&self, srv: &Server, root: &Path, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> Run {
        let c = self.spawn(srv, root, mode, extra, env);
        self.wait(c, Duration::from_secs(60))
    }

    /// `update` against `srv` with this root, with the install's own environment.
    pub fn update(&self, srv: &Server, root: &[u8]) -> Run {
        let r = self.write_root("root.json", root);
        self.run(srv, &r, "update", &[], &[])
    }

    pub fn check(&self, srv: &Server, root: &[u8]) -> Run {
        let r = self.write_root("root.json", root);
        self.run(srv, &r, "update", &["--check"], &[])
    }

    /// Processes still carrying this site's token in their environment.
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
                v.push(pid);
            }
        }
        v
    }

    /// The names inside the state directory.
    pub fn state_names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.state_dir()).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    /// The directory of the committed generation, if there is one.
    pub fn generation(&self) -> Option<PathBuf> {
        let name = std::fs::read_to_string(self.state_dir().join("tuf.current")).ok()?;
        Some(self.state_dir().join(name.trim()))
    }

    /// `signed.version` of a saved metadata file in the committed generation.
    pub fn saved(&self, name: &str) -> Option<u64> {
        let b = std::fs::read(self.generation()?.join(name)).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
        v["signed"]["version"].as_u64()
    }

    pub fn saved_bytes(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.generation()?.join(name)).ok()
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

fn kill_group(pgid: i32) {
    // SAFETY: signalling the group this test created for the child; a stale group id is harmless.
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
}

/// The version the manifest inside an image says it is.
pub fn image_version(p: &Path) -> String {
    use std::io::Read;
    let f = std::io::BufReader::new(std::fs::File::open(p).unwrap());
    let fs = backhand::FilesystemReader::from_reader_with_offset(f, 4096).unwrap();
    for n in fs.files() {
        if n.fullpath == Path::new("/usr/bin/sq.version") {
            if let backhand::InnerNode::File(file) = &n.inner {
                let mut s = String::new();
                fs.file(file).reader().read_to_string(&mut s).unwrap();
                let a = s.find("<version>").unwrap() + 9;
                let b = s.find("</version>").unwrap();
                return s[a..b].to_string();
            }
        }
    }
    panic!("no manifest in {p:?}")
}

/// A feed served from a fresh directory.
pub fn serve(feed: &mut Feed) -> (Server, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    feed.write(d.path());
    (Server::start(d.path().to_path_buf()), d)
}
