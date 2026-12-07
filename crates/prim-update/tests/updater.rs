//! The updater end to end with real processes, a real HTTP server, throwaway keys, a stand-in for
//! Velopack's helper and installs whose "AppImage" carries a real squashfs manifest. Each test names
//! the scenario it covers; the ones from the second outside check (dist-d3-check2) say so.

mod common;

use common::feed::at;
use common::*;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

const INSTALLED2: &str = "OUTCOME Installed(Version { major: 2";

fn site() -> Site {
    let s = Site::new("beta-linux", "PrimBeta", "1.0.0");
    s.replacement("2.0.0");
    s
}

fn good() -> Feed {
    let mut f = Feed::new(&["beta-linux", "try"]);
    f.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
    f
}

fn on_disk(f: &mut Feed) -> (Server, tempfile::TempDir, Vec<u8>) {
    let root = f.root_bytes();
    let (srv, d) = serve(f);
    (srv, d, root)
}

fn mkfifo(p: &Path) {
    let c = CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: mkfifo on a valid C string.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {p:?}");
}

/// Everything in the committed generation, to compare before and after.
fn generation(s: &Site) -> (Option<String>, Vec<(String, Vec<u8>)>) {
    let ptr = std::fs::read_to_string(s.state_dir().join("tuf.current")).ok();
    let mut files = Vec::new();
    if let Some(g) = s.generation() {
        for e in std::fs::read_dir(g).into_iter().flatten().flatten() {
            files.push((e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap_or_default()));
        }
    }
    files.sort();
    (ptr, files)
}

fn target_requests(srv: &Server) -> usize {
    srv.requests().iter().filter(|r| r.contains("targets/")).count()
}

// ---- the protocol ----

#[test]
fn a_newer_signed_package_is_verified_in_this_run_and_handed_over_once() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.update(&srv, &root);
    assert!(r.has(INSTALLED2), "{}", r.out);
    assert_eq!(s.image_version(), "2.0.0");
    assert_eq!(s.helper_runs(), 1);
    assert!(s.generation().is_some(), "the successful check was not saved");
    assert!(s.leftover().is_empty(), "{:?}", s.leftover());
    // The old process, still running 1.0.0, finds the destination already updated and does nothing.
    let again = s.update(&srv, &root);
    assert!(again.has("ERROR Identity") && again.has("start Prim again"), "{}", again.out);
    assert_eq!(s.helper_runs(), 1);
}

#[test]
fn check_only_reports_and_downloads_and_installs_nothing() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.check(&srv, &root);
    assert!(r.has("OUTCOME Available(Version { major: 2"), "{}", r.out);
    assert_eq!(target_requests(&srv), 0);
    assert_eq!(s.helper_runs(), 0);
    assert_eq!(s.image_version(), "1.0.0");
}

#[test]
fn nothing_newer_is_no_update_and_never_a_downgrade() {
    for offered in ["1.0.0", "0.9.0"] {
        let s = site();
        let mut f = Feed::new(&["beta-linux"]);
        f.packages.push(Pkg::new("beta-linux", "PrimBeta", offered));
        let (srv, _d, root) = on_disk(&mut f);
        let r = s.update(&srv, &root);
        assert!(r.has("OUTCOME UpToDate"), "{offered}: {}", r.out);
        assert_eq!(s.helper_runs(), 0);
        assert_eq!(target_requests(&srv), 0);
    }
}

#[test]
fn starting_never_waits_for_the_feed_or_reads_update_state() {
    // Launch path: the app starts at once even when the feed never answers and the saved state is
    // damaged (a FIFO would hang any reader that did not open it carefully).
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.update(&srv, &root).has(INSTALLED2));
    let ptr = s.state_dir().join("tuf.current");
    std::fs::remove_file(&ptr).unwrap();
    mkfifo(&ptr);
    srv.rule("", Behavior::Hang);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "start", &[], &[]);
    assert!(out.has("STARTED"), "{}", out.out);
    let ms: u128 = out.out.split("ms=").nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap();
    assert!(ms < 500, "start took {ms} ms");
}

#[test]
fn the_background_run_of_start_installs_for_the_next_start() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "start", &["--wait-bg", "30"], &[]);
    assert!(out.has("BACKGROUND ok Installed"), "{}", out.out);
    assert_eq!(s.image_version(), "2.0.0");
}

#[test]
fn a_second_updater_skips_and_never_waits() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let first = s.spawn(&srv, &r, "update", &[], &[("FAKE_SLEEP", "3")]);
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while s.helper_runs() == 0 {
        assert!(std::time::Instant::now() < end, "the first run never reached the helper");
        std::thread::sleep(Duration::from_millis(20));
    }
    let second = s.run(&srv, &r, "update", &[], &[]);
    assert!(second.has("OUTCOME Busy"), "{}", second.out);
    assert!(second.elapsed < Duration::from_secs(2), "the second updater waited {:?}", second.elapsed);
    let first = s.wait(first, Duration::from_secs(30));
    assert!(first.has(INSTALLED2), "{}", first.out);
    assert_eq!(s.helper_runs(), 1);
}

// ---- what is downloaded, cached and handed over ----

/// Check 2, "known v3 vs downloaded v2": bytes in the cache authorize nothing. A cached package
/// whose hash is not the freshly selected target's is never handed over.
#[test]
fn a_cached_package_that_is_not_the_selected_target_is_not_used() {
    let s = site();
    let v3 = s.replacement("3.0.0");
    let mut f = Feed::new(&["beta-linux"]);
    f.packages.push(Pkg::new("beta-linux", "PrimBeta", "3.0.0"));
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("Available"));
    // Plant the older, perfectly valid v2 package under the name of v3's hash.
    let cache = s.state_dir().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(&cache, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let sha3 = feed::sha256(&f.packages[0].bytes);
    std::fs::write(cache.join(format!("{sha3}.nupkg")), Pkg::new("beta-linux", "PrimBeta", "2.0.0").bytes).unwrap();
    let r = s.run(&srv, &s.base.join("root.json"), "update", &[], &[("FAKE_NEW_IMAGE", v3.to_str().unwrap())]);
    assert!(r.has("OUTCOME Installed(Version { major: 3"), "{}", r.out);
    assert_eq!(target_requests(&srv), 1, "the planted file was believed instead of downloading");
    let log = s.log();
    assert_eq!(log[0][2], "3.0.0", "the helper was given {:?}", log[0]);
}

#[test]
fn a_package_that_failed_to_install_is_reused_from_the_cache_not_downloaded_again() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let first = s.run(&srv, &r, "update", &[], &[("FAKE_FAIL", "1")]);
    assert!(first.has("ERROR Apply"), "{}", first.out);
    assert_eq!(target_requests(&srv), 1);
    let second = s.run(&srv, &r, "update", &[], &[]);
    assert!(second.has(INSTALLED2), "{}", second.out);
    assert_eq!(target_requests(&srv), 1, "downloaded again");
}

#[test]
fn bytes_that_are_not_what_was_signed_are_never_handed_over() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let mut evil = f.packages[0].bytes.clone();
    *evil.last_mut().unwrap() ^= 1;
    srv.rule("targets/", Behavior::Replace(evil));
    let r = s.update(&srv, &root);
    assert!(r.has("ERROR"), "{}", r.out);
    assert_eq!(s.helper_runs(), 0);
    assert_eq!(s.image_version(), "1.0.0");
    let cached: Vec<_> = std::fs::read_dir(s.state_dir().join("cache")).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".nupkg")).collect();
    assert!(cached.is_empty(), "the bad bytes were kept as a package");
}

#[test]
fn a_package_that_is_not_what_the_signed_entry_says_is_never_handed_over() {
    type Tweak = Box<dyn Fn(&mut Pkg)>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("other pack inside", Box::new(|p| { p.embed_pack = "OtherApp".into(); p.rebuild(); })),
        ("other version inside", Box::new(|p| { p.embed_version = "3.0.0".into(); p.rebuild(); })),
        ("other channel inside", Box::new(|p| { p.embed_channel = Some("other-channel".into()); p.rebuild(); })),
        ("no channel inside", Box::new(|p| { p.embed_channel = None; p.rebuild(); })),
        ("not an archive", Box::new(|p| p.bytes = b"2.0.0\nnot a zip".to_vec())),
    ];
    for (name, tweak) in cases {
        let s = site();
        let mut f = Feed::new(&["beta-linux"]);
        let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
        tweak(&mut p);
        f.packages.push(p);
        let (srv, _d, root) = on_disk(&mut f);
        let r = s.update(&srv, &root);
        assert!(r.has("ERROR Package"), "{name}: {}", r.out);
        assert_eq!(s.helper_runs(), 0, "{name}");
    }
}

/// Check 2: a field that only appears inside a comment, or is missing, is not a field.
#[test]
fn a_manifest_spoofed_with_a_comment_or_missing_its_channel_is_refused() {
    let ns = "xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"";
    let cases = [
        ("channel only in a comment", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version><!-- <channel>beta-linux</channel> --></metadata></package>")),
        ("id only in a comment", format!("<package {ns}><metadata><!-- <id>PrimBeta</id> --><id>OtherApp</id><version>2.0.0</version><channel>beta-linux</channel></metadata></package>")),
        ("no channel", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version></metadata></package>")),
        ("two channels", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version><channel>beta-linux</channel><channel>other-channel</channel></metadata></package>")),
    ];
    for (name, text) in cases {
        let s = site();
        let mut f = Feed::new(&["beta-linux"]);
        let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
        p.nuspec_override = Some(text);
        p.rebuild();
        f.packages.push(p);
        let (srv, _d, root) = on_disk(&mut f);
        let r = s.update(&srv, &root);
        assert!(r.has("ERROR Package"), "{name}: {}", r.out);
        assert_eq!(s.helper_runs(), 0, "{name}");
    }
}

#[test]
fn a_feed_entry_that_disagrees_with_itself_is_refused_whole() {
    type Tweak = Box<dyn Fn(&mut Pkg)>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("kind", Box::new(|p| p.custom_kind = Some("velopack-delta".into()))),
        ("channel field", Box::new(|p| p.custom_channel = Some("try".into()))),
        ("pack field", Box::new(|p| p.custom_pack = Some("OtherApp".into()))),
        ("version field", Box::new(|p| p.custom_version = Some("9.0.0".into()))),
    ];
    for (name, tweak) in cases {
        let s = site();
        let mut f = Feed::new(&["beta-linux"]);
        let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
        tweak(&mut p);
        f.packages.push(p);
        let (srv, _d, root) = on_disk(&mut f);
        let r = s.update(&srv, &root);
        assert!(r.has("ERROR Malformed"), "{name}: {}", r.out);
        assert_eq!(s.helper_runs(), 0, "{name}");
    }
}

// ---- tough's checks, as seen through the updater ----

#[test]
fn a_feed_with_nothing_for_our_channel_saves_nothing() {
    let s = site();
    let mut real = Feed::new(&["beta-linux", "try"]);
    real.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
    let root = real.root_bytes();
    let mut other = real.clone();
    other.channel_versions.remove("beta-linux");
    other.packages.clear();
    other.publish(50);
    let (srv, _d) = serve(&mut other);
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR WrongChannel"), "{}", r.out);
    assert!(s.generation().is_none(), "the state of a feed that is not ours was saved");
    let (srv2, _d2) = serve(&mut real);
    assert!(s.update(&srv2, &root).has(INSTALLED2));
}

#[test]
fn a_root_without_consistent_snapshots_is_refused_in_plain_words() {
    let s = site();
    let mut f = good();
    f.consistent_snapshot = false;
    let (srv, d, root) = on_disk(&mut f);
    // Without consistent snapshots a feed serves its roles under their plain names.
    let meta = d.path().join("metadata");
    for (from, to) in [("1.snapshot.json", "snapshot.json"), ("1.targets.json", "targets.json"), ("1.beta-linux.json", "beta-linux.json"), ("1.try.json", "try.json")] {
        std::fs::copy(meta.join(from), meta.join(to)).unwrap();
    }
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR Malformed") && r.has("consistent snapshots"), "{}", r.out);
    assert!(s.generation().is_none());
}

#[test]
fn forged_expired_and_replayed_feeds_are_refused() {
    // forged signature
    let s = site();
    let mut f = good();
    f.forge.insert("timestamp");
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.update(&srv, &root).has("ERROR Signature"));
    // expired (a frozen feed, or a clock far ahead)
    let s = site();
    let mut f = good();
    f.expires_timestamp = -3600;
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.update(&srv, &root);
    assert!(r.has("ERROR Expired"), "{}", r.out);
    assert!(s.generation().is_none(), "a failed check saved something");
    // replayed: an older timestamp than the one already seen
    let s = site();
    let mut f = good();
    f.publish(5);
    let root = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &root).has("Available"));
    let before = generation(&s);
    let mut old = f.clone();
    old.publish(3);
    old.write(d.path());
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR Behind"), "{}", r.out);
    assert_eq!(before, generation(&s), "a refused check changed the saved state");
}

// ---- state: a check commits whole or not at all ----

/// Check 2: root replaced, then the timestamp withheld. The new root was verified but the check did
/// not finish, so nothing at all is kept (the old design kept the root and broke the next run).
#[test]
fn a_check_that_fails_after_a_new_root_changes_nothing_and_the_next_run_works() {
    let s = site();
    let mut f = good();
    f.publish(5);
    let baked = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &baked).has("Available"));
    let before = generation(&s);
    let g = rotated(&f, 9);
    g.clone().write(d.path());
    srv.rule("metadata/timestamp.json", Behavior::NotFound);
    let r = s.check(&srv, &baked);
    assert!(r.has("ERROR"), "{}", r.out);
    assert_eq!(before, generation(&s), "a failed check left something behind");
    srv.clear_rules();
    let r = s.update(&srv, &baked);
    assert!(r.has("OUTCOME"), "the next run did not recover: {}", r.out);
    assert_eq!(s.saved("root.json"), Some(2));
}

fn rotated(f: &Feed, version: u64) -> Feed {
    let mut g = f.clone();
    let new_root = Key::new();
    g.root_version = 2;
    g.root_keys = vec![new_root.clone()];
    g.root_signers = vec![f.keys.root.clone(), new_root];
    g.packages = vec![Pkg::new("beta-linux", "PrimBeta", "2.0.0")];
    g.publish(version);
    g
}

/// Check 2: a lower targets version after a rotation. When the targets keys rotate, the new keys'
/// versions start afresh and the old floor does not apply.
#[test]
fn lower_versions_signed_by_rotated_targets_keys_are_accepted() {
    // New keys everywhere: lower versions are the new keys' own first ones.
    let s = site();
    let mut f = good();
    f.publish(5);
    let baked = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &baked).has("Available"));
    let mut g = rotated(&f, 2);
    g.keys.timestamp = Key::new();
    g.keys.snapshot = Key::new();
    g.keys.targets = Key::new();
    g.write(d.path());
    let r = s.update(&srv, &baked);
    assert!(r.has(INSTALLED2), "{}", r.out);
    assert_eq!(s.saved("root.json"), Some(2));
    assert_eq!(s.saved("targets.json"), Some(2));

    // Known limitation of tough 0.24.0, pinned here so an upgrade that changes it is noticed: when
    // the timestamp and snapshot keys rotate but the targets key does not, tough clears the saved
    // snapshot and with it the floor for targets and the channel roles, so a lower targets version
    // signed by the unchanged targets key is accepted at that one check. It cannot cause a
    // downgrade (the running version is the floor) and needs the new timestamp and snapshot keys.
    let s = site();
    let mut f = good();
    f.publish(5);
    let baked = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &baked).has("Available"));
    let mut g = rotated(&f, 2);
    g.keys.timestamp = Key::new();
    g.keys.snapshot = Key::new();
    g.write(d.path());
    let r = s.check(&srv, &baked);
    assert!(r.has("OUTCOME Available"), "tough now refuses this (good news, update the note): {}", r.out);
}

fn long_chain(f: &mut Feed, to: u64) {
    for v in 2..=to {
        let prev = f.root_keys[0].clone();
        let next = Key::new();
        f.root_version = v;
        f.root_keys = vec![next.clone()];
        f.root_signers = vec![prev, next];
        f.root_bytes();
    }
}

#[test]
fn a_long_chain_of_root_rotations_is_walked_in_one_run() {
    let s = site();
    let mut f = good();
    let baked = f.root_bytes();
    long_chain(&mut f, 60);
    let (srv, _d) = serve(&mut f);
    let r = s.update(&srv, &baked);
    assert!(r.has(INSTALLED2), "{}", r.out);
    assert_eq!(s.saved("root.json"), Some(60));
}

/// Check 2: a crash between the commit's writes. A generation nothing points at is invisible and is
/// swept; a pointer to a missing or damaged generation fails closed, and never stops the app.
#[test]
fn a_half_written_generation_nothing_points_at_is_ignored_and_swept() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("Available"));
    let before = generation(&s);
    let half = s.state_dir().join("tuf.0123456789abcdef0123");
    std::fs::create_dir(&half).unwrap();
    std::fs::write(half.join("timestamp.json"), b"{\"half\"").unwrap();
    std::fs::write(s.state_dir().join(".tmp.123.456"), b"x").unwrap();
    let r = s.update(&srv, &root);
    assert!(r.has(INSTALLED2), "{}", r.out);
    assert!(!half.exists(), "the stray generation was kept");
    assert_ne!(before.0, generation(&s).0);
}

#[test]
fn damaged_saved_state_fails_the_check_closed_names_what_and_never_blocks_starting() {
    type Damage = Box<dyn Fn(&Site)>;
    let cases: Vec<(&str, Damage)> = vec![
        ("pointer to nothing", Box::new(|s| std::fs::write(s.state_dir().join("tuf.current"), "tuf.0123456789abcdef0123\n").unwrap())),
        ("pointer not a name", Box::new(|s| std::fs::write(s.state_dir().join("tuf.current"), "../../etc\n").unwrap())),
        ("pointer a fifo", Box::new(|s| { let p = s.state_dir().join("tuf.current"); std::fs::remove_file(&p).unwrap(); mkfifo(&p); })),
        ("pointer a directory", Box::new(|s| { let p = s.state_dir().join("tuf.current"); std::fs::remove_file(&p).unwrap(); std::fs::create_dir(&p).unwrap(); })),
        ("timestamp missing", Box::new(|s| std::fs::remove_file(s.generation().unwrap().join("timestamp.json")).unwrap())),
        ("snapshot garbage", Box::new(|s| std::fs::write(s.generation().unwrap().join("snapshot.json"), b"{not json").unwrap())),
        ("targets a fifo", Box::new(|s| { let p = s.generation().unwrap().join("targets.json"); std::fs::remove_file(&p).unwrap(); mkfifo(&p); })),
        ("latest time malformed", Box::new(|s| std::fs::write(s.generation().unwrap().join("latest_known_time.json"), b"\"not a time\"").unwrap())),
        ("latest time not a string", Box::new(|s| std::fs::write(s.generation().unwrap().join("latest_known_time.json"), b"12").unwrap())),
        ("lock a fifo", Box::new(|s| { let p = s.state_dir().join("lock"); let _ = std::fs::remove_file(&p); mkfifo(&p); })),
    ];
    for (name, damage) in cases {
        let s = site();
        let mut f = good();
        let (srv, _d, root) = on_disk(&mut f);
        assert!(s.check(&srv, &root).has("Available"), "{name}: setup");
        damage(&s);
        let r = s.update(&srv, &root);
        assert!(r.has("ERROR"), "{name}: {}", r.out);
        assert!(!r.out.contains("TEST-TIMEOUT") && r.elapsed < Duration::from_secs(20), "{name}: hung ({:?})", r.elapsed);
        assert_eq!(s.helper_runs(), 0, "{name}: handed over on damaged state");
        assert_eq!(s.image_version(), "1.0.0", "{name}");
        let rr = s.write_root("root.json", &root);
        let out = s.run(&srv, &rr, "start", &[], &[]);
        assert!(out.has("STARTED"), "{name}: {}", out.out);
    }
}

/// Check 2: clock set back. The saved latest time is in the future of the clock.
#[test]
fn a_clock_set_back_is_refused_in_plain_words_and_changes_nothing() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("Available"));
    let later = serde_json::to_vec(&at(86_400)).unwrap();
    std::fs::write(s.generation().unwrap().join("latest_known_time.json"), later).unwrap();
    let before = generation(&s);
    let r = s.update(&srv, &root);
    assert!(r.has("ERROR Clock") && r.has("clock"), "{}", r.out);
    assert_eq!(before, generation(&s));
    assert_eq!(s.helper_runs(), 0);
}

#[test]
fn a_first_run_with_a_clock_before_the_build_is_refused_and_one_after_it_is_not() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let built = at(86_400);
    let out = s.run(&srv, &r, "update", &["--check", "--built-at", &built], &[]);
    assert!(out.has("ERROR Clock"), "{}", out.out);
    assert!(s.generation().is_none(), "a refused first contact saved something");
    let built = at(-86_400);
    let out = s.run(&srv, &r, "update", &["--check", "--built-at", &built], &[]);
    assert!(out.has("Available"), "{}", out.out);
}

#[test]
fn a_timed_out_check_changes_nothing_and_ends_on_time() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("Available"));
    let before = generation(&s);
    let mut g = f.clone();
    g.publish(4);
    let d2 = srv.dir();
    g.write(&d2);
    srv.rule("metadata/timestamp.json", Behavior::Hang);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "update", &["--meta-ms", "400", "--overall-ms", "2500"], &[]);
    assert!(out.has("ERROR"), "{}", out.out);
    assert!(out.elapsed < Duration::from_secs(15), "{:?}", out.elapsed);
    assert_eq!(before, generation(&s));
}

#[test]
fn old_generations_and_scratch_do_not_pile_up() {
    let s = site();
    let mut f = good();
    let root = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    let srv = Server::start(d.path().to_path_buf());
    for v in [1u64, 2, 3] {
        f.publish(v);
        f.write(d.path());
        assert!(s.check(&srv, &root).has("OUTCOME"));
    }
    let gens = s.state_names().into_iter().filter(|n| n.starts_with("tuf.") && n != "tuf.current").count();
    assert_eq!(gens, 1, "{:?}", s.state_names());
    assert!(!s.state_names().iter().any(|n| n.starts_with("work.")), "{:?}", s.state_names());
}

// ---- attempts ----

#[test]
fn a_package_whose_handoff_keeps_failing_is_given_up_on_after_three_tries() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    for _ in 0..3 {
        let out = s.run(&srv, &r, "update", &[], &[("FAKE_FAIL", "1")]);
        assert!(out.has("ERROR Apply"), "{}", out.out);
    }
    let out = s.run(&srv, &r, "update", &[], &[]);
    assert!(out.has("OUTCOME GaveUp"), "{}", out.out);
    assert_eq!(s.helper_runs(), 3);
    assert_eq!(s.image_version(), "1.0.0");
}

/// Check 2: an unreadable or unwritable attempt record disables handoff, it does not allow it.
#[test]
fn an_attempt_record_that_cannot_be_read_or_written_disables_the_handoff() {
    type Damage = Box<dyn Fn(&Path)>;
    let cases: Vec<(&str, Damage)> = vec![
        ("a fifo", Box::new(|p| mkfifo(p))),
        ("a directory", Box::new(|p| std::fs::create_dir(p).unwrap())),
        ("garbage", Box::new(|p| std::fs::write(p, b"{not json").unwrap())),
        ("a link", Box::new(|p| std::os::unix::fs::symlink("/etc/hostname", p).unwrap())),
    ];
    for (name, make) in cases {
        let s = site();
        let mut f = good();
        let (srv, _d, root) = on_disk(&mut f);
        assert!(s.check(&srv, &root).has("Available"));
        make(&s.state_dir().join("attempts.json"));
        let r = s.update(&srv, &root);
        assert!(r.has("ERROR"), "{name}: {}", r.out);
        assert!(r.elapsed < Duration::from_secs(20), "{name}: {:?}", r.elapsed);
        assert_eq!(s.helper_runs(), 0, "{name}");
        assert_eq!(s.image_version(), "1.0.0", "{name}");
    }
}

// ---- the helper ----

#[test]
fn a_helper_that_hangs_is_stopped_with_everything_it_started() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "update", &["--apply-ms", "800"], &[("FAKE_HANG", "1")]);
    assert!(out.has("ERROR Timeout"), "{}", out.out);
    std::thread::sleep(Duration::from_millis(200));
    assert!(s.leftover().is_empty(), "left running: {:?}", s.leftover());
    assert_eq!(s.image_version(), "1.0.0");
}

#[test]
fn a_helper_that_succeeds_without_replacing_the_image_is_an_error() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "update", &[], &[("FAKE_NOOP", "1")]);
    assert!(out.has("ERROR Apply"), "{}", out.out);
}

/// The handoff re-checks expiry: metadata that was good when the check ran may have expired while
/// the package was downloading.
#[test]
fn metadata_that_expired_while_the_package_downloaded_stops_the_handoff() {
    let s = site();
    let mut f = good();
    f.expires_timestamp = 3;
    let (srv, _d, root) = on_disk(&mut f);
    srv.rule("targets/", Behavior::Trickle(256, Duration::from_millis(300)));
    let r = s.update(&srv, &root);
    assert!(r.has("ERROR Expired"), "{}", r.out);
    assert_eq!(s.helper_runs(), 0);
}

// ---- which install ----

#[test]
fn without_an_appimage_there_is_nothing_to_update() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "update", &[], &[("APPIMAGE", "")]);
    assert!(out.has("ERROR NotInstalled"), "{}", out.out);
}

/// Check 2: a sibling AppImage with a different identity is not ours, whoever started it.
#[test]
fn an_appimage_that_says_it_is_something_else_is_never_replaced() {
    type Make = Box<dyn Fn(&Path)>;
    let cases: Vec<(&str, Make)> = vec![
        ("another version", Box::new(|p| make_image(p, "PrimBeta", "beta-linux", "0.5.0"))),
        ("another pack", Box::new(|p| make_image(p, "OtherApp", "beta-linux", "1.0.0"))),
        ("another channel", Box::new(|p| make_image(p, "PrimBeta", "other-channel", "1.0.0"))),
        ("no channel in its manifest", Box::new(|p| make_image_with(p, "<package xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"><metadata><id>PrimBeta</id><version>1.0.0</version></metadata></package>"))),
        ("not an image at all", Box::new(|p| { std::fs::copy("/bin/sh", p).unwrap(); })),
        ("a script", Box::new(|p| { std::fs::write(p, b"#!/bin/sh\nexit 0\n").unwrap(); std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap(); })),
    ];
    for (name, make) in cases {
        let s = site();
        let mut f = good();
        let (srv, _d, root) = on_disk(&mut f);
        let other = s.apps.join("Sibling.AppImage");
        make(&other);
        let before = std::fs::read(&other).unwrap();
        let r = s.write_root("root.json", &root);
        let out = s.run(&srv, &r, "update", &[], &[("APPIMAGE", other.to_str().unwrap())]);
        assert!(out.has("ERROR Identity") && out.has("not updating"), "{name}: {}", out.out);
        assert_eq!(s.helper_runs(), 0, "{name}");
        assert_eq!(before, std::fs::read(&other).unwrap(), "{name}: the sibling changed");
        assert_eq!(s.image_version(), "1.0.0", "{name}");
    }
}

/// A copy with the same identity is the same product at the same version: replacing it is correct,
/// and the original is left alone.
#[test]
fn a_copy_with_the_same_identity_is_updated_and_the_original_is_not() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let copy = s.apps.join("Copy.AppImage");
    make_image(&copy, "PrimBeta", "beta-linux", "1.0.0");
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "update", &[], &[("APPIMAGE", copy.to_str().unwrap())]);
    assert!(out.has(INSTALLED2), "{}", out.out);
    assert_eq!(image_version(&copy), "2.0.0");
    assert_eq!(s.image_version(), "1.0.0");
}

#[test]
fn an_install_that_cannot_be_written_is_never_updated() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    std::fs::set_permissions(&s.image, std::fs::Permissions::from_mode(0o555)).unwrap();
    let out = s.update(&srv, &root);
    assert!(out.has("ERROR Identity") && out.has("cannot write"), "{}", out.out);
    assert_eq!(s.helper_runs(), 0);
}
