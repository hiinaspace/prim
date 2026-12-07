// The update configuration is fixed when `prim` is built, never read from the environment when it
// runs: a release build must not be redirected by a variable in a friend's shell.
//
//   PRIM_UPDATE_PUBKEY_FILE  PEM public key (SPKI) that signs the feed. Absent: updates are off.
//   PRIM_UPDATE_FEED_URL     where the feed lives. This round only http://127.0.0.1:PORT/ is
//                            accepted (test builds); a public host needs a deliberate change here.
//   PRIM_UPDATE_CHANNEL      Velopack channel (default beta-linux).
//   PRIM_UPDATE_PACK_ID      Velopack package id (default PrimBeta).
//
// The pack id `Prim` and channels starting `friends-` belong to the friends release. This build refuses
// them: a beta or test binary must never be able to read, or be offered, a friends feed. A friends
// self-update would need its own explicit, reviewed release setting here; there is none yet.
//   PRIM_PACKAGE_VERSION     the package version; also written into the binary as an exact marker
//                            (`PRIM-PACKAGE-VERSION=<v>` and a NUL) that the packers check.
use std::{env, fs};

fn main() {
    for v in ["PRIM_UPDATE_PUBKEY_FILE", "PRIM_UPDATE_FEED_URL", "PRIM_UPDATE_CHANNEL", "PRIM_UPDATE_PACK_ID", "PRIM_PACKAGE_VERSION"] {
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
    let channel = env::var("PRIM_UPDATE_CHANNEL").unwrap_or_else(|_| "beta-linux".into());
    let pack = env::var("PRIM_UPDATE_PACK_ID").unwrap_or_else(|_| "PrimBeta".into());
    assert!(!channel.starts_with("friends-"), "channel {channel}: friends channels are not available to this build (no release setting exists yet)");
    assert!(pack != "Prim", "pack id Prim is the friends release; this build only knows beta pack ids");
    println!("cargo:rustc-env=PRIM_UPDATE_CHANNEL={channel}");
    println!("cargo:rustc-env=PRIM_UPDATE_PACK_ID={pack}");
    let ver = env::var("PRIM_PACKAGE_VERSION").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=PRIM_VERSION_MARKER=PRIM-PACKAGE-VERSION={ver}");
}
