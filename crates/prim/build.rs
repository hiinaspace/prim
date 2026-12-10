// The update configuration is fixed when `prim` is built, never read from the environment when it
// runs: a release build must not be redirected by a variable in a friend's shell.
//
//   PRIM_UPDATE_KEYS_FILE    The public keys this build trusts for the release feed: one OpenSSH public
//                            key per line (`ssh-ed25519 ...` or `sk-ssh-ed25519@openssh.com ...`), the
//                            current key and a backup; any one valid signature suffices. Absent: updates
//                            are off.
//   PRIM_UPDATE_FEED_URL     Where the feed lives (`metadata/` and `targets/` beneath it). https, or
//                            http on 127.0.0.1 for test builds.
//   PRIM_UPDATE_CHANNEL      Channel (default beta-linux).
//   PRIM_UPDATE_PACK_ID      Package id (default PrimBeta).
//
// The pack id `Prim` and channels starting `friends-` belong to the friends release. This build refuses
// them: a beta or test binary must never be able to read, or be offered, a friends feed. A friends
// self-update would need its own explicit, reviewed release setting here; there is none yet.
//   PRIM_PACKAGE_VERSION     the package version; also written into the binary as an exact marker
//                            (`PRIM-PACKAGE-VERSION=<v>` and a NUL) that the packers check.
use std::{env, fs, path::PathBuf};

fn feed_ok(u: &str) -> bool {
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c));
    if let Some(r) = u.strip_prefix("http://127.0.0.1:") {
        let (port, path) = r.split_once('/').unwrap_or((r, ""));
        return !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && (path.is_empty() || plain(path));
    }
    if let Some(r) = u.strip_prefix("https://") {
        let (host, path) = r.split_once('/').unwrap_or((r, ""));
        let host_ok = host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || "-.".contains(c)) && !host.starts_with(['.', '-']);
        return host_ok && (path.is_empty() || plain(path));
    }
    false
}

/// One line of the keys file: an OpenSSH ed25519 public key (the runtime parses it for real; this only
/// catches a wrong kind of file, and a private key, at build time).
fn key_line_ok(l: &str) -> bool {
    let mut it = l.split_whitespace();
    let (Some(kind), Some(blob)) = (it.next(), it.next()) else { return false };
    (kind == "ssh-ed25519" || kind == "sk-ssh-ed25519@openssh.com") && blob.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))
}

fn main() {
    for v in ["PRIM_UPDATE_KEYS_FILE", "PRIM_UPDATE_FEED_URL", "PRIM_UPDATE_CHANNEL", "PRIM_UPDATE_PACK_ID", "PRIM_PACKAGE_VERSION"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("update_keys.txt");
    let keys = env::var("PRIM_UPDATE_KEYS_FILE").ok().filter(|v| !v.is_empty());
    match &keys {
        Some(f) => {
            println!("cargo:rerun-if-changed={f}");
            let text = fs::read_to_string(f).unwrap_or_else(|e| panic!("PRIM_UPDATE_KEYS_FILE {f}: {e}"));
            assert!(!text.contains("PRIVATE"), "that file holds a private key");
            let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
            assert!(!lines.is_empty() && lines.len() <= 4, "PRIM_UPDATE_KEYS_FILE must hold between one and four public keys");
            for l in &lines {
                assert!(key_line_ok(l), "PRIM_UPDATE_KEYS_FILE: not an ssh-ed25519 or sk-ssh-ed25519 public key line");
            }
            fs::write(&out, lines.join("\n") + "\n").unwrap();
        }
        None => fs::write(&out, b"").unwrap(),
    }
    let url = env::var("PRIM_UPDATE_FEED_URL").ok().filter(|v| !v.is_empty());
    if let Some(u) = &url {
        assert!(feed_ok(u), "PRIM_UPDATE_FEED_URL must be https://host/... or http://127.0.0.1:PORT/...");
        println!("cargo:rustc-env=PRIM_UPDATE_FEED={}", u.trim_end_matches('/'));
    }
    let channel = env::var("PRIM_UPDATE_CHANNEL").unwrap_or_else(|_| "beta-linux".into());
    let pack = env::var("PRIM_UPDATE_PACK_ID").unwrap_or_else(|_| "PrimBeta".into());
    assert!(!channel.starts_with("friends-"), "channel {channel}: friends channels are not available to this build (no release setting exists yet)");
    let name_ok = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    assert!(name_ok(&channel) && name_ok(&pack), "channel and pack id may only hold letters, digits, - _ . (the signature namespace joins them with ':')");
    assert!(pack != "Prim", "pack id Prim is the friends release; this build only knows beta pack ids");
    println!("cargo:rustc-env=PRIM_UPDATE_CHANNEL={channel}");
    println!("cargo:rustc-env=PRIM_UPDATE_PACK_ID={pack}");
    let ver = env::var("PRIM_PACKAGE_VERSION").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=PRIM_VERSION_MARKER=PRIM-PACKAGE-VERSION={ver}");
}
