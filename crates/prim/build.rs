// The update configuration is fixed when `prim` is built, never read from the environment when it
// runs: a release build must not be redirected by a variable in a friend's shell.
//
//   PRIM_UPDATE_PUBKEY_FILE  PEM public key (SPKI) that signs the feed. Absent: updates are off.
//   PRIM_UPDATE_FEED_URL     where the feed lives. This round only http://127.0.0.1:PORT/ is
//                            accepted (test builds); a public host needs a deliberate change here.
//   PRIM_UPDATE_CHANNEL      Velopack channel (default beta-linux).
//   PRIM_UPDATE_PACK_ID      Velopack package id (default PrimBeta).
use std::{env, fs};

fn main() {
    for v in ["PRIM_UPDATE_PUBKEY_FILE", "PRIM_UPDATE_FEED_URL", "PRIM_UPDATE_CHANNEL", "PRIM_UPDATE_PACK_ID"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let key = env::var("PRIM_UPDATE_PUBKEY_FILE").ok().filter(|v| !v.is_empty());
    let url = env::var("PRIM_UPDATE_FEED_URL").ok().filter(|v| !v.is_empty());
    if let Some(f) = &key {
        println!("cargo:rerun-if-changed={f}");
        let pem = fs::read_to_string(f).unwrap_or_else(|e| panic!("PRIM_UPDATE_PUBKEY_FILE {f}: {e}"));
        assert!(pem.contains("BEGIN PUBLIC KEY"), "PRIM_UPDATE_PUBKEY_FILE must hold a PEM public key (SPKI)");
        assert!(!pem.contains("PRIVATE"), "that is a private key");
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
        println!("cargo:rustc-env=PRIM_UPDATE_PUBKEY_B64={body}");
    }
    if let Some(u) = &url {
        let ok = u.strip_prefix("http://127.0.0.1:").is_some_and(|r| {
            let (port, path) = r.split_once('/').unwrap_or((r, ""));
            !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && path.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
        });
        assert!(ok, "PRIM_UPDATE_FEED_URL must be http://127.0.0.1:PORT/... in this build (no public host yet)");
        println!("cargo:rustc-env=PRIM_UPDATE_FEED={}", u.trim_end_matches('/'));
    }
    println!("cargo:rustc-env=PRIM_UPDATE_CHANNEL={}", env::var("PRIM_UPDATE_CHANNEL").unwrap_or_else(|_| "beta-linux".into()));
    println!("cargo:rustc-env=PRIM_UPDATE_PACK_ID={}", env::var("PRIM_UPDATE_PACK_ID").unwrap_or_else(|_| "PrimBeta".into()));
}
