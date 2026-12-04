//! What the atproto-plc 0.2.0 crate does with the same inputs. These assertions
//! document its behaviour as of that version; they are findings, not requirements.

mod common;
use atproto_plc::{DidBuilder, Operation, OperationChainValidator, SigningKey, VerifyingKey};
use chrono::{TimeZone, Utc};

fn parse(e: &serde_json::Value) -> Option<Operation> {
    serde_json::from_value(e["operation"].clone()).ok()
}

#[test]
fn its_cids_mostly_do_not_match_the_vectors() {
    let (mut same, mut total) = (0, 0);
    for (name, entries) in common::load("valid") {
        for e in &entries {
            if let Some(op) = parse(e) {
                total += 1;
                let theirs = op.cid().unwrap();
                if theirs == e["cid"].as_str().unwrap() {
                    same += 1;
                } else {
                    println!("{name}: {theirs} != {}", e["cid"].as_str().unwrap());
                }
            }
        }
    }
    println!("atproto-plc CIDs: {same} of {total} match");
    assert!(same < total);
}

#[test]
fn it_never_checks_the_genesis_signature() {
    // validate_chain only verifies when it already holds rotation keys, which it
    // doesn't before the genesis op. A garbage signature passes.
    let entries = &common::load("valid")
        .into_iter()
        .find(|(n, _)| n == "log_bskyapp")
        .unwrap()
        .1;
    let mut op = entries[0]["operation"].clone();
    op["sig"] = serde_json::json!("AAAA");
    let op: Operation = serde_json::from_value(op).unwrap();
    assert!(OperationChainValidator::validate_chain(&[op]).is_ok());
}

#[test]
fn its_builder_derives_a_did_plc_directory_would_not() {
    let (did, op, _) = DidBuilder::new()
        .add_rotation_key(SigningKey::generate_p256())
        .build()
        .unwrap();
    let json = serde_json::to_value(&op).unwrap();
    let real = plc_spike::did_of_genesis(&json).unwrap();
    // It hashes serde_json bytes instead of the DAG-CBOR of the signed op.
    assert_ne!(did.as_str(), real);
    println!("builder: {}  dag-cbor: {real}", did.as_str());
}

#[test]
fn verdicts_on_the_vectors() {
    let mut rows = Vec::new();
    for kind in ["valid", "invalid"] {
        for (name, entries) in common::load(kind) {
            let ops: Option<Vec<Operation>> = entries.iter().map(parse).collect();
            let verdict = match ops {
                None => "parse error".to_string(),
                Some(ops) => {
                    let ts: Vec<_> = entries
                        .iter()
                        .map(|e| {
                            Utc.timestamp_millis_opt(common::ms(e["createdAt"].as_str().unwrap()))
                                .unwrap()
                        })
                        .collect();
                    match OperationChainValidator::validate_chain_with_forks(&ops, &ts) {
                        Ok(_) => "accepts".into(),
                        Err(e) => format!("rejects ({e})"),
                    }
                }
            };
            rows.push(format!("{kind:7} {name:45} {verdict}"));
        }
    }
    println!("{}", rows.join("\n"));
}

#[test]
fn p256_high_s_passes_its_verifier_but_not_ours() {
    let entries = &common::load("invalid")
        .into_iter()
        .find(|(n, _)| n.ends_with("p256_high_s"))
        .unwrap()
        .1;
    let op = &entries[0]["operation"];
    let key = VerifyingKey::from_did_key(op["rotationKeys"][0].as_str().unwrap()).unwrap();
    let data = plc_spike::dag_cbor(&plc_spike::unsigned(op).unwrap()).unwrap();
    let theirs = key.verify_base64url(&data, op["sig"].as_str().unwrap());
    let ours = plc_spike::signer_index(
        &op["rotationKeys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect::<Vec<_>>(),
        op,
    );
    println!("atproto-plc on a high-S P-256 sig: {theirs:?}; plc-spike: {ours:?}");
    assert!(theirs.is_ok());
    assert!(ours.is_err());
}

#[test]
fn its_signature_check_on_the_bad_signature_vectors() {
    // The single-op invalid vectors all pass `validate_chain` because it skips the
    // genesis signature; this asks its verifier directly.
    for (name, entries) in common::load("invalid") {
        if !name.contains("_sig_") {
            continue;
        }
        let op = &entries[0]["operation"];
        let key = VerifyingKey::from_did_key(op["rotationKeys"][0].as_str().unwrap()).unwrap();
        let data = plc_spike::dag_cbor(&plc_spike::unsigned(op).unwrap()).unwrap();
        let r = key.verify_base64url(&data, op["sig"].as_str().unwrap());
        println!(
            "{name:40} atproto-plc verify: {}",
            if r.is_ok() {
                "accepts".to_string()
            } else {
                format!("{r:?}")
            }
        );
    }
}

#[test]
fn only_genesis_cids_differ() {
    for (name, entries) in common::load("valid") {
        for (i, e) in entries.iter().enumerate() {
            if let Some(op) = parse(e) {
                assert_eq!(
                    op.cid().unwrap() == e["cid"].as_str().unwrap(),
                    i > 0,
                    "{name} op {i}"
                );
            }
        }
    }
}
