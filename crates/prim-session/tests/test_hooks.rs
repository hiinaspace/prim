//! A test-only environment hook must not work in a release build.
//!
//! Every hook that fakes or lifts something the product depends on (a live tray, who may hide the
//! window, killing the session mid-launch) is read through `prim_session::test_hook`, which is
//! `None` without debug assertions. This test fails on a raw `env::var` read of such a name in the
//! session or `prim` sources, and (when the tests themselves run in release) on a hook that
//! answers.

use std::path::Path;

/// Names that are read raw on purpose: they only add logging or a pause, or suppress something.
const ALLOWED: &[&str] = &["PRIM_DAEMON_TEST_SLEEP", "PRIM_WINDOWS_TEST_DIR"];

fn scan(dir: &Path, bad: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            scan(&p, bad);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&p).unwrap();
            for (n, line) in text.lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("//") || !line.contains("env::var") {
                    continue;
                }
                for part in line.split('"').skip(1).step_by(2) {
                    let hook = part.starts_with("PRIM_")
                        && (part.contains("TEST") || part.contains("FROM_ANY") || part.contains("PRIVATE_BUS"));
                    if hook && !ALLOWED.contains(&part) {
                        bad.push(format!("{}:{}: {part} is read with a raw env::var; use prim_session::test_hook", p.display(), n + 1));
                    }
                }
            }
        }
    }
}

#[test]
fn no_test_hook_is_read_raw() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut bad = vec![];
    scan(&root.join("prim-session/src"), &mut bad);
    scan(&root.join("prim/src"), &mut bad);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Every `mutant-*` feature in Cargo.toml is in the release compile guard in `lib.rs`, so a new
/// mutant cannot be forgotten there (`mutant-hide-from-anyone` once was).
#[test]
fn every_mutant_feature_is_in_the_release_guard() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    let guard_end = lib.find("compile_error!").expect("the release guard");
    let guard = &lib[..guard_end];
    let mut found = 0;
    let mut in_features = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_features = t == "[features]";
            continue;
        }
        if in_features && t.starts_with("mutant-") {
            let name = t.split('=').next().unwrap().trim();
            assert!(guard.contains(&format!("feature = \"{name}\"")), "{name} is not in the release compile guard in src/lib.rs");
            found += 1;
        }
    }
    assert!(found >= 4, "read the mutant features from Cargo.toml ({found})");
}

#[test]
fn the_hook_reader_answers_only_with_debug_assertions() {
    std::env::set_var("PRIM_SESSION_HIDE_FROM_ANY", "1");
    let got = prim_session::test_hook("PRIM_SESSION_HIDE_FROM_ANY");
    assert_eq!(got.is_some(), cfg!(debug_assertions));
}
