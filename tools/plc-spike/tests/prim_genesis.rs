//! A Prim-shaped identity: P-256 rotation keys, the install's Ed25519 key as a
//! verification method, an iroh endpoint as a service. Built and checked offline.

use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use plc_spike::*;
use serde_json::{json, Value};

fn p256(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32].into()).unwrap()
}

fn sign(op: Value, key: &SigningKey) -> Value {
    let data = dag_cbor(&op).unwrap();
    let sig: Signature = key.sign(&data);
    let sig = sig.normalize_s().unwrap_or(sig);
    let mut o = op.as_object().unwrap().clone();
    o.insert(
        "sig".into(),
        json!(data_encoding::BASE64URL_NOPAD.encode(&sig.to_bytes())),
    );
    Value::Object(o)
}

fn ed25519_pub(seed: u8) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(&[seed; 32])
        .verifying_key()
        .to_bytes()
}

fn op(rotation: &[&SigningKey], device_seed: u8, endpoint: &str, prev: Option<&str>) -> Value {
    json!({
        "type": "plc_operation",
        "rotationKeys": rotation.iter().map(|k| did_key_p256(k.verifying_key())).collect::<Vec<_>>(),
        "verificationMethods": { "prim": did_key_ed25519(&ed25519_pub(device_seed)) },
        "alsoKnownAs": [],
        "services": { "prim_iroh": { "type": "PrimIrohEndpoint", "endpoint": endpoint } },
        "prev": prev,
    })
}

const HOUR: i64 = 3_600_000;

struct Fixture {
    did: String,
    genesis: Value,
    recovery: SigningKey,
    daily: SigningKey,
}

fn fixture() -> Fixture {
    // Recovery key first: it outranks the daily key in a fork.
    let (recovery, daily) = (p256(1), p256(2));
    let genesis = sign(op(&[&recovery, &daily], 10, "iroh:device-a", None), &daily);
    Fixture {
        did: did_of_genesis(&genesis).unwrap(),
        genesis,
        recovery,
        daily,
    }
}

#[test]
fn genesis_is_self_consistent_and_deterministic() {
    let f = fixture();
    assert!(f.did.starts_with("did:plc:") && f.did.len() == 32);
    assert_eq!(f.did, fixture().did, "same keys, same DID");
    let log = replay(&f.did, &[(f.genesis.clone(), 0)], ForkRule::PriorityOnly).unwrap();
    let st = head_state(&log).unwrap().unwrap();
    assert!(
        matches!(parse_did_key(&st.verification_methods["prim"]).unwrap(), PubKey::Ed25519(k) if k == ed25519_pub(10))
    );
    println!("{} {}", f.did, serde_json::to_string(&f.genesis).unwrap());
}

#[test]
fn device_change_then_recovery_from_a_stolen_daily_key() {
    let f = fixture();
    let g = cid(&f.genesis).unwrap();
    // The daily key moves the identity to a new install.
    let moved = sign(
        op(&[&f.recovery, &f.daily], 11, "iroh:device-b", Some(&g)),
        &f.daily,
    );
    let m = cid(&moved).unwrap();
    // Someone with the daily key points it at their own device.
    let stolen = sign(
        op(&[&f.recovery, &f.daily], 66, "iroh:attacker", Some(&m)),
        &f.daily,
    );
    // The recovery key forks from `moved`, dropping the daily key.
    let recovered = sign(
        op(&[&f.recovery, &p256(3)], 12, "iroh:device-c", Some(&m)),
        &f.recovery,
    );

    for (rule, at, ok) in [
        (ForkRule::PlcWindow, 10 * HOUR, true),
        (ForkRule::PlcWindow, 100 * HOUR, false),
        (ForkRule::PriorityOnly, 100 * HOUR, true),
    ] {
        let ops = [
            (f.genesis.clone(), 0),
            (moved.clone(), HOUR),
            (stolen.clone(), 2 * HOUR),
            (recovered.clone(), at),
        ];
        let r = replay(&f.did, &ops, rule);
        assert_eq!(r.is_ok(), ok, "{rule:?} at {at}: {r:?}");
        if let Ok(log) = r {
            assert_eq!(
                log.iter().map(|e| e.nullified).collect::<Vec<_>>(),
                [false, false, true, false]
            );
            let st = head_state(&log).unwrap().unwrap();
            assert_eq!(st.services["prim_iroh"].1, "iroh:device-c");
        }
    }

    // The daily key can't fork back: it doesn't outrank the recovery key.
    let r = recovered.clone();
    let counter = sign(op(&[&f.daily], 66, "iroh:attacker", Some(&m)), &f.daily);
    let ops = [
        (f.genesis.clone(), 0),
        (moved, HOUR),
        (r, 2 * HOUR),
        (counter, 3 * HOUR),
    ];
    assert_eq!(
        replay(&f.did, &ops, ForkRule::PriorityOnly).unwrap_err(),
        Error::NotMorePowerful
    );
}

#[test]
fn ed25519_cannot_sign_rotations() {
    let f = fixture();
    let mut g = f.genesis.clone();
    g["rotationKeys"] = json!([did_key_ed25519(&ed25519_pub(10))]);
    assert!(matches!(
        signer_index(&[did_key_ed25519(&ed25519_pub(10))], &g),
        Err(Error::NoValidSigner)
    ));
}
