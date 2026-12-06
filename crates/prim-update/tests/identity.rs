//! Which file is updated: only the running install, established from kernel facts, never by
//! running something the environment points at.

mod common;

use common::*;
use std::time::Duration;

fn site() -> Site {
    Site::new("beta-linux", "PrimBeta", "1.0.0")
}

fn feed_for(_s: &Site) -> (Server, tempfile::TempDir, Vec<u8>) {
    let mut f = Feed::new(&["beta-linux"]);
    f.packages.push(Pkg::new("beta-linux", "PrimBeta", "2.0.0"));
    let root = f.root_bytes();
    let (srv, d) = serve(&mut f);
    (srv, d, root)
}

#[test]
fn the_running_install_is_found_from_its_parent_process() {
    let s = site();
    let (srv, _d, root) = feed_for(&s);
    let r = s.write_root("root.json", &root);
    let out = s.run(&srv, &r, "detect", &[], &[]);
    assert!(out.has(&format!("OK {}", s.image.display())), "{}", out.out);
}

#[test]
fn a_copy_cannot_update_another_copy() {
    let a = site();
    let b = site();
    let (srv, _d, root) = feed_for(&a);
    let r = a.write_root("root.json", &root);
    // A's own program, told that the install to replace is B's image.
    let image_b = b.image.to_string_lossy().to_string();
    let out = a.run(&srv, &r, "update", &[], &[("APPIMAGE", &image_b)]);
    assert!(out.has("ERROR Identity"), "{}", out.out);
    assert!(b.log().is_empty() && a.log().is_empty(), "something was applied");
    assert!(!b.state_dir().exists(), "B's directory was touched");

    // Even with B running (its image process is alive, idle).
    let mut idle = std::process::Command::new(&b.image);
    idle.args(["-c", "read x"]).stdin(std::process::Stdio::piped());
    let mut idle = idle.spawn().unwrap();
    let out = a.run(&srv, &r, "update", &[], &[("APPIMAGE", &image_b)]);
    let _ = idle.kill();
    let _ = idle.wait();
    assert!(out.has("ERROR Identity"), "{}", out.out);
    assert!(b.log().is_empty() && !b.state_dir().exists());
}

#[test]
fn a_program_outside_the_named_mount_is_refused() {
    let a = site();
    let (srv, _d, root) = feed_for(&a);
    let r = a.write_root("root.json", &root);
    let other = a.base.join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    let o = other.to_string_lossy().to_string();
    let out = a.run(&srv, &r, "detect", &[], &[("APPDIR", &o)]);
    assert!(out.has("REFUSED Identity") && out.has("APPDIR"), "{}", out.out);
}

#[test]
fn the_mount_daemon_route_needs_the_daemon() {
    let s = site();
    let (srv, _d, root) = feed_for(&s);
    let r = s.write_root("root.json", &root);
    let marker = s.base.join("fuse");
    std::fs::write(&marker, b"").unwrap();
    let env = [("APPIMAGE", s.image.to_str().unwrap()), ("APPDIR", s.appdir.to_str().unwrap())];
    let m = marker.to_string_lossy().to_string();
    // No daemon: the claim has nothing behind it.
    let c = s.spawn_plain(&srv, &r, "detect", &["--fuse", &m], &env);
    let out = s.wait(c, Duration::from_secs(30));
    assert!(out.has("REFUSED Identity"), "{}", out.out);
    // A process running the image file that holds the device open: accepted.
    let _daemon = s.fake_daemon(&marker);
    let c = s.spawn_plain(&srv, &r, "detect", &["--fuse", &m], &env);
    let out = s.wait(c, Duration::from_secs(30));
    assert!(out.has("OK "), "{}", out.out);
    // Holding some other file open does not count.
    let c = s.spawn_plain(&srv, &r, "detect", &["--fuse", &s.base.join("not-the-device").to_string_lossy()], &env);
    let out = s.wait(c, Duration::from_secs(30));
    assert!(out.has("REFUSED Identity"), "{}", out.out);
    drop(_daemon);
    assert!(s.leftover_after_grace().is_empty());
}

#[test]
fn an_install_others_can_change_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let s = site();
    let (srv, _d, root) = feed_for(&s);
    let r = s.write_root("root.json", &root);
    let dir = s.image.parent().unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o770)).unwrap();
    let out = s.run(&srv, &r, "detect", &[], &[]);
    assert!(out.has("REFUSED Identity") && out.has("other users"), "{}", out.out);
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(s.run(&srv, &r, "detect", &[], &[]).has("OK "));
}

#[test]
fn state_is_private_all_the_way_down() {
    use std::os::unix::fs::PermissionsExt;
    let s = site();
    let (srv, _d, root) = feed_for(&s);
    assert!(s.check(&srv, &root).has("Staged"));
    let st = s.state_dir();
    let mut dirs = vec![st.clone(), st.join("tuf"), st.join("stage")];
    dirs.push(st.clone());
    for d in dirs {
        let m = std::fs::metadata(&d).unwrap().permissions().mode() & 0o777;
        assert_eq!(m & 0o077, 0, "{} is mode {:o}", d.display(), m);
    }
    for e in std::fs::read_dir(st.join("stage")).unwrap().flatten() {
        let m = e.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(m & 0o077, 0, "{:?} is mode {:o}", e.path(), m);
    }
    // The cache root the process was given is not used for anything.
    assert!(std::fs::read_dir(&s.base).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with("cache-")));
}

/// The hole the outside check found: A's program is inside A's mount, and $APPIMAGE names B, whose
/// own mount daemon is alive. A's program must not be accepted as B's.
#[test]
fn another_installs_live_mount_daemon_does_not_vouch_for_a_wrong_claim() {
    let a = site();
    let b = site();
    let (srv, _d, root) = feed_for(&a);
    let r = a.write_root("root.json", &root);
    let marker = b.base.join("fuse");
    std::fs::write(&marker, b"").unwrap();
    let m = marker.to_string_lossy().to_string();
    let _daemon_b = b.fake_unrelated_daemon(&marker);
    // A's program, A's mount, but the claim names B's image.
    let env = [("APPIMAGE", b.image.to_str().unwrap()), ("APPDIR", a.appdir.to_str().unwrap())];
    let c = a.spawn_plain(&srv, &r, "detect", &["--fuse", &m], &env);
    let out = a.wait(c, Duration::from_secs(30));
    assert!(out.has("REFUSED Identity"), "{}", out.out);
    let c = a.spawn_plain(&srv, &r, "update", &["--fuse", &m], &env);
    let out = a.wait(c, Duration::from_secs(30));
    assert!(out.has("ERROR Identity"), "{}", out.out);
    assert!(!b.state_dir().exists() && b.log().is_empty(), "B was touched");
}

/// Its own daemon (started by the chain that started the program) still works.
#[test]
fn its_own_mount_daemon_vouches_for_the_right_claim() {
    let a = site();
    let (srv, _d, root) = feed_for(&a);
    let r = a.write_root("root.json", &root);
    let marker = a.base.join("fuse");
    std::fs::write(&marker, b"").unwrap();
    let m = marker.to_string_lossy().to_string();
    let _daemon = a.fake_daemon(&marker);
    let env = [("APPIMAGE", a.image.to_str().unwrap()), ("APPDIR", a.appdir.to_str().unwrap())];
    let c = a.spawn_plain(&srv, &r, "detect", &["--fuse", &m], &env);
    assert!(a.wait(c, Duration::from_secs(30)).has("OK "));
}
