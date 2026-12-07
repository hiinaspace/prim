//! The one signature over the feed: sshsig (what `ssh-keygen -Y sign` writes), verified here.
//!
//! The signed bytes are the feed file exactly as published. The namespace is
//! `prim-release:<pack id>:<channel>`, so a feed signed for one channel or pack cannot be served as
//! another. A build trusts a short list of public keys (current plus a backup); any one valid
//! signature suffices. Keys may be `ssh-ed25519` or `sk-ssh-ed25519@openssh.com` (a hardware key:
//! verification needs no device, only the signature's flags, and user presence is required). Nothing
//! is saved: a replayed old signed feed can hide an update, never cause a downgrade (the running
//! version is the floor), and revoking a key takes a new build.

use ssh_key::{Algorithm, HashAlg, PublicKey, SshSig};

use crate::error::{Kind, Result, UpdateError};

pub const MAX_SIGNATURE: u64 = 16 << 10;

/// What the signature is bound to. Neither part may contain `:` (the build refuses such names).
pub fn namespace(pack_id: &str, channel: &str) -> String {
    format!("prim-release:{pack_id}:{channel}")
}

/// The trusted keys. An entry that does not parse, or is not an ed25519 key, makes the whole list
/// unusable: a build whose keys are wrong must not quietly trust fewer of them.
pub fn parse_keys(lines: &[String]) -> Result<Vec<PublicKey>> {
    let mut out = Vec::new();
    for l in lines {
        let k = PublicKey::from_openssh(l.trim()).map_err(|e| UpdateError::new(Kind::Disabled, format!("a signing key baked into this build is unusable ({e}); updating is disabled")))?;
        if !matches!(k.algorithm(), Algorithm::Ed25519 | Algorithm::SkEd25519) {
            return Err(UpdateError::new(Kind::Disabled, format!("a signing key baked into this build is a {} key; only ssh-ed25519 and sk-ssh-ed25519 keys are accepted; updating is disabled", k.algorithm())));
        }
        out.push(k);
    }
    if out.is_empty() {
        return Err(UpdateError::new(Kind::Disabled, "this build carries no update signing keys; updating is disabled"));
    }
    Ok(out)
}

fn refuse(why: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(Kind::Signature, format!("the update feed is not signed by a key this build trusts ({why}); ignoring it"))
}

/// `Ok` when `sig_text` is a valid sshsig by one of `keys` over exactly `feed`, in `namespace`.
pub fn verify(keys: &[PublicKey], namespace: &str, feed: &[u8], sig_text: &[u8]) -> Result<()> {
    let sig = SshSig::from_pem(sig_text).map_err(|e| refuse(format!("the signature file cannot be read: {e}")))?;
    if !matches!(sig.algorithm(), Algorithm::Ed25519 | Algorithm::SkEd25519) {
        return Err(refuse(format!("a {} signature", sig.algorithm())));
    }
    if !matches!(sig.hash_alg(), HashAlg::Sha256 | HashAlg::Sha512) {
        return Err(refuse("an unsupported hash"));
    }
    if sig.namespace() != namespace {
        return Err(refuse(format!("it was made for {}, not {namespace}", sig.namespace())));
    }
    if sig.algorithm() == Algorithm::SkEd25519 {
        // The signature ends with flags (1 byte) and a counter (4 bytes); bit 0 is "user present".
        let b = sig.signature_bytes();
        if b.len() < 5 || b[b.len() - 5] & 1 == 0 {
            return Err(refuse("a hardware-key signature made without touching the key"));
        }
    }
    for k in keys {
        if k.verify(namespace, feed, &sig).is_ok() {
            return Ok(());
        }
    }
    Err(refuse("no trusted key made this signature over these exact bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_key::private::Ed25519Keypair;
    use ssh_key::PrivateKey;

    fn key(seed: u8) -> PrivateKey {
        PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
    }

    fn sign(k: &PrivateKey, ns: &str, msg: &[u8]) -> Vec<u8> {
        k.sign(ns, HashAlg::Sha512, msg).unwrap().to_pem(ssh_key::LineEnding::LF).unwrap().into_bytes()
    }

    fn pubs(k: &[&PrivateKey]) -> Vec<PublicKey> {
        k.iter().map(|k| k.public_key().clone()).collect()
    }

    #[test]
    fn a_trusted_signature_over_the_exact_bytes_in_the_right_namespace_verifies() {
        let (a, b) = (key(1), key(2));
        let ns = namespace("PrimBeta", "beta-linux");
        let s = sign(&b, &ns, b"feed");
        verify(&pubs(&[&a, &b]), &ns, b"feed", &s).expect("the backup key signs");
        for bad in [verify(&pubs(&[&a]), &ns, b"feed", &s), verify(&pubs(&[&a, &b]), &ns, b"feeD", &s), verify(&pubs(&[&b]), &namespace("PrimBeta", "other"), b"feed", &s), verify(&pubs(&[&b]), &ns, b"feed", b"not a signature")] {
            assert_eq!(bad.unwrap_err().kind, Kind::Signature);
        }
    }

    /// A signature `ssh-keygen -Y sign` made with a hardware key (`sk-ssh-ed25519@openssh.com`),
    /// from the `ssh-key` crate's own test data: namespace `example`, message `testing`, user
    /// presence set, counter 9.
    const SK_PUB: &str = "sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29tAAAAINSoElFleH+nN83FoLqqepJjN+y7Gs5lrn7qXjBqQZyuAAAABHNzaDo= user@example.com";
    const SK_SIG: &str = "-----BEGIN SSH SIGNATURE-----
U1NIU0lHAAAAAQAAAEoAAAAac2stc3NoLWVkMjU1MTlAb3BlbnNzaC5jb20AAAAg1KgSUW
V4f6c3zcWguqp6kmM37LsazmWufupeMGpBnK4AAAAEc3NoOgAAAAdleGFtcGxlAAAAAAAA
AAZzaGE1MTIAAABnAAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29tAAAAQC9WcLb5NG
XRdCOHinQIS/MxdnAx7SQMYnyOt5q4+huTWh/Zk/UvWhP+wXl/ikNPlDpgliRq6o3VyKqS
LLo9lQYBAAAACQ==
-----END SSH SIGNATURE-----
";

    #[test]
    fn a_hardware_key_signature_verifies_and_a_tampered_one_does_not() {
        let keys = parse_keys(&[SK_PUB.to_string()]).unwrap();
        verify(&keys, "example", b"testing", SK_SIG.as_bytes()).expect("sk-ssh-ed25519 verifies");
        assert!(verify(&keys, "example", b"testinG", SK_SIG.as_bytes()).is_err());
        assert!(verify(&keys, "other", b"testing", SK_SIG.as_bytes()).is_err());
    }

    /// A signature made by the real `ssh-keygen -Y sign -n prim-release:PrimBeta:beta-linux` (a
    /// throwaway key) over the bytes `feed bytes\n`.
    const KEYGEN_PUB: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHuP1VjNHc+bYB9lkbTg1pPKAWB+htiIzkED6jQ9KACb t";
    const KEYGEN_SIG: &str = "-----BEGIN SSH SIGNATURE-----
U1NIU0lHAAAAAQAAADMAAAALc3NoLWVkMjU1MTkAAAAge4/VWM0dz5tgH2WRtODWk8oBYH
6G2IjOQQPqND0oAJsAAAAgcHJpbS1yZWxlYXNlOlByaW1CZXRhOmJldGEtbGludXgAAAAA
AAAABnNoYTUxMgAAAFMAAAALc3NoLWVkMjU1MTkAAABAGXq875PaJsRUJqNCy8yNK0DVlm
aEcmZY7hfi7OtleRHL7PQ0RSAJztKBOBamLVwLS0t+djVe7PcetSfgfLBjCw==
-----END SSH SIGNATURE-----
";

    #[test]
    fn a_signature_made_by_the_real_ssh_keygen_verifies_only_for_its_channel() {
        let keys = parse_keys(&[KEYGEN_PUB.to_string()]).unwrap();
        let ns = namespace("PrimBeta", "beta-linux");
        verify(&keys, &ns, b"feed bytes\n", KEYGEN_SIG.as_bytes()).expect("ssh-keygen output verifies");
        assert!(verify(&keys, &ns, b"feed bytes", KEYGEN_SIG.as_bytes()).is_err());
        assert!(verify(&keys, &namespace("PrimBeta", "beta-win"), b"feed bytes\n", KEYGEN_SIG.as_bytes()).is_err());
    }

    #[test]
    fn unusable_keys_disable_updating() {
        assert_eq!(parse_keys(&[]).unwrap_err().kind, Kind::Disabled);
        assert_eq!(parse_keys(&["not a key".to_string()]).unwrap_err().kind, Kind::Disabled);
        let rsa = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC8kXs= x";
        assert_eq!(parse_keys(&[rsa.to_string()]).unwrap_err().kind, Kind::Disabled);
    }
}
