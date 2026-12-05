//! did:plc-shaped identity operations, verified offline.
//!
//! A spike for the "format-compatible, publish nothing" option in the Spaces report:
//! Prim keeps its own op log in PLC's exact layout, so an identity made here hashes to
//! the same DID plc.directory would compute, without ever talking to the directory.
//!
//! Covered: DAG-CBOR encoding of operations (the subset PLC uses), operation CIDs, DID
//! derivation from the signed genesis op, did:key parsing (P-256, secp256k1, Ed25519),
//! ECDSA verification with PLC's strict rules (64-byte compact, low-S, strict unpadded
//! base64url), and fork resolution by rotation-key priority, with or without PLC's
//! 72-hour window. Not covered: legacy `create` ops, signing (tests sign with p256 directly).

use std::collections::BTreeMap;

use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Structure(String),
    Key(String),
    Sig(String),
    /// Signature verifies under none of the allowed keys.
    NoValidSigner,
    Order(String),
    /// A fork by a higher-priority key, outside the recovery window.
    LateRecovery,
    /// A fork not signed by a strictly higher-priority key.
    NotMorePowerful,
}

// ------------------------------------------------------------------ DAG-CBOR subset

/// The JSON values PLC operations use: null, bool, strings, arrays and string-keyed maps.
/// Numbers are rejected (PLC ops have none).
pub fn dag_cbor(v: &Value) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    enc(v, &mut out)?;
    Ok(out)
}

fn head(major: u8, n: u64, out: &mut Vec<u8>) {
    let m = major << 5;
    match n {
        0..=23 => out.push(m | n as u8),
        24..=0xff => out.extend([m | 24, n as u8]),
        0x100..=0xffff => {
            out.push(m | 25);
            out.extend((n as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(m | 26);
            out.extend((n as u32).to_be_bytes());
        }
        _ => {
            out.push(m | 27);
            out.extend(n.to_be_bytes());
        }
    }
}

fn enc(v: &Value, out: &mut Vec<u8>) -> Result<(), Error> {
    match v {
        Value::Null => out.push(0xf6),
        Value::Bool(b) => out.push(if *b { 0xf5 } else { 0xf4 }),
        Value::String(s) => {
            head(3, s.len() as u64, out);
            out.extend(s.as_bytes());
        }
        Value::Array(a) => {
            head(4, a.len() as u64, out);
            for x in a {
                enc(x, out)?;
            }
        }
        Value::Object(o) => {
            // DAG-CBOR map order: shorter keys first, then bytewise.
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort_by(|a, b| a.len().cmp(&b.len()).then(a.as_bytes().cmp(b.as_bytes())));
            head(5, keys.len() as u64, out);
            for k in keys {
                head(3, k.len() as u64, out);
                out.extend(k.as_bytes());
                enc(&o[k], out)?;
            }
        }
        Value::Number(_) => return Err(Error::Structure("numbers are not used in PLC ops".into())),
    }
    Ok(())
}

/// CIDv1, dag-cbor codec, sha2-256, base32 lower: what PLC puts in `prev`.
pub fn cid(op: &Value) -> Result<String, Error> {
    let digest = Sha256::digest(dag_cbor(op)?);
    let mut bytes = vec![0x01, 0x71, 0x12, 0x20];
    bytes.extend(digest);
    Ok(format!("b{}", BASE32_NOPAD.encode(&bytes).to_lowercase()))
}

/// `did:plc:` + the first 24 base32 characters of sha256 of the signed genesis op.
pub fn did_of_genesis(signed_genesis: &Value) -> Result<String, Error> {
    let digest = Sha256::digest(dag_cbor(signed_genesis)?);
    let b32 = BASE32_NOPAD.encode(&digest).to_lowercase();
    Ok(format!("did:plc:{}", &b32[..24]))
}

// ------------------------------------------------------------------ keys and signatures

#[derive(Debug, Clone)]
pub enum PubKey {
    P256(p256::ecdsa::VerifyingKey),
    K256(k256::ecdsa::VerifyingKey),
    /// Ed25519 is valid in verificationMethods (PLC spec v0.2) but never as a rotation key.
    Ed25519([u8; 32]),
}

fn b58decode(s: &str) -> Result<Vec<u8>, Error> {
    const ALPHA: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut out: Vec<u8> = Vec::new();
    for c in s.bytes() {
        let mut carry = ALPHA
            .iter()
            .position(|a| *a == c)
            .ok_or_else(|| Error::Key("bad base58".into()))? as u32;
        for b in out.iter_mut() {
            carry += (*b as u32) * 58;
            *b = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            out.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let zeros = s.bytes().take_while(|c| *c == b'1').count();
    out.extend(std::iter::repeat_n(0, zeros));
    out.reverse();
    Ok(out)
}

fn b58encode(bytes: &[u8]) -> String {
    const ALPHA: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = Vec::new();
    for &b in bytes {
        let mut carry = b as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let mut s: String = bytes.iter().take_while(|b| **b == 0).map(|_| '1').collect();
    s.extend(digits.iter().rev().map(|d| ALPHA[*d as usize] as char));
    s
}

pub fn parse_did_key(s: &str) -> Result<PubKey, Error> {
    let rest = s
        .strip_prefix("did:key:z")
        .ok_or_else(|| Error::Key(format!("not a base58btc did:key: {s}")))?;
    let b = b58decode(rest)?;
    match b.as_slice() {
        [0x80, 0x24, k @ ..] => p256::ecdsa::VerifyingKey::from_sec1_bytes(k)
            .map(PubKey::P256)
            .map_err(|e| Error::Key(e.to_string())),
        [0xe7, 0x01, k @ ..] => k256::ecdsa::VerifyingKey::from_sec1_bytes(k)
            .map(PubKey::K256)
            .map_err(|e| Error::Key(e.to_string())),
        [0xed, 0x01, k @ ..] if k.len() == 32 => Ok(PubKey::Ed25519(k.try_into().unwrap())),
        _ => Err(Error::Key(format!("unsupported multicodec in {s}"))),
    }
}

pub fn did_key_p256(k: &p256::ecdsa::VerifyingKey) -> String {
    let mut b = vec![0x80, 0x24];
    b.extend(k.to_encoded_point(true).as_bytes());
    format!("did:key:z{}", b58encode(&b))
}

pub fn did_key_ed25519(k: &[u8; 32]) -> String {
    let mut b = vec![0xed, 0x01];
    b.extend(k);
    format!("did:key:z{}", b58encode(&b))
}

/// Verify `sig` (strict unpadded base64url of a 64-byte low-S r||s) over `data`.
pub fn verify(key: &PubKey, data: &[u8], sig: &str) -> Result<(), Error> {
    let raw = BASE64URL_NOPAD
        .decode(sig.as_bytes())
        .map_err(|e| Error::Sig(format!("base64url: {e}")))?;
    if raw.len() != 64 {
        return Err(Error::Sig(format!(
            "{} bytes, want 64 (compact, not DER)",
            raw.len()
        )));
    }
    match key {
        PubKey::P256(k) => {
            use p256::ecdsa::signature::Verifier;
            let s =
                p256::ecdsa::Signature::from_slice(&raw).map_err(|e| Error::Sig(e.to_string()))?;
            if s.normalize_s().is_some() {
                return Err(Error::Sig("high-S".into()));
            }
            k.verify(data, &s)
                .map_err(|_| Error::Sig("bad signature".into()))
        }
        PubKey::K256(k) => {
            use k256::ecdsa::signature::Verifier;
            let s =
                k256::ecdsa::Signature::from_slice(&raw).map_err(|e| Error::Sig(e.to_string()))?;
            if s.normalize_s().is_some() {
                return Err(Error::Sig("high-S".into()));
            }
            k.verify(data, &s)
                .map_err(|_| Error::Sig("bad signature".into()))
        }
        PubKey::Ed25519(_) => Err(Error::Key("Ed25519 can't be a rotation key".into())),
    }
}

/// The op without `sig`: the bytes that are signed.
pub fn unsigned(op: &Value) -> Result<Value, Error> {
    let mut o = op
        .as_object()
        .ok_or_else(|| Error::Structure("op is not an object".into()))?
        .clone();
    o.remove("sig");
    Ok(Value::Object(o))
}

/// Index in `rotation_keys` of the key that signed `op`.
pub fn signer_index(rotation_keys: &[String], op: &Value) -> Result<usize, Error> {
    let data = dag_cbor(&unsigned(op)?)?;
    let sig = op["sig"]
        .as_str()
        .ok_or_else(|| Error::Structure("missing sig".into()))?;
    for (i, k) in rotation_keys.iter().enumerate() {
        let Ok(pk) = parse_did_key(k) else { continue };
        match verify(&pk, &data, sig) {
            Ok(()) => return Ok(i),
            Err(Error::Sig(m)) if m != "bad signature" => return Err(Error::Sig(m)),
            Err(_) => {}
        }
    }
    Err(Error::NoValidSigner)
}

// ------------------------------------------------------------------ state and the log

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub rotation_keys: Vec<String>,
    pub verification_methods: BTreeMap<String, String>,
    pub also_known_as: Vec<String>,
    pub services: BTreeMap<String, (String, String)>,
}

pub fn state_of(op: &Value) -> Result<Option<State>, Error> {
    let t = op["type"].as_str().unwrap_or("");
    match t {
        "plc_tombstone" => Ok(None),
        "plc_operation" => {
            let strs = |v: &Value| -> Result<Vec<String>, Error> {
                v.as_array()
                    .ok_or_else(|| Error::Structure("expected array".into()))?
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .map(String::from)
                            .ok_or_else(|| Error::Structure("expected string".into()))
                    })
                    .collect()
            };
            let rotation_keys = strs(&op["rotationKeys"])?;
            let vm = op["verificationMethods"]
                .as_object()
                .ok_or_else(|| Error::Structure("verificationMethods".into()))?;
            let mut verification_methods = BTreeMap::new();
            for (k, v) in vm {
                let s = v.as_str().ok_or_else(|| Error::Structure("vm".into()))?;
                parse_did_key(s)?;
                verification_methods.insert(k.clone(), s.to_string());
            }
            let mut services = BTreeMap::new();
            for (k, v) in op["services"]
                .as_object()
                .ok_or_else(|| Error::Structure("services".into()))?
            {
                let ty = v["type"]
                    .as_str()
                    .ok_or_else(|| Error::Structure("service type".into()))?;
                let ep = v["endpoint"]
                    .as_str()
                    .ok_or_else(|| Error::Structure("endpoint".into()))?;
                services.insert(k.clone(), (ty.to_string(), ep.to_string()));
            }
            Ok(Some(State {
                rotation_keys,
                verification_methods,
                also_known_as: strs(&op["alsoKnownAs"])?,
                services,
            }))
        }
        other => Err(Error::Structure(format!("unsupported op type {other:?}"))),
    }
}

/// How forks are judged. PLC's directory uses the 72-hour window measured on its own
/// clock; a peer-to-peer Prim has no shared clock and uses priority alone.
#[derive(Debug, Clone, Copy)]
pub enum ForkRule {
    PlcWindow,
    PriorityOnly,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub op: Value,
    pub cid: String,
    pub created_ms: i64,
    pub nullified: bool,
}

/// Replays operations in arrival order, as the directory does, and returns the log
/// with nullification marks. The DID is checked against the genesis op.
pub fn replay(did: &str, ops: &[(Value, i64)], rule: ForkRule) -> Result<Vec<Entry>, Error> {
    let mut log: Vec<Entry> = Vec::new();
    for (op, created_ms) in ops {
        let c = cid(op)?;
        if log.is_empty() {
            if !op["prev"].is_null() {
                return Err(Error::Order("genesis must have prev null".into()));
            }
            if did_of_genesis(op)? != did {
                return Err(Error::Structure("DID does not match genesis".into()));
            }
            let st = state_of(op)?.ok_or_else(|| Error::Structure("genesis tombstone".into()))?;
            signer_index(&st.rotation_keys, op)?;
            log.push(Entry {
                op: op.clone(),
                cid: c,
                created_ms: *created_ms,
                nullified: false,
            });
            continue;
        }
        let prev = op["prev"]
            .as_str()
            .ok_or_else(|| Error::Order("non-genesis op without prev".into()))?;
        let live: Vec<usize> = (0..log.len()).filter(|i| !log[*i].nullified).collect();
        let pos = live
            .iter()
            .position(|i| log[*i].cid == prev)
            .ok_or_else(|| Error::Order("prev is not in the live history".into()))?;
        let base = state_of(&log[live[pos]].op)?
            .ok_or_else(|| Error::Order("op after tombstone".into()))?;
        let disputed = &live[pos + 1..];
        if disputed.is_empty() {
            signer_index(&base.rotation_keys, op)?;
        } else {
            let first = &log[disputed[0]];
            let disputed_signer = signer_index(&base.rotation_keys, &first.op)?;
            let mine = signer_index(&base.rotation_keys[..disputed_signer], op)
                .map_err(|_| Error::NotMorePowerful)?;
            let _ = mine;
            if let ForkRule::PlcWindow = rule {
                let newest = log.iter().map(|e| e.created_ms).max().unwrap();
                if *created_ms <= newest {
                    return Err(Error::Order("timestamps must increase".into()));
                }
                if created_ms - first.created_ms > 72 * 3600 * 1000 {
                    return Err(Error::LateRecovery);
                }
            }
            for i in disputed {
                log[*i].nullified = true;
            }
        }
        log.push(Entry {
            op: op.clone(),
            cid: c,
            created_ms: *created_ms,
            nullified: false,
        });
    }
    Ok(log)
}

/// The current state: the last live op.
pub fn head_state(log: &[Entry]) -> Result<Option<State>, Error> {
    let last = log
        .iter()
        .rev()
        .find(|e| !e.nullified)
        .ok_or(Error::Order("empty".into()))?;
    state_of(&last.op)
}
