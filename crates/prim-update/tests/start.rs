//! A slow or broken feed never delays or blocks starting the app.

mod common;

use common::*;
use std::time::Duration;

fn site() -> Site {
    Site::new("beta-linux", "PrimBeta", "1.0.0")
}

fn feed() -> (Server, tempfile::TempDir, Vec<u8>) {
    let mut f = Feed::new(&["beta-linux"]);
    f.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
    let root = f.root_bytes();
    let (srv, d) = serve(&mut f);
    (srv, d, root)
}

fn started_ms(out: &Run) -> u128 {
    let l = out.out.lines().find(|l| l.starts_with("STARTED")).unwrap_or_else(|| panic!("no STARTED line: {}", out.out));
    l.split("ms=").nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap()
}

/// Start returns well inside this; the bound is loose on purpose (a loaded CI host) and far below
/// every timeout the faults below run into.
const START_LIMIT_MS: u128 = 1500;

#[test]
fn a_trickling_feed_does_not_delay_start() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    srv.rule("metadata/", Behavior::Trickle(1, Duration::from_millis(400)));
    let out = s.run(&srv, &r, "start", &["--wait-bg", "30", "--meta-ms", "2000", "--overall-ms", "8000"], &[]);
    assert!(started_ms(&out) < START_LIMIT_MS, "{}", out.out);
    assert!(out.has("BACKGROUND err"), "the check should have given up: {}", out.out);
    assert!(s.staged().is_empty());
    assert!(s.leftover_after_grace().is_empty(), "left running: {:?}", s.leftover());
}

#[test]
fn a_hanging_feed_does_not_delay_start_and_ends_at_the_deadline() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    srv.rule("", Behavior::Hang);
    let out = s.run(&srv, &r, "start", &["--wait-bg", "30", "--meta-ms", "60000", "--overall-ms", "1500"], &[]);
    assert!(started_ms(&out) < START_LIMIT_MS, "{}", out.out);
    assert!(out.has("BACKGROUND err Timeout"), "{}", out.out);
    assert!(out.elapsed < Duration::from_secs(10), "{:?}", out.elapsed);
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn a_slow_package_does_not_delay_start_and_leaves_nothing_behind() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    srv.rule("targets/", Behavior::Trickle(256, Duration::from_millis(300)));
    let out = s.run(&srv, &r, "start", &["--wait-bg", "30", "--pkg-ms", "60000", "--overall-ms", "2500"], &[]);
    assert!(started_ms(&out) < START_LIMIT_MS, "{}", out.out);
    assert!(out.has("BACKGROUND err Timeout"), "{}", out.out);
    assert!(s.staged().is_empty(), "{:?}", s.staged());
    // The abandoned download removed its own scratch directory (before any later run could do it).
    let work = || -> Vec<String> { std::fs::read_dir(s.state_dir()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("work.")).collect() };
    assert!(work().is_empty(), "{:?}", work());
    // ... and left no lock in the way: a normal run works.
    srv.clear_rules();
    let out = s.run(&srv, &r, "check", &[], &[]);
    assert!(out.has("OUTCOME Staged"), "{}", out.out);
    assert!(work().is_empty(), "{:?}", work());
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn a_feed_that_is_not_there_or_is_garbage_does_not_delay_start() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    srv.rule("metadata/", Behavior::Replace(b"<html>bad gateway</html>".to_vec()));
    let out = s.run(&srv, &r, "start", &["--wait-bg", "20"], &[]);
    assert!(started_ms(&out) < START_LIMIT_MS, "{}", out.out);
    assert!(out.has("BACKGROUND err"), "{}", out.out);
    // Nothing listening at all.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let c = {
        let mut a = s.args(&srv, &r, "start", &["--wait-bg", "20"]);
        let i = a.iter().position(|x| x == "--feed").unwrap();
        a[i + 1] = format!("http://127.0.0.1:{dead}/feed/");
        let mut cmd = std::process::Command::new(&s.image);
        cmd.args(["-c", "\"$@\"; rc=$?; exit $rc", "sh"]).args(a);
        cmd.env("APPIMAGE", &s.image).env("APPDIR", &s.appdir).env("PRIM_TEST_TOKEN", &s.token).env("FAKE_LOG", s.log_path());
        cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        cmd.spawn().unwrap()
    };
    let out = s.wait(c, Duration::from_secs(60));
    assert!(started_ms(&out) < START_LIMIT_MS, "{}", out.out);
    assert!(out.has("BACKGROUND err Unreachable"), "{}", out.out);
}

#[test]
fn a_program_that_is_not_an_installed_copy_starts_without_comment() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    let c = s.spawn_plain(&srv, &r, "start", &["--wait-bg", "5"], &[]);
    let out = s.wait(c, Duration::from_secs(30));
    assert!(out.has("STARTED") && out.has("applied=none"), "{}", out.out);
    assert!(!out.has("BACKGROUND"), "{}", out.out);
    assert!(!out.out.contains("not checking"), "{}", out.out);
}

fn wait_for(srv: &Server, prefix: &str) {
    let end = std::time::Instant::now() + Duration::from_secs(15);
    while !srv.requests().iter().any(|p| p.starts_with(prefix)) {
        assert!(std::time::Instant::now() < end, "the first launch never started its download");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A second launch while another launcher is downloading: it neither waits for that download nor
/// downloads the same package a second time.
#[test]
fn a_second_launch_does_not_wait_for_another_launchers_download() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    srv.rule("targets/", Behavior::Trickle(256, Duration::from_millis(400)));
    let a = s.spawn(&srv, &r, "start", &["--wait-bg", "60", "--pkg-ms", "60000"], &[]);
    wait_for(&srv, "targets/");
    let out = s.run(&srv, &r, "start", &["--wait-bg", "20"], &[]);
    assert!(started_ms(&out) < START_LIMIT_MS, "{}", out.out);
    assert!(out.has("BACKGROUND ok Busy"), "{}", out.out);
    let first = s.wait(a, Duration::from_secs(60));
    assert!(first.has("BACKGROUND ok Staged"), "{}", first.out);
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn a_hanging_apply_at_start_ends_within_the_start_bound() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &[], &[]).has("Staged"));
    let out = s.run(&srv, &r, "start", &["--start-apply-ms", "1500", "--apply-ms", "600000", "--wait-bg", "0"], &[("FAKE_HANG", "1")]);
    assert!(started_ms(&out) < 4000, "start was held up by the helper: {}", out.out);
    assert!(out.has("applied=none"), "{}", out.out);
    assert!(s.leftover_after_grace().is_empty(), "{:?}", s.leftover());
}

#[test]
fn a_failing_apply_is_tried_three_times_and_then_given_up_on() {
    let s = site();
    let (srv, _d, root) = feed();
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &[], &[]).has("Staged"));
    let fails = |s: &Site| s.log().iter().filter(|e| e.0 == "fail").count();
    for n in 1..=3 {
        let out = s.run(&srv, &r, "start", &["--wait-bg", "0"], &[("FAKE_FAIL", "1")]);
        assert!(out.has("applied=none") && out.has("could not install"), "{n}: {}", out.out);
        assert_eq!(fails(&s), n, "{n}");
    }
    // The fourth start does not run the helper again; it says it has given up, and clears the stage.
    let out = s.run(&srv, &r, "start", &["--wait-bg", "0"], &[("FAKE_FAIL", "1")]);
    assert_eq!(fails(&s), 3, "{}", out.out);
    assert!(out.has("giving up"), "{}", out.out);
    assert!(s.staged().is_empty(), "{:?}", s.staged());
    // The same package is not staged again; a newer one is.
    assert!(s.run(&srv, &r, "check", &[], &[]).has("UpToDate"));
}
