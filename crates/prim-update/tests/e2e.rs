//! End to end with the real parts: an AppImage made by the real `vpk`, the real Velopack apply
//! helper inside it, and the real runtime, updating from 1.0.0 to 2.0.0 and restarting into 2.0.0.
//! The app is a small shell wrapper around the test driver; the feed is the same signed TUF feed
//! the other tests serve, with the package `vpk` made.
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
out=$("$d/prim-update-driver" start --root "$d/root.json" --feed "$(cat "$d/feed.txt")" --channel beta-linux --pack PrimBeta --current "$ver" --wait-bg 90 2>&1)
echo "$out" >> "$E2E_LOG"
case "$out" in
  *applied=none*) ;;
  *applied=*) echo "RESTART" >> "$E2E_LOG"; unset E2E_FAKE_APPIMAGE; exec "$APPIMAGE" ;;
esac
echo "RUNNING $ver" >> "$E2E_LOG"
"#;

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().expect("spawn");
    let s = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{:?} failed:\n{s}", cmd);
    s
}

fn pack(vpk: &Path, work: &Path, version: &str, feed_url: &str, root: &[u8]) -> (PathBuf, PathBuf) {
    let dir = work.join(format!("pack-{version}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("prim"), WRAPPER).unwrap();
    std::fs::set_permissions(dir.join("prim"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::copy(driver(), dir.join("prim-update-driver")).unwrap();
    std::fs::write(dir.join("version.txt"), version).unwrap();
    std::fs::write(dir.join("feed.txt"), feed_url).unwrap();
    std::fs::write(dir.join("root.json"), root).unwrap();
    let out = work.join(format!("out-{version}"));
    let log = run(Command::new("dotnet").arg(vpk).args(["[linux]", "pack", "--packId", "PrimBeta", "--packTitle", "e2e", "--packVersion", version, "--packDir"]).arg(&dir).args(["--mainExe", "prim", "--channel", "beta-linux", "--runtime", "linux-x64", "--outputDir"]).arg(&out).arg("--yes"));
    eprintln!("vpk {version}:\n{log}");
    let find = |ext: &str| -> PathBuf {
        let mut v: Vec<PathBuf> = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(ext)).collect();
        v.sort();
        v.into_iter().find(|p| !p.to_string_lossy().contains("delta")).unwrap_or_else(|| panic!("no {ext} in {out:?}"))
    };
    (find(".AppImage"), find("-full.nupkg"))
}

fn launch(image: &Path, log: &Path, fake: Option<&Path>) -> String {
    let mut c = Command::new(image);
    c.env("APPIMAGE_EXTRACT_AND_RUN", "1").env("E2E_LOG", log).env_remove("APPDIR").env_remove("APPIMAGE");
    if let Some(f) = fake {
        c.env("E2E_FAKE_APPIMAGE", f);
    }
    c.stdin(Stdio::null());
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let t0 = std::time::Instant::now();
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            let mut s = String::new();
            use std::io::Read;
            child.stdout.take().unwrap().read_to_string(&mut s).unwrap();
            child.stderr.take().unwrap().read_to_string(&mut s).unwrap();
            return format!("exit {st}\n{s}");
        }
        if t0.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            panic!("the AppImage did not finish in 180 s");
        }
        std::thread::sleep(Duration::from_millis(100));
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
    let mut f = Feed::new(&["beta-linux"]);
    let root = f.root_bytes();
    let site = tempfile::tempdir().unwrap();
    f.write(site.path());
    let srv = Server::start(site.path().to_path_buf());
    let (img1, _pkg1) = pack(&vpk, &w, "1.0.0", &srv.url, &root);
    let (_img2, pkg2) = pack(&vpk, &w, "2.0.0", &srv.url, &root);

    // What Velopack wrote inside the package is what the updater must agree with.
    let emb = prim_update::package::read_embedded(&pkg2).expect("the real package has a readable manifest");
    eprintln!("embedded: {emb:?}");
    assert_eq!((emb.id.as_str(), emb.version.as_str()), ("PrimBeta", "2.0.0"));

    let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
    p.bytes = std::fs::read(&pkg2).unwrap();
    p.file = Some("PrimBeta-2.0.0-full.nupkg".into());
    f.packages.push(p);
    f.publish(2);
    f.write(site.path());

    // Install 1.0.0 the way a friend has it: one file in a private directory.
    let apps = w.join("apps");
    std::fs::create_dir(&apps).unwrap();
    std::fs::set_permissions(&apps, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let image = apps.join("PrimBeta.AppImage");
    std::fs::copy(&img1, &image).unwrap();
    let other = w.join("other.AppImage");
    std::fs::copy(&img1, &other).unwrap();
    let log = w.join("e2e.log");

    // First start: runs 1.0.0, finds and stages 2.0.0, installs nothing.
    let out = launch(&image, &log, None);
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(text.contains("RUNNING 1.0.0"), "first run:\n{out}\n{text}");
    assert!(text.contains("BACKGROUND ok Staged"), "the update was not staged:\n{out}\n{text}");
    let before = std::fs::read(&image).unwrap();

    // Another copy named as the install to replace: refused, nothing changes anywhere.
    let before_other = std::fs::read(&other).unwrap();
    let out = launch(&image, &log, Some(&other));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("RESTART"), "a wrong claim restarted something:\n{out}\n{text}");
    assert!(text.matches("RUNNING 1.0.0").count() >= 2, "{out}\n{text}");
    assert!(before == std::fs::read(&image).unwrap() && before_other == std::fs::read(&other).unwrap(), "an image changed");

    // Second start: applies the staged package with the real helper, restarts, and runs 2.0.0.
    let out = launch(&image, &log, None);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("RESTART"), "no update was applied:\n{out}\n{text}");
    assert!(text.contains("RUNNING 2.0.0"), "did not restart into 2.0.0:\n{out}\n{text}");
    assert!(before != std::fs::read(&image).unwrap(), "the image on disk did not change");
    assert!(before_other == std::fs::read(&other).unwrap(), "the other copy changed");
}
