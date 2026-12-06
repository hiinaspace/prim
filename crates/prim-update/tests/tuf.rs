//! The feed protocol: what a friend's installed copy accepts and refuses, run as real processes
//! against a real HTTP server. Every key is made by the test.

mod common;

use common::*;

fn site() -> Site {
    Site::new("beta-linux", "PrimBeta", "1.0.0")
}

fn good() -> Feed {
    let mut f = Feed::new(&["beta-linux", "try"]);
    f.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
    f
}

/// A feed that also carries another channel, at a higher version, is still ours to read: only our
/// channel's entries are offered.
#[test]
fn a_wrong_channel_entry_with_a_higher_version_in_the_same_feed_is_not_offered() {
    let s = site();
    let mut f = good();
    f.packages.push(Pkg::new("try", "PrimBeta", "99.0.0"));
    let root = f.root_bytes();
    let (srv, _d) = serve(&mut f);
    let r = s.check(&srv, &root);
    assert!(r.has("OUTCOME Staged(Version { major: 2"), "{}", r.out);
    assert_eq!(s.staged(), vec!["PrimBeta-2.0.0-full.nupkg".to_string(), "staged.json".to_string()]);
}

#[test]
fn a_good_feed_is_staged_and_remembered() {
    let s = site();
    let mut f = good();
    let root = f.root_bytes();
    let (srv, _d) = serve(&mut f);
    let r = s.check(&srv, &root);
    assert!(r.has("OUTCOME Staged(Version { major: 2"), "{}", r.out);
    assert_eq!(s.staged(), vec!["PrimBeta-2.0.0-full.nupkg".to_string(), "staged.json".to_string()]);
    for n in ["root.json", "timestamp.json", "snapshot.json", "targets.json", "1.beta-linux.json"] {
        assert!(s.saved(n).is_some(), "{n} not saved");
    }
    // Run again: nothing to do, nothing downloaded twice.
    let before = srv.requests().iter().filter(|p| p.starts_with("targets/")).count();
    let r = s.check(&srv, &root);
    assert!(r.has("AlreadyStaged"), "{}", r.out);
    assert_eq!(srv.requests().iter().filter(|p| p.starts_with("targets/")).count(), before);
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn an_expired_role_is_refused_and_nothing_is_saved() {
    for role in ["timestamp", "snapshot", "targets", "channel"] {
        let s = site();
        let mut f = good();
        match role {
            "timestamp" => f.expires_timestamp = -3600,
            "snapshot" => f.expires_snapshot = -3600,
            "targets" => f.expires_targets = -3600,
            _ => f.expires_channel = -3600,
        }
        let root = f.root_bytes();
        let (srv, _d) = serve(&mut f);
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR Expired"), "{role}: {}", r.out);
        assert!(r.has("expired"), "{role}: plain message: {}", r.out);
        assert!(s.saved("timestamp.json").is_none(), "{role}: state was saved");
        assert!(s.staged().is_empty(), "{role}");
    }
}

#[test]
fn a_forged_or_unsigned_role_is_refused() {
    for role in ["timestamp", "snapshot", "targets", "channel"] {
        for how in ["forge", "unsign"] {
            let s = site();
            let mut f = good();
            let r: &'static str = match role {
                "timestamp" => "timestamp",
                "snapshot" => "snapshot",
                "targets" => "targets",
                _ => "channel",
            };
            if how == "forge" {
                f.forge.insert(r);
            } else {
                f.unsigned.insert(r);
            }
            let root = f.root_bytes();
            let (srv, _d) = serve(&mut f);
            let run = s.check(&srv, &root);
            assert!(run.has("ERROR Signature"), "{role} {how}: {}", run.out);
            assert!(s.staged().is_empty(), "{role} {how}");
            assert!(s.saved("timestamp.json").is_none(), "{role} {how}: state was saved");
        }
    }
}

/// Publish version 4 then 5 to one server, as a feed that keeps its old files does.
fn published(f: &mut Feed, dir: &std::path::Path, versions: &[u64]) {
    for v in versions {
        f.publish(*v);
        f.write(dir);
    }
}

#[test]
fn rolled_back_timestamp_snapshot_and_targets_are_refused() {
    for what in ["timestamp", "snapshot", "targets", "channel"] {
        let s = site();
        let mut f = good();
        let root = f.root_bytes();
        let d = tempfile::tempdir().unwrap();
        published(&mut f, d.path(), &[4, 5]);
        let srv = Server::start(d.path().to_path_buf());
        let r = s.check(&srv, &root);
        assert!(r.has("OUTCOME Staged"), "{what}: first run: {}", r.out);
        let before = (s.saved_bytes("timestamp.json"), s.saved_bytes("snapshot.json"), s.saved_bytes("targets.json"));
        assert_eq!(s.saved("timestamp.json"), Some(5));
        // A new publish (6) in which one role has gone back to version 4.
        f.publish(6);
        match what {
            "timestamp" => f.timestamp_version = 4,
            "snapshot" => f.timestamp_points_at = Some(4),
            "targets" => f.targets_version = 4,
            _ => {
                f.channel_versions.insert("beta-linux".into(), 4);
            }
        }
        // The old files for version 4 are still on the server from the first publish.
        f.write(d.path());
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR Behind"), "{what}: {}", r.out);
        assert!(r.has("ignoring"), "{what}: plain message: {}", r.out);
        let after = (s.saved_bytes("timestamp.json"), s.saved_bytes("snapshot.json"), s.saved_bytes("targets.json"));
        assert_eq!(before, after, "{what}: saved state changed");
    }
}

#[test]
fn a_wrong_channel_feed_with_high_versions_is_refused_and_poisons_nothing() {
    let s = site();
    let mut f = good();
    let root = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    published(&mut f, d.path(), &[2]);
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    assert_eq!(s.saved("timestamp.json"), Some(2));

    // Same root and keys, but the feed now only carries `try`, at enormous versions.
    let d2 = tempfile::tempdir().unwrap();
    let mut w = Feed::new(&["try"]);
    w.keys = f.keys.clone();
    w.root_keys = f.root_keys.clone();
    w.root_signers = f.root_signers.clone();
    w.packages.push(Pkg::new("try", "PrimBeta", "99.0.0"));
    w.publish(999);
    w.write(d2.path());
    let srv2 = Server::start(d2.path().to_path_buf());
    let r = s.check(&srv2, &root);
    assert!(r.has("ERROR WrongChannel"), "{}", r.out);
    assert!(r.has("beta-linux") && r.has("ignoring"), "{}", r.out);
    assert!(!srv2.requests().iter().any(|p| p.starts_with("targets/")), "a package was fetched from a wrong-channel feed");
    assert_eq!(s.saved("timestamp.json"), Some(2), "the wrong-channel feed's versions were saved");

    // The real feed, at an ordinary next version, is still accepted.
    f.packages = vec![Pkg::new("beta-linux", "PrimBeta", "3.0.0")];
    published(&mut f, d.path(), &[3]);
    let r = s.check(&srv, &root);
    assert!(r.has("OUTCOME Staged(Version { major: 3"), "{}", r.out);
    assert_eq!(s.saved("timestamp.json"), Some(3));
}

/// A first-ever check against another channel's feed with huge versions: refused, and nothing is
/// saved, so the real feed (at ordinary versions) is still accepted afterwards.
#[test]
fn a_wrong_channel_feed_on_a_fresh_install_saves_nothing() {
    let s = site();
    let mut f = good();
    let root = f.root_bytes();
    let d2 = tempfile::tempdir().unwrap();
    let mut w = Feed::new(&["try"]);
    w.keys = f.keys.clone();
    w.root_keys = f.root_keys.clone();
    w.root_signers = f.root_signers.clone();
    w.packages.push(Pkg::new("try", "PrimBeta", "99.0.0"));
    w.publish(999);
    w.write(d2.path());
    let srv2 = Server::start(d2.path().to_path_buf());
    let r = s.check(&srv2, &root);
    assert!(r.has("ERROR WrongChannel"), "{}", r.out);
    for n in ["timestamp.json", "snapshot.json", "targets.json"] {
        assert!(s.saved(n).is_none(), "{n} was saved from a wrong-channel feed");
    }
    let d = tempfile::tempdir().unwrap();
    published(&mut f, d.path(), &[2]);
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
}

#[test]
fn entries_that_lie_about_channel_pack_or_name_are_refused() {
    type Tweak = Box<dyn Fn(&mut Pkg)>;
    let cases: Vec<(&str, Tweak)> = vec![
        ("channel field", Box::new(|p| p.custom_channel = Some("friends-linux".into()))),
        ("pack field", Box::new(|p| p.custom_pack = Some("Prim".into()))),
        ("version field", Box::new(|p| p.custom_version = Some("9.9.9".into()))),
        ("kind", Box::new(|p| p.custom_kind = Some("velopack-delta".into()))),
        ("file name", Box::new(|p| p.file = Some("Other-2.0.0-full.nupkg".into()))),
    ];
    for (name, tweak) in cases {
        let s = site();
        let mut f = Feed::new(&["beta-linux"]);
        let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
        tweak(&mut p);
        f.packages.push(p);
        let root = f.root_bytes();
        let (srv, _d) = serve(&mut f);
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR Malformed"), "{name}: {}", r.out);
        assert!(s.staged().is_empty(), "{name}");
    }
}

#[test]
fn a_delegated_key_cannot_sign_another_channels_files() {
    let s = site();
    let mut f = good();
    // The `try` role's key lists a beta-linux package.
    let mut p = Pkg::new("beta-linux", "PrimBeta", "2.0.0");
    p.role = "try".into();
    f.packages = vec![p];
    let root = f.root_bytes();
    let (srv, _d) = serve(&mut f);
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR"), "{}", r.out);
    assert!(!r.has("Staged"), "{}", r.out);
    assert!(s.staged().is_empty());
    assert!(!srv.requests().iter().any(|p| p.starts_with("targets/")));
}

fn rotated(f: &Feed, signers: &str) -> Feed {
    let mut g = f.clone();
    let new_root = Key::new();
    g.root_version = 2;
    g.root_keys = vec![new_root.clone()];
    g.root_signers = match signers {
        "both" => vec![f.keys.root.clone(), new_root],
        "old" => vec![f.keys.root.clone()],
        _ => vec![new_root],
    };
    g.keys.timestamp = Key::new(); // the rotation matters: the old timestamp key is retired
    g.publish(2);
    g
}

#[test]
fn root_rotation_is_accepted_and_remembered() {
    let s = site();
    let mut f = good();
    let baked = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    f.publish(1);
    f.write(d.path());
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &baked).has("OUTCOME Staged"));
    assert_eq!(s.saved("root.json"), Some(1));

    let mut g = rotated(&f, "both");
    g.write(d.path());
    let r = s.check(&srv, &baked);
    // Already staged 2.0.0, so the second run is "already staged"; the point is that it passed.
    assert!(r.has("OUTCOME"), "{}", r.out);
    assert!(!r.has("ERROR"), "{}", r.out);
    assert_eq!(s.saved("root.json"), Some(2), "{}", r.out);

    // Later, the feed is signed with the rotated keys and the app still carries the old root.
    g.packages = vec![Pkg::new("beta-linux", "PrimBeta", "3.0.0")];
    g.publish(3);
    g.write(d.path());
    let r = s.check(&srv, &baked);
    assert!(r.has("OUTCOME Staged(Version { major: 3"), "{}", r.out);
    // And the old key alone no longer works for new metadata.
    let mut old = f.clone();
    old.packages = vec![Pkg::new("beta-linux", "PrimBeta", "4.0.0")];
    old.publish(9);
    let d2 = tempfile::tempdir().unwrap();
    old.write(d2.path());
    let mut r2 = rotated(&old, "both");
    r2.keys.timestamp = f.keys.timestamp.clone(); // the retired timestamp key signs
    r2.publish(10);
    r2.write(d2.path());
    let srv2 = Server::start(d2.path().to_path_buf());
    let r = s.check(&srv2, &baked);
    assert!(r.has("ERROR Signature"), "{}", r.out);
}

#[test]
fn a_root_that_is_unsigned_by_old_or_new_keys_or_skips_a_version_is_refused() {
    for how in ["old", "new", "skip"] {
        let s = site();
        let mut f = good();
        let baked = f.root_bytes();
        let mut g = rotated(&f, if how == "skip" { "both" } else { how });
        if how == "skip" {
            g.root_version = 3; // no version 2 on the server
            g.roots.clear();
        } else {
            g.roots = f.roots.clone();
        }
        let d = tempfile::tempdir().unwrap();
        g.write(d.path());
        let srv = Server::start(d.path().to_path_buf());
        let r = s.check(&srv, &baked);
        assert!(r.has("ERROR Signature"), "{how}: {}", r.out);
        assert!(s.staged().is_empty(), "{how}");
        assert_eq!(s.saved("root.json"), None, "{how}: nothing is saved");
    }
}

#[test]
fn a_stale_cdn_copy_is_ignored_and_a_half_published_feed_is_retried() {
    let s = site();
    let mut f = good();
    let root = f.root_bytes();
    let d = tempfile::tempdir().unwrap();
    published(&mut f, d.path(), &[4, 5]);
    let srv = Server::start(d.path().to_path_buf());
    assert!(s.check(&srv, &root).has("OUTCOME Staged"));
    let before = s.saved_bytes("timestamp.json");

    // An edge that still has the old timestamp.json (version 4 signed content).
    let old_ts = std::fs::read(d.path().join("metadata/timestamp.json")).unwrap();
    f.timestamp_version = 4;
    f.snapshot_version = 4;
    f.targets_version = 4;
    f.channel_versions.insert("beta-linux".into(), 4);
    f.channel_versions.insert("try".into(), 4);
    let mut stale = f.clone();
    let d_old = tempfile::tempdir().unwrap();
    stale.write(d_old.path());
    let stale_ts = std::fs::read(d_old.path().join("metadata/timestamp.json")).unwrap();
    std::fs::write(d.path().join("metadata/timestamp.json"), stale_ts).unwrap();
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR Behind") && r.has("ignoring"), "{}", r.out);
    assert_eq!(before, s.saved_bytes("timestamp.json"), "state moved on a stale copy");
    std::fs::write(d.path().join("metadata/timestamp.json"), old_ts).unwrap();

    // A new publish whose snapshot has not reached the edge yet.
    f.packages = vec![Pkg::new("beta-linux", "PrimBeta", "3.0.0")];
    f.publish(6);
    f.write(d.path());
    srv.rule("metadata/6.snapshot.json", Behavior::NotFound);
    let r = s.check(&srv, &root);
    assert!(r.has("ERROR Unreachable"), "{}", r.out);
    assert!(r.has("retry"), "{}", r.out);
    assert_eq!(s.saved("timestamp.json"), Some(5), "half a publish was saved");
    srv.clear_rules();
    let r = s.check(&srv, &root);
    assert!(r.has("OUTCOME Staged(Version { major: 3"), "{}", r.out);
    assert_eq!(s.saved("timestamp.json"), Some(6));
}

#[test]
fn a_package_that_differs_from_its_signed_hash_is_discarded() {
    for how in ["flip", "short", "long"] {
        let s = site();
        let mut f = good();
        let root = f.root_bytes();
        let (srv, _d) = serve(&mut f);
        let mut bytes = f.packages[0].bytes.clone();
        match how {
            "flip" => {
                let n = bytes.len() - 1;
                bytes[n] ^= 1;
            }
            "short" => bytes.truncate(bytes.len() - 10),
            _ => bytes.extend_from_slice(b"extra"),
        }
        srv.rule("targets/", Behavior::Replace(bytes));
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR Package") || r.has("ERROR Unreachable"), "{how}: {}", r.out);
        assert!(s.staged().is_empty(), "{how}: {:?}", s.staged());
    }
}

#[test]
fn saved_state_that_cannot_be_read_stops_the_update_and_is_never_reset() {
    for how in ["garbage", "empty", "unreadable", "wrong-shape", "wrong-shape-root"] {
        let s = site();
        let mut f = good();
        let root = f.root_bytes();
        let d = tempfile::tempdir().unwrap();
        published(&mut f, d.path(), &[5]);
        let srv = Server::start(d.path().to_path_buf());
        assert!(s.check(&srv, &root).has("OUTCOME Staged"));
        let p = s.state_dir().join(if how == "wrong-shape-root" { "tuf/root.json" } else { "tuf/timestamp.json" });
        match how {
            "garbage" => std::fs::write(&p, b"{not json").unwrap(),
            "empty" => std::fs::write(&p, b"").unwrap(),
            "wrong-shape" | "wrong-shape-root" => std::fs::write(&p, br#"{"signed":{"version":1},"signatures":[]}"#).unwrap(),
            _ => {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0)).unwrap();
            }
        }
        // A feed that would otherwise be accepted (a newer version).
        f.packages = vec![Pkg::new("beta-linux", "PrimBeta", "3.0.0")];
        published(&mut f, d.path(), &[6]);
        let r = s.check(&srv, &root);
        assert!(r.has("ERROR State"), "{how}: {}", r.out);
        assert!(r.has("not resetting") || r.has("not updating"), "{how}: {}", r.out);
        if how != "unreadable" {
            let now = std::fs::read(&p).unwrap();
            assert!(now.len() < 100, "{how}: the damaged file was replaced");
        }
        assert!(!r.has("Staged"), "{how}");
    }
}
