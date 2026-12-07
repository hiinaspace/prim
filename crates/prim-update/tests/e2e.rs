//! End to end with the real parts: an AppImage made by the real `vpk`, the real Velopack apply
//! helper inside it, and the real runtime, updating from 1.0.0 to 2.0.0 and restarting into 2.0.0.
//! The app is a small shell wrapper around the test driver, which starts the update in the background
//! the way `prim play` does and waits for it; the feed is the `releases.beta-linux.json` that `vpk`
//! wrote, unchanged, with a detached signature made here by a throwaway key.
//!
//! Needs dotnet, `vpk` 1.2.0 and squashfs-tools, so it only runs when asked for:
//!   PRIM_E2E_VPK=<path to vpk.dll> cargo test -p prim-update --test e2e -- --ignored
//! The AppImage runs with `--appimage-extract-and-run` semantics (`APPIMAGE_EXTRACT_AND_RUN=1`):
//! a CI runner has no /dev/fuse, so the FUSE mount itself is not exercised here.

mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const WRAPPER: &str = r#"#!/bin/sh
d=$(cd "$(dirname "$0")" && pwd)
ver=$(cat "$d/version.txt")
APPIMAGE="${E2E_FAKE_APPIMAGE:-$APPIMAGE}"
export APPIMAGE
out=$("$d/prim-update-driver" start --keys "$d/keys.txt" --feed "$(cat "$d/feed.txt")" --channel beta-linux --pack PrimBeta --current "$ver" --wait-bg 90 2>&1)
echo "$out" >> "$E2E_LOG"
echo "RUNNING $ver" >> "$E2E_LOG"
"#;

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().expect("spawn");
    let s = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{:?} failed:\n{s}", cmd);
    s
}

fn pack(vpk: &Path, work: &Path, version: &str, feed_url: &str, keys: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = work.join(format!("pack-{version}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("prim"), WRAPPER).unwrap();
    std::fs::set_permissions(dir.join("prim"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::copy(driver(), dir.join("prim-update-driver")).unwrap();
    std::fs::write(dir.join("version.txt"), version).unwrap();
    std::fs::write(dir.join("feed.txt"), feed_url).unwrap();
    std::fs::write(dir.join("keys.txt"), keys).unwrap();
    let out = work.join(format!("out-{version}"));
    let log = run(Command::new("dotnet").arg(vpk).args(["[linux]", "pack", "--packId", "PrimBeta", "--packTitle", "e2e", "--packVersion", version, "--packDir"]).arg(&dir).args(["--mainExe", "prim", "--channel", "beta-linux", "--runtime", "linux-x64", "--outputDir"]).arg(&out).arg("--yes"));
    eprintln!("vpk {version}:\n{log}");
    let find = |ext: &str| -> PathBuf {
        let mut v: Vec<PathBuf> = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(ext)).collect();
        v.sort();
        v.into_iter().find(|p| !p.to_string_lossy().contains("delta")).unwrap_or_else(|| panic!("no {ext} in {out:?}"))
    };
    (find(".AppImage"), find("-full.nupkg"), out)
}

/// Run the AppImage to completion in its own process group. The group is killed at the end or at the
/// limit, and output is read by threads that are given a bounded time, so nothing that inherited the
/// pipes can hold the test.
fn launch(image: &Path, log: &Path, fake: Option<&Path>, token: &str) -> String {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(image);
    c.env("APPIMAGE_EXTRACT_AND_RUN", "1").env("PRIM_TEST_TOKEN", token).env("E2E_LOG", log).env_remove("APPDIR").env_remove("APPIMAGE");
    if let Some(f) = fake {
        c.env("E2E_FAKE_APPIMAGE", f);
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = c.spawn().unwrap();
    let pgid = child.id() as i32;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)].into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let mut p = pipe;
            let _ = p.read_to_end(&mut b);
            let _ = tx.send(String::from_utf8_lossy(&b).to_string());
        });
    }
    drop(tx);
    let t0 = std::time::Instant::now();
    let mut head = String::new();
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            head = format!("exit {st}\n");
            break;
        }
        if t0.elapsed() > Duration::from_secs(180) {
            head = "TIMEOUT: the AppImage did not finish in 180 s\n".into();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // SAFETY: the group this function created.
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
    let _ = child.wait();
    // The helper runs in a group of its own: whatever else carries the token dies too.
    Reaper(token.to_string()).kill();
    let until = std::time::Instant::now() + Duration::from_secs(3);
    let mut out = head;
    for _ in 0..2 {
        match rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
            Ok(s) => out.push_str(&s),
            Err(_) => break,
        }
    }
    assert!(!out.starts_with("TIMEOUT"), "{out}");
    out
}

/// Publish what `vpk` made for one version as the feed: its own feed file and package, unchanged,
/// plus a signature by `key` in the channel's namespace (or none).
fn publish(vpk_out: &Path, site: &Path, key: Option<&Key>) {
    for e in std::fs::read_dir(site).unwrap().flatten() {
        let _ = std::fs::remove_file(e.path());
    }
    for e in std::fs::read_dir(vpk_out).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n == "releases.beta-linux.json" || (n.ends_with("-full.nupkg") && !n.contains("delta")) {
            std::fs::copy(e.path(), site.join(&n)).unwrap();
        }
    }
    let feed = std::fs::read(site.join("releases.beta-linux.json")).expect("vpk wrote the channel feed");
    if let Some(k) = key {
        std::fs::write(site.join("releases.beta-linux.json.sig"), k.sign("prim-release:PrimBeta:beta-linux", &feed)).unwrap();
    }
}

#[test]
#[ignore = "needs dotnet, vpk 1.2.0 and squashfs-tools; run with PRIM_E2E_VPK set"]
fn a_real_appimage_updates_to_the_next_version_and_restarts_into_it() {
    let Some(vpk) = std::env::var_os("PRIM_E2E_VPK") else {
        eprintln!("PRIM_E2E_VPK is not set; not run");
        return;
    };
    let vpk = PathBuf::from(vpk);
    let work = tempfile::Builder::new().prefix("prim-e2e-").tempdir().unwrap();
    let w = work.path().canonicalize().unwrap();
    let token = format!("e2e-{}-{}", std::process::id(), w.display().to_string().len());
    let _reaper = Reaper(token.clone());
    let key = Key::new();
    let stranger = Key::new();
    let site = tempfile::tempdir().unwrap();
    let srv = Server::start(site.path().to_path_buf());
    let keys = format!("{}\n", key.public_line());
    let (img1, _pkg1, _out1) = pack(&vpk, &w, "1.0.0", &srv.url, &keys);
    let (img2, pkg2, out2) = pack(&vpk, &w, "2.0.0", &srv.url, &keys);

    // What Velopack wrote inside the package is what the updater must agree with.
    let emb = prim_update::package::read_nupkg(&pkg2).expect("the real package has a readable manifest");
    eprintln!("embedded: {emb:?}");
    assert_eq!((emb.id.as_str(), emb.version.to_string().as_str(), emb.channel.as_str()), ("PrimBeta", "2.0.0", "beta-linux"));
    eprintln!("feed vpk wrote:\n{}", std::fs::read_to_string(out2.join("releases.beta-linux.json")).unwrap());

    // Install 1.0.0 the way a friend has it: one file in a private directory.
    let apps = w.join("apps");
    std::fs::create_dir(&apps).unwrap();
    std::fs::set_permissions(&apps, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let image = apps.join("PrimBeta.AppImage");
    std::fs::copy(&img1, &image).unwrap();
    // Another file that says it is a different build (2.0.0): named as the install to replace by a
    // stale or inherited $APPIMAGE, it must be refused whoever runs.
    let other = w.join("other.AppImage");
    std::fs::copy(&img2, &other).unwrap();
    let log = w.join("e2e.log");
    let before = std::fs::read(&image).unwrap();
    let before_other = std::fs::read(&other).unwrap();

    publish(&out2, site.path(), Some(&key));
    let out = launch(&image, &log, Some(&other), &token);
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(text.contains("RUNNING 1.0.0"), "{out}\n{text}");
    assert!(text.contains("BACKGROUND err Identity"), "a wrong claim was not refused:\n{out}\n{text}");
    assert!(before == std::fs::read(&image).unwrap() && before_other == std::fs::read(&other).unwrap(), "an image changed");

    let fetched = srv.requests().iter().filter(|r| r.ends_with(".nupkg")).count();
    // An unsigned feed, and a feed signed by a key this build does not trust, change nothing: no
    // package is fetched, no helper runs.
    for (what, signer) in [("unsigned", None), ("wrongly signed", Some(&stranger))] {
        publish(&out2, site.path(), signer);
        let _ = std::fs::remove_file(&log);
        let out = launch(&image, &log, None, &token);
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(text.contains("BACKGROUND err Signature"), "{what}: the feed was not refused:\n{out}\n{text}");
        assert!(before == std::fs::read(&image).unwrap(), "{what}: the image changed");
        assert_eq!(srv.requests().iter().filter(|r| r.ends_with(".nupkg")).count(), fetched, "{what}: a package was requested: {:?}", srv.requests());
    }

    // The signed feed: the app starts at once and the update runs in the background, the real helper
    // replaces the image, and the next start runs 2.0.0.
    publish(&out2, site.path(), Some(&key));
    let _ = std::fs::remove_file(&log);
    let out = launch(&image, &log, None, &token);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("BACKGROUND ok Installed"), "the update was not installed:\n{out}\n{text}");
    assert!(before != std::fs::read(&image).unwrap(), "the image on disk did not change");
    assert!(before_other == std::fs::read(&other).unwrap(), "the other copy changed");
    let out = launch(&image, &log, None, &token);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("RUNNING 2.0.0"), "did not start into 2.0.0:\n{out}\n{text}");
    // The new build, started again, finds nothing newer.
    assert!(text.contains("BACKGROUND ok UpToDate"), "{out}\n{text}");
}
