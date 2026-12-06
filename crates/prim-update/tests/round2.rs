//! Second-round properties: what survives between runs (the clock, rotated roots), what a staged
//! package is checked against when it is applied, what a package says about itself, and how a
//! damaged or hostile state fails. Real processes, a real HTTP server, throwaway keys.

mod common;

use common::feed::at;
use common::*;
use std::time::Duration;

fn site() -> Site {
    Site::new("beta-linux", "PrimBeta", "1.0.0")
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

// ---- the clock ----

#[test]
fn the_latest_time_seen_is_saved_and_a_clock_set_back_is_refused_in_plain_words() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    assert!(s.saved_bytes("latest_known_time.json").is_some(), "the time floor was not saved");
    let ts_before = s.saved_bytes("timestamp.json");
    // The clock was corrected backwards: the saved time is now in the future.
    let later = serde_json::to_vec(&at(86_400)).unwrap();
    std::fs::write(s.state_dir().join("tuf/latest_known_time.json"), later).unwrap();
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR Clock"), "{}", r.out);
    assert!(r.has("latest_known_time.json") && r.has("clock"), "the message must name the file and the cause: {}", r.out);
    assert_eq!(ts_before, s.saved_bytes("timestamp.json"), "state changed on a refused check");
}

#[test]
fn a_first_run_with_a_clock_before_the_build_is_refused_and_one_after_it_is_not() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.write_root("root.json", &root);
    let built = at(86_400); // "built tomorrow": the clock reads earlier than the build
    let out = s.run(&srv, &r, "check", &["--built-at", &built], &[]);
    assert!(out.has("ERROR Clock"), "{}", out.out);
    assert!(s.saved("timestamp.json").is_none(), "nothing may be saved by a refused first contact");
    let built = at(-86_400);
    let out = s.run(&srv, &r, "check", &["--built-at", &built], &[]);
    assert!(out.has("OUTCOME Staged"), "{}", out.out);
}

#[test]
fn a_clock_far_ahead_sees_expired_metadata_and_saves_no_time() {
    let s = site();
    let mut f = good();
    f.expires_timestamp = -3600; // what a clock far in the future makes of any feed
    let (srv, _d, root) = on_disk(&mut f);
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR Expired"), "{}", r.out);
    assert!(s.saved_bytes("latest_known_time.json").is_none(), "a failed run must not move the time floor");
}

// ---- roots ----

fn rotated_lower(f: &Feed) -> Feed {
    let mut g = f.clone();
    let new_root = Key::new();
    g.root_version = 2;
    g.root_keys = vec![new_root.clone()];
    g.root_signers = vec![f.keys.root.clone(), new_root];
    g.keys.timestamp = Key::new();
    g.keys.snapshot = Key::new();
    g.publish(2); // lower than what was seen under the old keys: the new keys start afresh
    // The targets and channel keys did not rotate, so their versions still only go up.
    g.targets_version = 6;
    for v in g.channel_versions.values_mut() {
        *v = 6;
    }
    g
}

#[test]
fn after_timestamp_and_snapshot_keys_rotate_lower_versions_are_accepted() {
    let s = site();
    let mut f = good();
    f.publish(5);
    let baked = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &baked).has("OUTCOME Staged"));
    assert_eq!(s.saved("timestamp.json"), Some(5));
    let mut g = rotated_lower(&f);
    g.packages = vec![Pkg::new("beta-linux", "PrimBeta", "3.0.0")];
    g.write(d.path());
    let r = s.check(&srv, &baked);
    assert!(r.has("OUTCOME Staged(Version { major: 3"), "{}", r.out);
    assert_eq!(s.saved("root.json"), Some(2));
    assert_eq!(s.saved("timestamp.json"), Some(2));
    assert_eq!(s.saved("snapshot.json"), Some(2));
    assert_eq!(s.saved("targets.json"), Some(6));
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
fn a_chain_of_roots_longer_than_one_run_may_walk_is_finished_over_two_runs() {
    let s = site();
    let mut f = good();
    let baked = f.root_bytes();
    long_chain(&mut f, 40);
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    let r = s.check(&srv, &baked);
    assert!(r.has("ERROR"), "the first run cannot finish a 40-root chain: {}", r.out);
    let saved = s.saved("root.json").unwrap_or(0);
    assert!(saved >= 30, "the roots verified so far were not kept (saved {saved}): {}", r.out);
    assert!(s.saved("timestamp.json").is_none(), "no roles may be saved by a run that failed");
    let r = s.check(&srv, &baked);
    assert!(r.has("OUTCOME Staged"), "the second run must pick up where the first stopped: {}", r.out);
    assert_eq!(s.saved("root.json"), Some(40));
}

#[test]
fn a_failed_load_never_leaves_new_roles_beside_old_ones() {
    let s = site();
    let mut f = good();
    f.publish(5);
    let baked = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &baked).has("OUTCOME Staged"));
    let before: Vec<_> = ["timestamp.json", "snapshot.json", "targets.json"].iter().map(|n| s.saved_bytes(n)).collect();
    // A root rotation that keeps the roles' keys, with timestamp going backwards: refused.
    let mut g = f.clone();
    let nr = Key::new();
    g.root_version = 2;
    g.root_keys = vec![nr.clone()];
    g.root_signers = vec![f.keys.root.clone(), nr];
    g.publish(2);
    g.write(d.path());
    let r = s.check(&srv, &baked);
    assert!(r.has("ERROR Behind"), "{}", r.out);
    let after: Vec<_> = ["timestamp.json", "snapshot.json", "targets.json"].iter().map(|n| s.saved_bytes(n)).collect();
    assert_eq!(before, after, "roles changed by a refused run");
    // Nothing is stranded: the honest feed (versions above what was seen) still works.
    let mut h = g.clone();
    h.packages = vec![Pkg::new("beta-linux", "PrimBeta", "3.0.0")];
    h.publish(9);
    h.write(d.path());
    assert!(s.check(&srv, &baked).has("OUTCOME Staged(Version { major: 3"));
}

// ---- a staged package is checked again when it is applied ----

#[test]
fn a_newer_check_that_withdraws_the_staged_package_clears_it() {
    let s = site();
    let mut f = good();
    let (srv, d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    let mut g = f.clone();
    g.packages.clear();
    g.publish(2);
    g.write(d.path());
    let r = s.check(&srv, &root);
    assert!(r.has("UpToDate"), "{}", r.out);
    assert!(s.staged().is_empty(), "the withdrawn package stayed staged: {:?}", s.staged());
}

#[test]
fn metadata_learned_offline_of_the_check_still_stops_a_withdrawn_package_at_apply() {
    let s = site();
    let mut f = good();
    let (srv, d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    // A check-only run commits the newer metadata but stages nothing.
    let mut g = f.clone();
    g.packages.clear();
    g.publish(2);
    g.write(d.path());
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &["--check"], &[]).has("OUTCOME"));
    assert_eq!(s.saved("timestamp.json"), Some(2));
    let out = s.run(&srv, &r, "apply", &[], &[]);
    assert!(out.has("ERROR State") && out.has("no longer offered"), "{}", out.out);
    assert!(s.log().is_empty(), "the helper ran for a withdrawn package");
    assert!(s.staged().is_empty());
}

#[test]
fn a_package_whose_signed_hash_changed_is_not_applied() {
    let s = site();
    let mut f = good();
    let (srv, d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    let mut g = f.clone();
    g.packages[0].bytes.push(0); // the same version, different bytes
    g.publish(2);
    g.write(d.path());
    let r = s.write_root("root.json", &root);
    assert!(s.run(&srv, &r, "check", &["--check"], &[]).has("OUTCOME"));
    let out = s.run(&srv, &r, "apply", &[], &[]);
    assert!(out.has("ERROR State"), "{}", out.out);
    assert!(s.log().is_empty());
}

#[test]
fn metadata_that_expired_beyond_the_offline_grace_between_stage_and_apply_stops_the_apply() {
    let s = site();
    let mut f = good();
    f.expires_timestamp = 3;
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    std::thread::sleep(Duration::from_millis(4500));
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "apply", &["--grace-ms", "1000"], &[]);
    assert!(out.has("ERROR Expired") && out.has("checked again"), "{}", out.out);
    assert!(s.log().is_empty(), "applied on expired metadata");
    assert_eq!(s.staged().len(), 2, "the package is kept for when the feed is checked again");
    // Inside the grace it is a laptop that was off for a while: installed.
    let out = s.run(&srv, &r, "apply", &[], &[]);
    assert!(out.has("APPLIED Some"), "{}", out.out);
}

// ---- what a package says about itself ----

#[test]
fn a_package_that_is_not_what_the_signed_entry_says_is_not_staged() {
    type Tweak = Box<dyn Fn(&mut Pkg)>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("other pack inside", Box::new(|p| { p.embed_pack = "Other".into(); p.rebuild(); })),
        ("other version inside", Box::new(|p| { p.embed_version = "3.0.0".into(); p.rebuild(); })),
        ("other channel inside", Box::new(|p| { p.embed_channel = Some("friends-linux".into()); p.rebuild(); })),
        ("not an archive", Box::new(|p| p.bytes = b"2.0.0\nnot a zip".to_vec())),
    ];
    for (name, tweak) in cases {
        let s = site();
        let mut f = Feed::new(&["beta-linux"]);
        let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
        tweak(&mut p);
        f.packages.push(p);
        let (srv, _d, root) = on_disk(&mut f);
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR Package"), "{name}: {}", r.out);
        assert!(s.staged().is_empty(), "{name}: {:?}", s.staged());
    }
}

#[test]
fn the_version_recorded_for_a_staged_package_is_the_one_inside_it() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    let rec = std::fs::read_to_string(s.state_dir().join("stage/staged.json")).unwrap();
    assert!(rec.contains("\"version\":\"2.0.0\""), "{rec}");
}

// ---- a feed that is not ours must not be able to block ours ----

#[test]
fn a_signed_feed_with_nothing_for_our_channel_commits_nothing() {
    let s = site();
    let mut real = Feed::new(&["beta-linux", "try"]);
    real.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
    let root = real.root_bytes();
    // Same keys, but this feed only has the other channel, and has no packages at all.
    let mut other = real.clone();
    other.channel_versions.remove("beta-linux");
    other.packages.clear();
    other.publish(50);
    let (srv, _d) = serve(&mut other);
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR WrongChannel"), "{}", r.out);
    assert!(s.saved("timestamp.json").is_none() && s.saved("snapshot.json").is_none(), "metadata of a feed that is not ours was saved");
    // The intended feed, at low versions, still works.
    let (srv2, _d2) = serve(&mut real);
    assert!(s.check(&srv2, &root).has("OUTCOME Staged"));
}

// ---- damaged state: one rule ----

#[test]
fn a_damaged_staged_record_is_discarded_and_starting_goes_on() {
    let s = site();
    let mut f = good();
    let (srv, _d, root) = on_disk(&mut f);
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    std::fs::write(s.state_dir().join("stage/staged.json"), b"{not json").unwrap();
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "start", &["--wait-bg", "20"], &[]);
    assert!(out.has("applied=none"), "{}", out.out);
    assert!(s.log().is_empty());
    assert!(!out.has("ERROR"), "starting was blocked: {}", out.out);
    // The background check of that very start staged the package again.
    assert!(out.has("BACKGROUND ok Staged"), "the stage stayed blocked: {}", out.out);
}

#[test]
fn a_missing_saved_role_fails_the_check_closed_and_names_the_file() {
    for gone in ["timestamp.json", "snapshot.json", "1.beta-linux.json"] {
        let s = site();
        let mut f = good();
        let (srv, _d, root) = on_disk(&mut f);
        assert!(s.check(&srv, &root).has("OUTCOME Staged"));
        std::fs::remove_file(s.state_dir().join("tuf").join(gone)).unwrap();
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR State") && r.has(gone), "{gone}: {}", r.out);
        // Starting the app is never blocked by it.
        let r = s.write_root("root.json", &root);
        let out = s.run(&srv, &r, "start", &["--wait-bg", "10"], &[]);
        assert!(out.has("STARTED"), "{gone}: {}", out.out);
    }
}

// ---- housekeeping ----

#[test]
fn superseded_channel_metadata_is_pruned() {
    let s = site();
    let mut f = good();
    let root = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    let srv = Server::start(d.path().to_path_buf());
    for v in [1u64, 2, 3] {
        f.publish(v);
        f.write(d.path());
        let r = s.check(&srv, &root);
        assert!(r.has("OUTCOME"), "{}", r.out);
    }
    let mut roles: Vec<String> = std::fs::read_dir(s.state_dir().join("tuf"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".beta-linux.json") || n.ends_with(".try.json"))
        .collect();
    roles.sort();
    assert_eq!(roles, vec!["3.beta-linux.json".to_string(), "3.try.json".to_string()], "old versions of the role files were kept");
}
