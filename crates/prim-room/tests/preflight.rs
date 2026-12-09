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

#[test]
fn resume_needs_a_saved_room_not_just_a_directory() {
    let d = dir("resume");
    let e = preflight(&Start::Resume, Some(&d), None).unwrap_err().to_string();
    assert!(e.contains("nothing to resume"), "{e}");
    std::fs::write(d.join("room.bin"), b"x").unwrap();
    preflight(&Start::Resume, Some(&d), None).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn found_or_join_into_a_saved_room_says_use_resume() {
    let d = dir("saved");
    std::fs::write(d.join("room.bin"), b"x").unwrap();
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
