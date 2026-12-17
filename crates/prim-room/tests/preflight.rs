//! `preflight` is what a start can be refused for without creating anything or asking a peer. The
//! daemon runs it first, and the session runs the same function before a join or resume may
//! replace its implicit room.

use prim_room::daemon::{preflight, Start};

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("prim-preflight-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The bytes of a room the daemon would resume.
fn a_saved_room() -> Vec<u8> {
    use room_core::api::{Config, Timing};
    use room_core::frame::caps;
    use room_core::ids::{Identity, Now};
    use room_core::room::Room;
    let config = Config {
        identity: Identity::from_secret([3u8; 32]),
        member_incarnation: 1,
        daemon_incarnation: 1,
        entropy_seed: [9u8; 32],
        timing: Timing::default(),
        caps: caps::R0,
    };
    Room::found(config, Now { mono_us: 0, unix_ms: 1 }, &[]).persist().encode()
}

#[test]
fn resume_needs_a_saved_room_not_just_a_directory() {
    let d = dir("resume");
    let e = preflight(&Start::Resume, Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("nothing to resume"), "{e}");
    std::fs::write(d.join("room.bin"), a_saved_room()).unwrap();
    preflight(&Start::Resume, Some(&d), None).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// A saved room the daemon cannot decode is refused by preflight, so the session finds out before
/// it gives up the room it is in, and the daemon says the same thing when it is asked.
#[test]
fn a_saved_room_that_does_not_decode_is_refused() {
    let d = dir("undecodable");
    std::fs::write(d.join("room.bin"), b"x").unwrap();
    let e = preflight(&Start::Resume, Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("room.bin"), "{e}");
    let mut cut = a_saved_room();
    cut.truncate(cut.len() / 2);
    std::fs::write(d.join("room.bin"), cut).unwrap();
    assert!(preflight(&Start::Resume, Some(&d), None).is_err(), "a truncated room.bin passed");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn found_or_join_into_a_saved_room_says_use_resume() {
    let d = dir("saved");
    std::fs::write(d.join("room.bin"), a_saved_room()).unwrap();
    let e = preflight(&Start::Found { meta: vec![] }, Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("use resume"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_bad_token_is_refused_and_a_fresh_found_is_not() {
    let d = dir("token");
    let e = preflight(&Start::Join("not a token".into()), Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("bad invite token"), "{e}");
    preflight(&Start::Found { meta: vec![] }, Some(&d), None).unwrap();
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "preflight made something");
    let _ = std::fs::remove_dir_all(&d);
}

/// A room.bin that decodes but that `Room::resume` would refuse (no genesis), and the identity and
/// incarnation files the daemon reads before it builds the room, are checked by preflight too.
#[test]
fn what_the_daemon_would_fail_to_resume_from_is_refused() {
    use room_core::room::Persisted;
    let d = dir("resume-deep");
    let mut p = Persisted::decode(&a_saved_room()).unwrap();
    p.records.clear();
    std::fs::write(d.join("room.bin"), p.encode()).unwrap();
    assert!(preflight(&Start::Resume, Some(&d), None).is_err(), "a room with no genesis passed");
    std::fs::write(d.join("room.bin"), a_saved_room()).unwrap();
    preflight(&Start::Resume, Some(&d), None).unwrap();
    std::fs::write(d.join("identity.key"), [0u8; 5]).unwrap();
    let e = preflight(&Start::Resume, Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("identity.key"), "{e}");
    std::fs::write(d.join("identity.key"), [3u8; 32]).unwrap();
    preflight(&Start::Resume, Some(&d), None).unwrap();
    std::fs::write(d.join("incarnation"), [0u8; 3]).unwrap();
    let e = preflight(&Start::Resume, Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("incarnation"), "{e}");
    std::fs::write(d.join("incarnation"), 7u32.to_le_bytes()).unwrap();
    preflight(&Start::Resume, Some(&d), None).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}
