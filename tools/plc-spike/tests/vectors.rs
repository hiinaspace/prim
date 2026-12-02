//! The did-method-plc interop vectors, checked with this crate's own code.

mod common;
use plc_spike::*;

#[test]
fn cids_match() {
    let mut n = 0;
    for kind in ["valid", "invalid"] {
        for (name, entries) in common::load(kind) {
            for e in &entries {
                assert_eq!(
                    cid(&e["operation"]).unwrap(),
                    e["cid"].as_str().unwrap(),
                    "{name}"
                );
                n += 1;
            }
        }
    }
    println!("{n} operation CIDs match");
}

#[test]
fn dids_match() {
    for kind in ["valid", "invalid"] {
        for (name, entries) in common::load(kind) {
            // DIDs from legacy `create` genesis ops hash the same way, so they count too.
            assert_eq!(
                did_of_genesis(&entries[0]["operation"]).unwrap(),
                entries[0]["did"].as_str().unwrap(),
                "{name}"
            );
        }
    }
}

#[test]
fn valid_logs_replay_with_the_same_nullified_marks() {
    let mut checked = 0;
    for (name, entries) in common::load("valid") {
        if common::is_legacy(&entries) {
            println!("skipped {name}: legacy create op");
            continue;
        }
        let did = entries[0]["did"].as_str().unwrap();
        let log = replay(did, &common::ops(&entries), ForkRule::PlcWindow)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let got: Vec<bool> = log.iter().map(|e| e.nullified).collect();
        let want: Vec<bool> = entries
            .iter()
            .map(|e| e["nullified"].as_bool().unwrap())
            .collect();
        assert_eq!(got, want, "{name}");
        checked += 1;
    }
    assert_eq!(checked, 9);
}

#[test]
fn invalid_logs_are_rejected_at_the_last_op() {
    for (name, entries) in common::load("invalid") {
        let did = entries[0]["did"].as_str().unwrap();
        let all = common::ops(&entries);
        let err = replay(did, &all, ForkRule::PlcWindow).expect_err(&name);
        println!("{name}: {err:?}");
        if all.len() > 1 {
            // Everything before the bad op is fine on its own.
            replay(did, &all[..all.len() - 1], ForkRule::PlcWindow)
                .unwrap_or_else(|e| panic!("{name} prefix: {e:?}"));
        }
    }
}

#[test]
fn priority_only_differs_from_plc_only_on_the_slow_recovery() {
    // Without a shared clock, the 72-hour window can't be enforced; everything else holds.
    for (name, entries) in common::load("invalid") {
        let did = entries[0]["did"].as_str().unwrap();
        let r = replay(did, &common::ops(&entries), ForkRule::PriorityOnly);
        assert_eq!(
            r.is_ok(),
            name.ends_with("nullification_too_slow"),
            "{name}: {r:?}"
        );
    }
}
