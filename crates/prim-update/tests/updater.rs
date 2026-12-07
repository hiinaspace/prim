//! The updater end to end with real processes, a real HTTP server, throwaway keys, a stand-in for
//! Velopack's helper and installs whose "AppImage" carries a real squashfs manifest. The signature
//! cases come first: they are what the design rests on.

mod common;

use common::feed::sha256;
use common::*;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const INSTALLED2: &str = "OUTCOME Installed(Version { major: 2";
const PACK: &str = "PrimBeta";
const CH: &str = "beta-linux";

fn site() -> Site {
    let s = Site::new(CH, PACK, "1.0.0");
    s.replacement("2.0.0");
    s
}

fn pkg(version: &str) -> Pkg {
    Pkg::new(CH, PACK, version)
}

/// A feed offering 2.0.0, signed by `key`.
fn good(key: &Key) -> Feed {
    Feed::new(PACK, CH, key).with_package(pkg("2.0.0"))
}

struct World {
    s: Site,
    key: Key,
    keys: PathBuf,
    srv: Server,
    dir: tempfile::TempDir,
}

/// A site at 1.0.0 that trusts `key`, and a server publishing `feed(key)`.
fn world(feed: impl FnOnce(&Key) -> Feed) -> World {
    let s = site();
    let key = Key::new();
    let keys = s.keys(&[&key]);
    let feed = feed(&key);
    let (srv, dir) = serve(&feed);
    World { s, key, keys, srv, dir }
}

impl World {
    fn update(&self) -> Run {
        self.s.update(&self.srv, &self.keys)
    }

    fn check(&self) -> Run {
        self.s.check(&self.srv, &self.keys)
    }

    fn run(&self, mode: &str, extra: &[&str], env: &[(&str, &str)]) -> Run {
        self.s.run(&self.srv, &self.keys, mode, extra, env)
    }

    /// Nothing was installed, no helper ran, no package was asked for or kept.
    fn assert_nothing_happened(&self, what: &str) {
        assert_eq!(self.s.helper_runs(), 0, "{what}");
        assert_eq!(self.s.image_version(), "1.0.0", "{what}");
        assert_eq!(package_requests(&self.srv), 0, "{what}: a package was requested");
        assert!(cached(&self.s).is_empty(), "{what}: {:?}", cached(&self.s));
    }
}

fn mkfifo(p: &Path) {
    let c = CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: mkfifo on a valid C string.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {p:?}");
}

fn package_requests(srv: &Server) -> usize {
    srv.requests().iter().filter(|r| r.ends_with(".nupkg")).count()
}

/// Everything in the package cache (including half-written files).
fn cached(s: &Site) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(s.state_dir().join("cache")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

fn feed_file() -> String {
    format!("releases.{CH}.json")
}

// ---- the signature ----

#[test]
fn a_feed_signed_by_a_trusted_key_is_verified_in_this_run_and_handed_over_once() {
    let w = world(good);
    let r = w.update();
    assert!(r.has(INSTALLED2), "{}", r.out);
    assert_eq!(w.s.image_version(), "2.0.0");
    assert_eq!(w.s.helper_runs(), 1);
    assert!(w.s.leftover().is_empty(), "{:?}", w.s.leftover());
    // The old process, still running 1.0.0, finds the destination already updated and does nothing.
    let again = w.update();
    assert!(again.has("ERROR Identity") && again.has("start Prim again"), "{}", again.out);
    assert_eq!(w.s.helper_runs(), 1);
}

#[test]
fn a_feed_signed_by_an_unknown_key_changes_nothing() {
    let w = world(|_| good(&Key::new()));
    let r = w.update();
    assert!(r.has("ERROR Signature"), "{}", r.out);
    w.assert_nothing_happened("wrong key");
}

#[test]
fn a_feed_altered_by_one_byte_after_signing_changes_nothing() {
    let w = world(good);
    let p = w.dir.path().join(feed_file());
    let mut b = std::fs::read(&p).unwrap();
    // Still valid JSON, still a real package: only a digit of the signed hash differs.
    let at = b.windows(8).position(|w| w == b"\"SHA256\"").unwrap() + 12;
    b[at] = if b[at] == b'0' { b'1' } else { b'0' };
    std::fs::write(&p, &b).unwrap();
    let r = w.update();
    assert!(r.has("ERROR Signature"), "{}", r.out);
    w.assert_nothing_happened("one byte");
}

#[test]
fn a_signature_for_another_channel_or_pack_is_refused() {
    for (what, ns) in [("another channel", "prim-release:PrimBeta:other-channel"), ("another pack id", "prim-release:OtherApp:beta-linux"), ("no namespace of ours", "file")] {
        let w = world(|k| {
            let mut f = good(k);
            f.namespace = Some(ns.into());
            f
        });
        let r = w.update();
        assert!(r.has("ERROR Signature"), "{what}: {}", r.out);
        w.assert_nothing_happened(what);
    }
}

/// The real replay: a feed the publisher signed for another channel, served under this channel's name.
#[test]
fn a_whole_signed_feed_for_another_channel_cannot_be_served_as_ours() {
    let w = world(good);
    let other = Feed::new(PACK, "other-channel", &w.key).with_package(Pkg::new("other-channel", PACK, "2.0.0"));
    let d = tempfile::tempdir().unwrap();
    other.write(d.path());
    std::fs::copy(d.path().join("releases.other-channel.json"), w.dir.path().join(feed_file())).unwrap();
    std::fs::copy(d.path().join("releases.other-channel.json.sig"), w.dir.path().join(format!("{}.sig", feed_file()))).unwrap();
    let r = w.update();
    assert!(r.has("ERROR Signature"), "{}", r.out);
    w.assert_nothing_happened("replayed channel");
}

#[test]
fn a_feed_with_no_signature_changes_nothing() {
    let w = world(|k| {
        let mut f = good(k);
        f.unsigned = true;
        f
    });
    let r = w.update();
    assert!(r.has("ERROR Signature"), "{}", r.out);
    w.assert_nothing_happened("unsigned");
}

#[test]
fn an_oversized_feed_or_signature_is_refused_before_anything_is_parsed() {
    for (what, name) in [("feed", feed_file()), ("signature", format!("{}.sig", feed_file()))] {
        let w = world(good);
        w.srv.rule(&name, Behavior::Replace(vec![b' '; 3 << 20]));
        let r = w.update();
        assert!(r.has("ERROR Malformed"), "{what}: {}", r.out);
        w.assert_nothing_happened(what);
    }
}

#[test]
fn a_backup_key_is_as_good_as_the_current_one() {
    let (current, backup) = (Key::new(), Key::new());
    let s = site();
    let keys = s.keys(&[&current, &backup]);
    let (srv, _d) = serve(&good(&backup));
    let r = s.update(&srv, &keys);
    assert!(r.has(INSTALLED2), "{}", r.out);
    // a build that knows only the current key does not trust the backup's feed
    let s2 = site();
    let only_current = s2.keys(&[&current]);
    let r = s2.update(&srv, &only_current);
    assert!(r.has("ERROR Signature"), "{}", r.out);
}

#[test]
fn a_build_without_usable_keys_does_not_update_and_does_not_ask_the_network() {
    for (what, text) in [("none", ""), ("a comment only", "# no keys\n"), ("not a key", "hello\n"), ("an rsa key", "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC8 x\n")] {
        let w = world(good);
        std::fs::write(&w.keys, text).unwrap();
        let r = w.update();
        assert!(r.has("ERROR Disabled") && r.has("disabled"), "{what}: {}", r.out);
        assert!(w.srv.requests().is_empty(), "{what}: {:?}", w.srv.requests());
        w.assert_nothing_happened(what);
    }
}

// ---- what is offered ----

#[test]
fn the_newest_full_package_for_this_pack_is_chosen() {
    let s = site();
    let v3 = s.replacement("3.0.0");
    let key = Key::new();
    let keys = s.keys(&[&key]);
    let mut f = Feed::new(PACK, CH, &key);
    let mut delta = pkg("4.0.0");
    delta.kind = "Delta".into();
    delta.file = Some("PrimBeta-4.0.0-delta.nupkg".into());
    let mut other = Pkg::new(CH, "OtherApp", "9.0.0");
    other.file = Some("OtherApp-9.0.0-full.nupkg".into());
    f.packages = vec![pkg("1.5.0"), pkg("3.0.0"), pkg("2.0.0"), delta, other, pkg("3.0.0-beta.1")];
    let (srv, _d) = serve(&f);
    let r = s.run(&srv, &keys, "update", &[], &[("FAKE_NEW_IMAGE", v3.to_str().unwrap())]);
    assert!(r.has("OUTCOME Installed(Version { major: 3"), "{}", r.out);
    assert_eq!(s.log()[0][2], "3.0.0");
    assert_eq!(srv.requests().iter().filter(|r| r.ends_with(".nupkg")).collect::<Vec<_>>(), ["PrimBeta-3.0.0-full.nupkg"]);
}

#[test]
fn nothing_newer_is_no_update_and_never_a_downgrade_or_a_reinstall() {
    for offered in ["1.0.0", "0.9.0", "1.0.0+rebuilt", "1.0.0-rc.1"] {
        let w = world(|k| Feed::new(PACK, CH, k).with_package(pkg(offered)));
        let r = w.update();
        assert!(r.has("OUTCOME UpToDate"), "{offered}: {}", r.out);
        w.assert_nothing_happened(offered);
    }
}

#[test]
fn an_old_signed_feed_replayed_can_only_withhold_an_update() {
    let w = world(good);
    assert!(w.update().has(INSTALLED2));
    // The server now serves the 1.0.0 feed the publisher once signed (a perfectly valid signature).
    let old = Feed::new(PACK, CH, &w.key).with_package(pkg("1.0.0"));
    old.write(w.dir.path());
    let r = w.update();
    assert!(r.has("OUTCOME UpToDate"), "{}", r.out);
    assert_eq!(w.s.image_version(), "2.0.0");
    assert_eq!(w.s.helper_runs(), 1);
}

#[test]
fn a_feed_that_disagrees_with_itself_is_refused_whole() {
    type Tweak = Box<dyn Fn(&mut Pkg)>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("no usable version", Box::new(|p| p.version = "two".into())),
        ("a path as file name", Box::new(|p| p.file = Some("../PrimBeta-2.0.0-full.nupkg".into()))),
        ("a hidden file", Box::new(|p| p.file = Some(".PrimBeta-2.0.0-full.nupkg".into()))),
        ("not a full package name", Box::new(|p| p.file = Some("PrimBeta-2.0.0.zip".into()))),
        ("no hash", Box::new(|p| p.sha256 = Some(String::new()))),
        ("a short hash", Box::new(|p| p.sha256 = Some("abcd".into()))),
        ("no size", Box::new(|p| p.size = Some(0))),
    ];
    for (name, tweak) in cases {
        let w = world(|k| {
            let mut p = pkg("2.0.0");
            tweak(&mut p);
            Feed::new(PACK, CH, k).with_package(p).with_package(pkg("1.5.0"))
        });
        let r = w.update();
        assert!(r.has("ERROR Malformed"), "{name}: {}", r.out);
        w.assert_nothing_happened(name);
    }
    // the same version listed twice
    let w = world(|k| Feed::new(PACK, CH, k).with_package(pkg("2.0.0")).with_package(pkg("2.0.0")));
    assert!(w.update().has("ERROR Malformed"));
}

#[test]
fn a_feed_that_is_not_a_feed_is_refused() {
    let w = world(good);
    let json = b"{\"nothing\": []}".to_vec();
    std::fs::write(w.dir.path().join(feed_file()), &json).unwrap();
    std::fs::write(w.dir.path().join(format!("{}.sig", feed_file())), w.key.sign(&common::feed::namespace(PACK, CH), &json)).unwrap();
    let r = w.update();
    assert!(r.has("ERROR Malformed"), "{}", r.out);
}

// ---- the launch path ----

#[test]
fn starting_never_waits_for_the_feed_or_reads_update_state() {
    // The app starts at once even when the feed never answers and the saved state is damaged (a FIFO
    // would hang any reader that did not open it carefully, and so would one left by an earlier build).
    let w = world(good);
    std::fs::create_dir_all(w.s.state_dir()).unwrap();
    mkfifo(&w.s.state_dir().join("attempts.json"));
    mkfifo(&w.s.state_dir().join("tuf.current"));
    w.srv.rule("", Behavior::Hang);
    let out = w.run("start", &[], &[]);
    assert!(out.has("STARTED"), "{}", out.out);
    let ms: u128 = out.out.split("ms=").nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap();
    assert!(ms < 500, "start took {ms} ms");
}

#[test]
fn the_background_run_of_start_installs_for_the_next_start() {
    let w = world(good);
    let out = w.run("start", &["--wait-bg", "30"], &[]);
    assert!(out.has("BACKGROUND ok Installed"), "{}", out.out);
    assert_eq!(w.s.image_version(), "2.0.0");
}

#[test]
fn state_left_by_an_earlier_build_is_never_read() {
    let w = world(good);
    let st = w.s.state_dir();
    std::fs::create_dir_all(&st).unwrap();
    std::fs::set_permissions(&st, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    mkfifo(&st.join("tuf.current"));
    std::fs::create_dir(st.join("tuf.0123456789abcdef")).unwrap();
    std::fs::create_dir(st.join("work.1.2")).unwrap();
    std::fs::write(st.join("failed.json"), "{garbage").unwrap();
    let r = w.update();
    assert!(r.has(INSTALLED2), "{}", r.out);
}

#[test]
fn check_only_reports_and_downloads_and_installs_nothing() {
    let w = world(good);
    let r = w.check();
    assert!(r.has("OUTCOME Available(Version { major: 2"), "{}", r.out);
    w.assert_nothing_happened("check");
}

#[test]
fn a_second_updater_skips_and_never_waits() {
    let w = world(good);
    let first = w.s.spawn(&w.srv, &w.keys, "update", &[], &[("FAKE_SLEEP", "3")]);
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while w.s.helper_runs() == 0 {
        assert!(std::time::Instant::now() < end, "the first run never reached the helper");
        std::thread::sleep(Duration::from_millis(20));
    }
    let second = w.update();
    assert!(second.has("OUTCOME Busy"), "{}", second.out);
    assert!(second.elapsed < Duration::from_secs(2), "the second updater waited {:?}", second.elapsed);
    let first = w.s.wait(first, Duration::from_secs(30));
    assert!(first.has(INSTALLED2), "{}", first.out);
    assert_eq!(w.s.helper_runs(), 1);
}

// ---- what is downloaded, cached and handed over ----

/// Bytes in the cache authorize nothing: a cached package whose hash is not the signed entry's is
/// never handed over, whatever name it is stored under.
#[test]
fn a_cached_package_that_is_not_the_selected_target_is_not_used() {
    let s = site();
    let v3 = s.replacement("3.0.0");
    let key = Key::new();
    let keys = s.keys(&[&key]);
    let f = Feed::new(PACK, CH, &key).with_package(pkg("3.0.0"));
    let (srv, _d) = serve(&f);
    let cache = s.state_dir().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(cache.parent().unwrap(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&cache, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // The older, perfectly valid v2 package, planted under the name of v3's hash.
    std::fs::write(cache.join(format!("{}.nupkg", sha256(&f.packages[0].bytes))), pkg("2.0.0").bytes).unwrap();
    let r = s.run(&srv, &keys, "update", &[], &[("FAKE_NEW_IMAGE", v3.to_str().unwrap())]);
    assert!(r.has("OUTCOME Installed(Version { major: 3"), "{}", r.out);
    assert_eq!(package_requests(&srv), 1, "the planted file was believed instead of downloading");
    assert_eq!(s.log()[0][2], "3.0.0");
}

#[test]
fn a_package_that_failed_to_install_is_reused_from_the_cache_not_downloaded_again() {
    let w = world(good);
    let first = w.run("update", &[], &[("FAKE_FAIL", "1")]);
    assert!(first.has("ERROR Apply"), "{}", first.out);
    assert_eq!(package_requests(&w.srv), 1);
    let second = w.update();
    assert!(second.has(INSTALLED2), "{}", second.out);
    assert_eq!(package_requests(&w.srv), 1, "downloaded again");
}

#[test]
fn bytes_that_are_not_what_the_feed_says_are_never_handed_over() {
    let mut evil = pkg("2.0.0").bytes;
    *evil.last_mut().unwrap() ^= 1;
    let longer = [pkg("2.0.0").bytes, vec![0u8; 10]].concat();
    let shorter = pkg("2.0.0").bytes[..100].to_vec();
    for (what, served) in [("one byte changed", evil), ("longer", longer), ("shorter", shorter)] {
        let w = world(good);
        w.srv.rule("PrimBeta-2.0.0", Behavior::Replace(served));
        let r = w.update();
        assert!(r.has("ERROR"), "{what}: {}", r.out);
        assert_eq!(w.s.helper_runs(), 0, "{what}");
        assert_eq!(w.s.image_version(), "1.0.0");
        assert!(cached(&w.s).is_empty(), "{what}: the bad bytes were kept: {:?}", cached(&w.s));
    }
    // the feed itself (signed) saying another hash or size than the bytes
    for (what, tweak) in [("another hash", (Some("00".repeat(32)), None)), ("another size", (None, Some(1234u64)))] {
        let w = world(|k| {
            let mut p = pkg("2.0.0");
            p.sha256 = tweak.0.clone();
            p.size = tweak.1;
            Feed::new(PACK, CH, k).with_package(p)
        });
        let r = w.update();
        assert!(r.has("ERROR Package"), "{what}: {}", r.out);
        assert_eq!(w.s.helper_runs(), 0, "{what}");
        assert!(cached(&w.s).is_empty(), "{what}: {:?}", cached(&w.s));
    }
}

#[test]
fn a_package_that_is_not_what_the_signed_entry_says_is_never_handed_over() {
    type Tweak = Box<dyn Fn(&mut Pkg)>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("other pack inside", Box::new(|p| { p.embed_pack = "OtherApp".into(); p.rebuild(); })),
        ("other version inside", Box::new(|p| { p.embed_version = "3.0.0".into(); p.rebuild(); })),
        ("other build metadata inside", Box::new(|p| { p.embed_version = "2.0.0+other".into(); p.rebuild(); })),
        ("other channel inside", Box::new(|p| { p.embed_channel = Some("other-channel".into()); p.rebuild(); })),
        ("no channel inside", Box::new(|p| { p.embed_channel = None; p.rebuild(); })),
        ("not an archive", Box::new(|p| p.bytes = b"2.0.0\nnot a zip".to_vec())),
    ];
    for (name, tweak) in cases {
        let w = world(|k| {
            let mut p = pkg("2.0.0");
            tweak(&mut p);
            Feed::new(PACK, CH, k).with_package(p)
        });
        let r = w.update();
        assert!(r.has("ERROR Package"), "{name}: {}", r.out);
        assert_eq!(w.s.helper_runs(), 0, "{name}");
        assert!(cached(&w.s).is_empty(), "{name}: {:?}", cached(&w.s));
    }
}

/// A field that only appears inside a comment, or is missing, is not a field; neither is a required
/// field holding only a comment.
#[test]
fn a_manifest_spoofed_with_a_comment_or_missing_its_channel_is_refused() {
    let ns = "xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"";
    let cases = [
        ("channel only in a comment", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version><!-- <channel>beta-linux</channel> --></metadata></package>")),
        ("channel holding only a comment", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version><channel><!--beta-linux--></channel></metadata></package>")),
        ("id only in a comment", format!("<package {ns}><metadata><!-- <id>PrimBeta</id> --><id>OtherApp</id><version>2.0.0</version><channel>beta-linux</channel></metadata></package>")),
        ("no channel", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version></metadata></package>")),
        ("two channels", format!("<package {ns}><metadata><id>PrimBeta</id><version>2.0.0</version><channel>beta-linux</channel><channel>other-channel</channel></metadata></package>")),
    ];
    for (name, text) in cases {
        let w = world(|k| {
            let mut p = pkg("2.0.0");
            p.nuspec_override = Some(text.clone());
            p.rebuild();
            Feed::new(PACK, CH, k).with_package(p)
        });
        let r = w.update();
        assert!(r.has("ERROR Package"), "{name}: {}", r.out);
        assert_eq!(w.s.helper_runs(), 0, "{name}");
    }
}

// ---- deadlines and clean-up ----

#[test]
fn a_feed_that_never_answers_ends_on_time_and_changes_nothing() {
    let w = world(good);
    w.srv.rule("releases", Behavior::Hang);
    let out = w.run("update", &["--meta-ms", "400", "--overall-ms", "2500"], &[]);
    assert!(out.has("ERROR"), "{}", out.out);
    assert!(out.elapsed < Duration::from_secs(15), "{:?}", out.elapsed);
    w.assert_nothing_happened("hang");
}

/// A download cut off by the overall deadline leaves no `.part` file, and the next run (which could
/// not start if the lock were still held) installs normally.
#[test]
fn a_timed_out_download_leaves_no_partial_file_and_releases_the_lock() {
    let w = world(good);
    w.srv.rule("PrimBeta-2.0.0", Behavior::Trickle(64, Duration::from_millis(100)));
    let out = w.run("update", &["--overall-ms", "2500"], &[]);
    assert!(out.has("ERROR Timeout"), "{}", out.out);
    assert!(cached(&w.s).is_empty(), "left behind: {:?}", cached(&w.s));
    w.srv.clear_rules();
    let r = w.update();
    assert!(r.has(INSTALLED2), "{}", r.out);
}

#[test]
fn a_cut_off_or_failed_download_leaves_no_partial_file_either() {
    let w = world(good);
    w.srv.rule("PrimBeta-2.0.0", Behavior::NotFound);
    let r = w.update();
    assert!(r.has("ERROR Unreachable"), "{}", r.out);
    assert!(cached(&w.s).is_empty(), "{:?}", cached(&w.s));
}

#[test]
fn partial_files_of_a_killed_run_are_swept_by_the_next_one() {
    let w = world(good);
    let cache = w.s.state_dir().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(cache.parent().unwrap(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&cache, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::write(cache.join(".part.1.2"), b"half").unwrap();
    let r = w.update();
    assert!(r.has(INSTALLED2), "{}", r.out);
    assert!(!cached(&w.s).iter().any(|n| n.starts_with(".part.")), "{:?}", cached(&w.s));
    // Also when this run fails after the sweep (the bytes are wrong): the old partial is gone.
    let w = world(good);
    w.srv.rule("PrimBeta-2.0.0", Behavior::Replace(vec![1, 2, 3]));
    let cache = w.s.state_dir().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(cache.parent().unwrap(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&cache, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::write(cache.join(".part.1.2"), b"half").unwrap();
    let r = w.update();
    assert!(r.has("ERROR"), "{}", r.out);
    assert!(cached(&w.s).is_empty(), "{:?}", cached(&w.s));
}

// ---- attempts ----

#[test]
fn a_package_whose_handoff_keeps_failing_is_given_up_on_after_three_tries() {
    let w = world(good);
    for _ in 0..3 {
        let out = w.run("update", &[], &[("FAKE_FAIL", "1")]);
        assert!(out.has("ERROR Apply"), "{}", out.out);
    }
    let out = w.update();
    assert!(out.has("OUTCOME GaveUp"), "{}", out.out);
    assert_eq!(w.s.helper_runs(), 3);
    assert_eq!(w.s.image_version(), "1.0.0");
}

/// Two genuine signed feeds served alternately (a CDN that flips between them) must not reset each
/// other's count: each target stops at its own limit.
#[test]
fn two_targets_served_alternately_each_stop_at_the_limit() {
    let w = world(|k| Feed::new(PACK, CH, k).with_package(pkg("2.0.0")));
    let a = Feed::new(PACK, CH, &w.key).with_package(pkg("2.0.0"));
    let b = Feed::new(PACK, CH, &w.key).with_package(pkg("3.0.0"));
    for _ in 0..3 {
        for f in [&a, &b] {
            f.write(w.dir.path());
            let out = w.run("update", &[], &[("FAKE_FAIL", "1")]);
            assert!(out.has("ERROR Apply"), "{}", out.out);
        }
    }
    assert_eq!(w.s.helper_runs(), 6);
    for f in [&a, &b, &a, &b] {
        f.write(w.dir.path());
        let out = w.update();
        assert!(out.has("OUTCOME GaveUp"), "{}", out.out);
    }
    assert_eq!(w.s.helper_runs(), 6, "the helper was invoked again for a target at its limit");
}

/// A partial file left by a killed run goes at the start of the next run that gets the lock, even
/// when that run's feed is refused, and nothing else changes.
#[test]
fn a_leftover_partial_is_swept_even_when_the_feed_is_refused() {
    let w = world(|k| {
        let mut f = good(k);
        f.unsigned = true;
        f
    });
    let cache = w.s.state_dir().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(cache.parent().unwrap(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&cache, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::write(cache.join(".part.1.2"), b"half").unwrap();
    let r = w.update();
    assert!(r.has("ERROR Signature"), "{}", r.out);
    w.assert_nothing_happened("unsigned with a leftover partial");
}

/// An unreadable or unwritable attempt record disables handoff, it does not allow it.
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
        let w = world(good);
        assert!(w.check().has("Available"));
        std::fs::create_dir_all(w.s.state_dir()).unwrap();
        make(&w.s.state_dir().join("attempts.json"));
        let r = w.update();
        assert!(r.has("ERROR"), "{name}: {}", r.out);
        assert!(r.elapsed < Duration::from_secs(20), "{name}: {:?}", r.elapsed);
        assert_eq!(w.s.helper_runs(), 0, "{name}");
        assert_eq!(w.s.image_version(), "1.0.0", "{name}");
    }
}

// ---- the helper ----

#[test]
fn a_helper_that_hangs_is_stopped_with_everything_it_started() {
    let w = world(good);
    let out = w.run("update", &["--apply-ms", "800"], &[("FAKE_HANG", "1")]);
    assert!(out.has("ERROR Timeout"), "{}", out.out);
    std::thread::sleep(Duration::from_millis(200));
    assert!(w.s.leftover().is_empty(), "left running: {:?}", w.s.leftover());
    assert_eq!(w.s.image_version(), "1.0.0");
}

#[test]
fn a_helper_that_succeeds_without_replacing_the_image_is_an_error() {
    let w = world(good);
    let out = w.run("update", &[], &[("FAKE_NOOP", "1")]);
    assert!(out.has("ERROR Apply"), "{}", out.out);
}

// ---- which install ----

#[test]
fn without_an_appimage_there_is_nothing_to_update() {
    let w = world(good);
    let out = w.run("update", &[], &[("APPIMAGE", "")]);
    assert!(out.has("ERROR NotInstalled"), "{}", out.out);
}

/// A sibling AppImage with a different identity is not ours, whoever started it.
#[test]
fn an_appimage_that_says_it_is_something_else_is_never_replaced() {
    type Make = Box<dyn Fn(&Path)>;
    let cases: Vec<(&str, Make)> = vec![
        ("another version", Box::new(|p| make_image(p, PACK, CH, "0.5.0"))),
        ("the same version with other build metadata", Box::new(|p| make_image(p, PACK, CH, "1.0.0+other"))),
        ("another pack", Box::new(|p| make_image(p, "OtherApp", CH, "1.0.0"))),
        ("another channel", Box::new(|p| make_image(p, PACK, "other-channel", "1.0.0"))),
        ("no channel in its manifest", Box::new(|p| make_image_with(p, "<package xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"><metadata><id>PrimBeta</id><version>1.0.0</version></metadata></package>"))),
        ("a channel only in a comment", Box::new(|p| make_image_with(p, "<package xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"><metadata><id>PrimBeta</id><version>1.0.0</version><channel><!--beta-linux--></channel></metadata></package>"))),
        ("not an image at all", Box::new(|p| { std::fs::copy("/bin/sh", p).unwrap(); })),
        ("a script", Box::new(|p| { std::fs::write(p, b"#!/bin/sh\nexit 0\n").unwrap(); std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap(); })),
    ];
    for (name, make) in cases {
        let w = world(good);
        let other = w.s.apps.join("Sibling.AppImage");
        make(&other);
        let before = std::fs::read(&other).unwrap();
        let out = w.run("update", &[], &[("APPIMAGE", other.to_str().unwrap())]);
        assert!(out.has("ERROR Identity") && out.has("not updating"), "{name}: {}", out.out);
        assert_eq!(w.s.helper_runs(), 0, "{name}");
        assert_eq!(before, std::fs::read(&other).unwrap(), "{name}: the sibling changed");
        assert_eq!(w.s.image_version(), "1.0.0", "{name}");
    }
}

/// The manifest read must refuse more bytes than the cap rather than accept the first part of it.
#[test]
fn an_image_whose_manifest_has_trailing_bytes_beyond_the_cap_is_refused() {
    let w = world(good);
    let other = w.s.apps.join("Long.AppImage");
    let manifest = nuspec(PACK, "1.0.0", CH);
    // A complete matching document, then padding that runs past the 1 MiB cap.
    make_image_with(&other, &format!("{manifest}{}", " ".repeat((1 << 20) + 16)));
    let out = w.run("update", &[], &[("APPIMAGE", other.to_str().unwrap())]);
    assert!(out.has("ERROR Identity") && out.has("larger than expected"), "{}", out.out);
    assert_eq!(w.s.helper_runs(), 0);
}

/// A copy with the same identity is the same product at the same version: replacing it is correct,
/// and the original is left alone.
#[test]
fn a_copy_with_the_same_identity_is_updated_and_the_original_is_not() {
    let w = world(good);
    let copy = w.s.apps.join("Copy.AppImage");
    make_image(&copy, PACK, CH, "1.0.0");
    let out = w.run("update", &[], &[("APPIMAGE", copy.to_str().unwrap())]);
    assert!(out.has(INSTALLED2), "{}", out.out);
    assert_eq!(image_version(&copy), "2.0.0");
    assert_eq!(w.s.image_version(), "1.0.0");
}

#[test]
fn an_install_that_cannot_be_written_is_never_updated() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let w = world(good);
    std::fs::set_permissions(&w.s.image, std::fs::Permissions::from_mode(0o555)).unwrap();
    let out = w.update();
    assert!(out.has("ERROR Identity") && out.has("cannot write"), "{}", out.out);
    assert_eq!(w.s.helper_runs(), 0);
}
