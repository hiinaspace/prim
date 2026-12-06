// The update configuration is fixed when `prim` is built, never read from the environment when it
// runs: a release build must not be redirected by a variable in a friend's shell.
//
//   PRIM_UPDATE_ROOT_FILE    The TUF `root.json` this build trusts (a signed file; it holds public keys only).
//                            Absent: updates are off.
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

/// `secs` since the epoch as RFC 3339 UTC (days-to-civil, no dependency).
fn rfc3339(secs: u64) -> String {
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn main() {
    // The earliest time the clock can truthfully read: the update check refuses a clock set before it.
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let built = env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
    println!("cargo:rustc-env=PRIM_UPDATE_BUILT_AT={}", rfc3339(built));
    for v in ["PRIM_UPDATE_ROOT_FILE", "PRIM_UPDATE_FEED_URL", "PRIM_UPDATE_CHANNEL", "PRIM_UPDATE_PACK_ID", "PRIM_PACKAGE_VERSION"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("update_root.json");
    let root = env::var("PRIM_UPDATE_ROOT_FILE").ok().filter(|v| !v.is_empty());
    match &root {
        Some(f) => {
            println!("cargo:rerun-if-changed={f}");
            let bytes = fs::read(f).unwrap_or_else(|e| panic!("PRIM_UPDATE_ROOT_FILE {f}: {e}"));
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("PRIM_UPDATE_ROOT_FILE {f} is not JSON: {e}"));
            assert_eq!(v["signed"]["_type"], "root", "PRIM_UPDATE_ROOT_FILE must be a TUF root.json");
            assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"), "that file holds a private key");
            fs::write(&out, bytes).unwrap();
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
    assert!(pack != "Prim", "pack id Prim is the friends release; this build only knows beta pack ids");
    println!("cargo:rustc-env=PRIM_UPDATE_CHANNEL={channel}");
    println!("cargo:rustc-env=PRIM_UPDATE_PACK_ID={pack}");
    let ver = env::var("PRIM_PACKAGE_VERSION").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=PRIM_VERSION_MARKER=PRIM-PACKAGE-VERSION={ver}");
}
