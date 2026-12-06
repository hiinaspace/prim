//! Replacing the install: one updater at a time per install, never backwards, bounded in time,
//! and nothing left running afterwards.

mod common;

use common::*;
use std::time::Duration;

fn site() -> Site {
    Site::new("beta-linux", "PrimBeta", "1.0.0")
}

fn feed(version: &str) -> (Server, tempfile::TempDir, Vec<u8>) {
    let mut f = Feed::new(&["beta-linux"]);
    f.packages.push(Pkg::new("beta-linux", "PrimBeta", version));
    let root = f.root_bytes();
    let (srv, d) = serve(&mut f);
    (srv, d, root)
}

fn applied(s: &Site) -> Vec<String> {
    s.log().into_iter().filter(|e| e.0 == "end").map(|e| e.2).collect()
}

#[test]
fn a_staged_update_is_applied_at_the_next_start_without_the_network() {
    let s = site();
    let (srv, _d, root) = feed("2.0.0");
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &[], &[]).has("Staged"));
    assert!(s.log().is_empty(), "checking must not install");
    // The feed has gone away: the staged package installs anyway, and quickly.
    srv.rule("", Behavior::Hang);
    let out = s.run(&srv, &r, "start", &["--wait-bg", "0"], &[]);
    assert!(out.has("applied=2.0.0"), "{}", out.out);
    assert_eq!(applied(&s), vec!["2.0.0"]);
    assert_eq!(s.image_version(), "2.0.0");
    assert!(s.staged().is_empty(), "{:?}", s.staged());
    assert!(std::fs::read_to_string(s.state_dir().join("installed.json")).unwrap().contains("2.0.0"));
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn an_updater_that_hangs_is_stopped_with_everything_it_started() {
    let s = site();
    let (srv, _d, root) = feed("2.0.0");
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &[], &[]).has("Staged"));
    let before = std::fs::read(&s.image).unwrap();
    let out = s.run(&srv, &r, "apply", &["--apply-ms", "700"], &[("FAKE_HANG", "1")]);
    assert!(out.has("ERROR Timeout"), "{}", out.out);
    assert!(out.elapsed < Duration::from_secs(20), "{:?}", out.elapsed);
    assert!(s.leftover_after_grace().is_empty(), "left running: {:?}", s.leftover());
    assert!(before == std::fs::read(&s.image).unwrap(), "the image changed");
    assert_eq!(s.staged().len(), 2, "the staged package is kept for the next start");
    assert!(!s.state_dir().join("installed.json").exists());
}

#[test]
fn a_failing_updater_is_reported_and_changes_nothing() {
    let s = site();
    let (srv, _d, root) = feed("2.0.0");
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &[], &[]).has("Staged"));
    let out = s.run(&srv, &r, "apply", &[], &[("FAKE_FAIL", "1")]);
    assert!(out.has("ERROR Apply"), "{}", out.out);
    assert!(!s.state_dir().join("installed.json").exists());
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn a_staged_file_changed_after_verification_is_not_installed() {
    let s = site();
    let (srv, _d, root) = feed("2.0.0");
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &[], &[]).has("Staged"));
    let p = s.state_dir().join("stage/PrimBeta-2.0.0-full.nupkg");
    let mut b = std::fs::read(&p).unwrap();
    b[10] ^= 0xff;
    std::fs::write(&p, b).unwrap();
    let out = s.run(&srv, &r, "apply", &[], &[]);
    assert!(out.has("ERROR Package"), "{}", out.out);
    assert!(s.log().is_empty(), "the helper was run on a changed file");
    assert!(s.staged().is_empty(), "the bad file was kept");
}

/// Two programs of one install, each with its own cache root, update at once. Both trust the same
/// root; the second has a newer feed with a newer package.
#[test]
fn two_updaters_of_one_install_never_overlap_and_never_go_backwards() {
    for round in 0..4 {
        let s = site();
        let mut fa = Feed::new(&["beta-linux"]);
        fa.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
        let root = fa.root_bytes();
        let mut fb = fa.clone();
        fb.packages = vec![Pkg::new("beta-linux", "PrimBeta", "10.0.0")];
        fb.publish(2);
        let (srv_a, _da) = serve(&mut fa);
        let (srv_b, _db) = serve(&mut fb);
        let r = s.write_root("root.json", &root);
        let slow = [("FAKE_SLEEP", "0.6")];
        let a = s.spawn(&srv_a, &r, "update", &[], &slow);
        if round % 2 == 1 {
            std::thread::sleep(Duration::from_millis(30));
        }
        let b = s.spawn(&srv_b, &r, "update", &[], &slow);
        let out_a = s.wait(a, Duration::from_secs(60));
        let out_b = s.wait(b, Duration::from_secs(60));
        // A program that started before the image changed refuses to replace the new image (it is
        // not the file it started from); the next start of the newer program catches up.
        assert!(out_b.code == 0 || out_b.has("ERROR Identity the AppImage changed"), "round {round}: {}", out_b.out);
        let again = s.run(&srv_b, &r, "update", &[], &slow);
        assert!(again.code == 0, "round {round}: {}", again.out);
        let log = s.log();
        // The order signal: begin/end pairs from the stand-in helper, with its own timestamps.
        let mut open: Option<String> = None;
        let mut versions = Vec::new();
        for (ev, pid, ver, _t) in &log {
            match ev.as_str() {
                "begin" => {
                    assert!(open.is_none(), "round {round}: two helpers at once:\n{log:?}\nA: {}\nB: {}", out_a.out, out_b.out);
                    open = Some(pid.clone());
                }
                "end" => {
                    assert_eq!(open.take().as_deref(), Some(pid.as_str()), "round {round}: {log:?}");
                    versions.push(semver_key(ver));
                }
                other => panic!("unexpected {other}"),
            }
        }
        assert!(!versions.is_empty(), "round {round}: nothing was installed\nA: {}\nB: {}", out_a.out, out_b.out);
        assert!(versions.windows(2).all(|w| w[0] < w[1]), "round {round}: went backwards: {log:?}");
        // Whatever the order, the newer feed's program finishes cleanly and its package is what ends
        // up installed; the older feed's program either installed first or found it was behind.
        let last = log.iter().rev().find(|e| e.0 == "end").unwrap().2.clone();
        assert_eq!(last, "10.0.0", "round {round}: {log:?}\nA: {}\nB: {}", out_a.out, out_b.out);
        assert!(out_a.code == 0 || out_a.has("ERROR Behind") || out_a.has("ERROR State"), "round {round}: {}", out_a.out);
        assert_eq!(s.image_version(), last, "round {round}");
        assert!(s.leftover_after_grace().is_empty(), "round {round}: {:?}", s.leftover());
    }
}

fn semver_key(v: &str) -> (u64, u64, u64) {
    let p: Vec<u64> = v.split('.').map(|x| x.parse().unwrap()).collect();
    (p[0], p[1], p[2])
}

/// The older program arrives after the newer one has been installed, from another cache root.
#[test]
fn a_late_older_updater_does_not_replace_a_newer_install() {
    let s = site();
    let (srv_b, _db, root_b) = feed("10.0.0");
    let rb = s.write_root("root-b.json", &root_b);
    assert!(s.run(&srv_b, &rb, "update", &[], &[]).has("Updated"));
    assert_eq!(s.image_version(), "10.0.0");
    let (srv_a, _da, root_a) = feed("2.0.0");
    let ra = s.write_root("root-a.json", &root_a);
    let out = s.run(&srv_a, &ra, "update", &[], &[]);
    assert!(out.has("UpToDate"), "{}", out.out);
    assert_eq!(applied(&s), vec!["10.0.0"], "{:?}", s.log());
    assert_eq!(s.image_version(), "10.0.0");
}

#[test]
fn a_package_that_is_not_newer_than_the_running_version_is_not_staged() {
    let s = Site::new("beta-linux", "PrimBeta", "2.0.0");
    let (srv, _d, root) = feed("2.0.0");
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "check", &[], &[]);
    assert!(out.has("UpToDate"), "{}", out.out);
    assert!(s.staged().is_empty());
}
