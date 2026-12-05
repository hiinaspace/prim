//! In-app updater for an installed copy (the Velopack AppImage layout `tools/pack-prim.py` makes).
//!
//! `prim play` calls [`on_start`] before it starts anything; `prim update [--check]` runs the same
//! steps on request. The steps are ours, the replacing is Velopack's own `UpdateNix` (shipped in the
//! install next to `prim`):
//!
//!   1. fetch `releases.<channel>.signed.json` from the feed this build was configured with
//!   2. verify its RSA-PSS/SHA-256 signature with the public key pinned in this binary
//!   3. check channel and pack id, pick the newest Full release above our own version (semver)
//!   4. download the package (or, when we kept the previous full package, the small delta and
//!      `UpdateNix patch` it), check size and sha256 against the signed feed
//!   5. `UpdateNix apply --package ...`, then start the new copy
//!
//! Everything that can go wrong before step 5 leaves the running version untouched, and a failure
//! anywhere never stops the caller from starting the current version. The key, the feed address,
//! the channel and the pack id are fixed by `build.rs` at build time; nothing here reads them from
//! the environment. Only plain `http://127.0.0.1:PORT` feeds are accepted in this build.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use semver::Version;
use serde_json::Value;

const PUBKEY_B64: Option<&str> = option_env!("PRIM_UPDATE_PUBKEY_B64");
const FEED: Option<&str> = option_env!("PRIM_UPDATE_FEED");
const CHANNEL: &str = env!("PRIM_UPDATE_CHANNEL");
const PACK_ID: &str = env!("PRIM_UPDATE_PACK_ID");

const FEED_LIMIT: u64 = 2 << 20;
const PACKAGE_LIMIT: u64 = 1 << 30;
const IO_TIMEOUT: Duration = Duration::from_secs(8);
const DEADLINE: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub version: Version,
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

/// What the signed feed says to do from `current`.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub full: Asset,
    /// A delta whose base is exactly `current`, with the target's full asset to check the result.
    pub delta: Option<Asset>,
    /// The signed per-file digests of the full package (`PackageContents`): a patched package is
    /// not byte-identical to the full one, so its files are compared one by one instead.
    pub contents: Option<Value>,
}

pub fn current_version() -> Option<Version> {
    Version::parse(prim_client::PACKAGE_VERSION).ok()
}

fn install_root() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize()?.parent().context("no install directory")?.to_path_buf())
}

fn cache_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("no HOME or XDG_CACHE_HOME")?;
    let d = base.join("prim/updates");
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

// ---- verifying the feed ---------------------------------------------------------------------

/// A DER element at the start of `b`: (tag, content, rest).
fn der(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&l0, b) = b.split_first()?;
    let (len, b) = if l0 < 0x80 {
        (l0 as usize, b)
    } else {
        let n = (l0 & 0x7f) as usize;
        if n == 0 || n > 4 || b.len() < n {
            return None;
        }
        (b[..n].iter().fold(0usize, |a, &x| (a << 8) | x as usize), &b[n..])
    };
    (b.len() >= len).then(|| (tag, &b[..len], &b[len..]))
}

/// The PKCS#1 RSAPublicKey inside a SubjectPublicKeyInfo.
fn spki_rsa(spki: &[u8]) -> Option<&[u8]> {
    let (t, seq, _) = der(spki)?;
    if t != 0x30 {
        return None;
    }
    let (_, _alg, rest) = der(seq)?;
    let (t, bits, _) = der(rest)?;
    (t == 0x03 && bits.first() == Some(&0)).then(|| &bits[1..])
}

/// The payload of a signed feed envelope, once its signature checks out against `pubkey_b64`.
pub fn verify_envelope(envelope: &[u8], pubkey_b64: &str) -> Result<Value> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let env: Value = serde_json::from_slice(envelope).context("the feed is not JSON")?;
    let payload = b64.decode(env["Payload"].as_str().context("the feed has no payload (unsigned?)")?).context("payload is not base64")?;
    let sig = b64.decode(env["Signature"].as_str().context("the feed has no signature (unsigned?)")?).context("signature is not base64")?;
    let spki = b64.decode(pubkey_b64).context("the pinned key is not base64")?;
    let rsa = spki_rsa(&spki).context("the pinned key is not an RSA public key")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::RSA_PSS_2048_8192_SHA256, rsa)
        .verify(&payload, &sig)
        .map_err(|_| anyhow::anyhow!("the feed's signature does not match the pinned key"))?;
    serde_json::from_slice(&payload).context("signed payload is not JSON")
}

fn safe_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() < 200
        && n.ends_with(".nupkg")
        && !n.starts_with('.')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

fn asset_of(a: &Value) -> Option<(String, bool, Asset)> {
    let version = Version::parse(a["Version"].as_str()?).ok()?;
    let file = a["FileName"].as_str()?.to_string();
    if !safe_name(&file) {
        return None;
    }
    let sha256 = a["SHA256"].as_str()?.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let delta = match a["Type"].as_str()? {
        "Full" => false,
        "Delta" => true,
        _ => return None,
    };
    Some((a["PackageId"].as_str()?.to_string(), delta, Asset { version, file, sha256, size: a["Size"].as_u64()? }))
}

/// Channel, pack id and ordering checks on a verified payload. `None`: nothing newer.
pub fn plan(payload: &Value, channel: &str, pack_id: &str, current: &Version) -> Result<Option<Plan>> {
    if payload["Schema"] != 1 {
        bail!("unknown feed schema");
    }
    if payload["Channel"].as_str() != Some(channel) {
        bail!("the feed is for channel {:?}, not {channel}", payload["Channel"]);
    }
    let assets = payload["Feed"]["Assets"].as_array().context("feed has no assets")?;
    let (mut fulls, mut deltas) = (Vec::new(), Vec::new());
    for a in assets {
        let Some((id, delta, asset)) = asset_of(a) else { continue };
        if id == pack_id {
            if delta { deltas.push(asset) } else { fulls.push(asset) }
        }
    }
    fulls.sort_by(|a, b| a.version.cmp(&b.version));
    let Some(full) = fulls.iter().filter(|a| a.version > *current).last().cloned() else {
        return Ok(None);
    };
    let before = fulls.iter().rev().find(|a| a.version < full.version).map(|a| &a.version);
    let delta = deltas.into_iter().find(|d| d.version == full.version).filter(|_| before == Some(current));
    let contents = payload["PackageContents"].get(&full.file).cloned();
    Ok(Some(Plan { full, delta, contents }))
}

// ---- a small HTTP client (plain http on loopback) -------------------------------------------

struct Hashing<'a, W: Write> {
    inner: W,
    ctx: &'a mut ring::digest::Context,
}

impl<W: Write> Write for Hashing<'_, W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(b)?;
        self.ctx.update(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn http_get(base: &str, name: &str, limit: u64, sink: &mut dyn Write, deadline: Instant) -> Result<u64> {
    let rest = base.strip_prefix("http://127.0.0.1:").context("feed must be http://127.0.0.1:PORT in this build")?;
    let (port, prefix) = rest.split_once('/').map(|(p, r)| (p, format!("/{r}"))).unwrap_or((rest, String::new()));
    let addr = format!("127.0.0.1:{port}");
    let mut s = TcpStream::connect_timeout(&addr.parse()?, Duration::from_secs(3)).with_context(|| format!("connecting to {addr}"))?;
    s.set_read_timeout(Some(IO_TIMEOUT))?;
    s.set_write_timeout(Some(IO_TIMEOUT))?;
    write!(s, "GET {prefix}/{name} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nUser-Agent: prim-update\r\n\r\n")?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 << 10 {
            bail!("response header too long");
        }
        if s.read(&mut byte)? == 0 {
            bail!("the server closed the connection before answering");
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let status = head.lines().next().unwrap_or_default().to_string();
    if !status.contains(" 200") {
        bail!("{name}: {status}");
    }
    let len: u64 = head
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().ok()))
        .flatten()
        .context("no Content-Length")?;
    if len > limit {
        bail!("{name} is {len} bytes, over the {limit} limit");
    }
    let mut got = 0u64;
    let mut buf = vec![0u8; 64 << 10];
    while got < len {
        if Instant::now() > deadline {
            bail!("download took too long");
        }
        let want = buf.len().min((len - got) as usize);
        let n = s.read(&mut buf[..want]).with_context(|| format!("reading {name} after {got} of {len} bytes"))?;
        if n == 0 {
            bail!("{name}: the server went away after {got} of {len} bytes");
        }
        sink.write_all(&buf[..n])?;
        got += n as u64;
    }
    Ok(got)
}

fn fetch_file(base: &str, a: &Asset, dir: &Path, deadline: Instant) -> Result<PathBuf> {
    let part = dir.join(format!("{}.part", a.file));
    let dest = dir.join(&a.file);
    let r = (|| {
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let f = std::fs::File::create(&part)?;
        let n = http_get(base, &a.file, PACKAGE_LIMIT.min(a.size), &mut Hashing { inner: f, ctx: &mut ctx }, deadline)?;
        if n != a.size {
            bail!("{} is {n} bytes, the signed feed says {}", a.file, a.size);
        }
        let got: String = ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if got != a.sha256 {
            bail!("{}: sha256 {got} does not match the signed feed", a.file);
        }
        std::fs::rename(&part, &dest)?;
        Ok(dest.clone())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut f = std::fs::File::open(p)?;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// Compare every file in a zip (nupkg) with the signed `PackageContents` entry: same names, sizes
/// and sha256. Reads the central directory itself; stored and deflate members only.
fn verify_contents(zip: &Path, want: &Value) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let want = want.as_object().context("contents is not a map")?;
    let mut f = std::fs::File::open(zip)?;
    let len = f.metadata()?.len();
    let tail_len = len.min(70_000);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    let eocd = tail.windows(4).rposition(|w| w == b"PK\x05\x06").context("no zip directory")?;
    let u16at = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as u64;
    let u32at = |b: &[u8], o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as u64;
    let count = u16at(&tail, eocd + 10);
    let (cd_size, cd_off) = (u32at(&tail, eocd + 12), u32at(&tail, eocd + 16));
    if cd_off == 0xFFFF_FFFF || count == 0xFFFF || cd_off + cd_size > len {
        bail!("unsupported or damaged zip directory");
    }
    f.seek(SeekFrom::Start(cd_off))?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd)?;
    let mut seen = 0usize;
    let mut o = 0usize;
    for _ in 0..count {
        if cd.get(o..o + 46).is_none() || &cd[o..o + 4] != b"PK\x01\x02" {
            bail!("damaged zip directory");
        }
        let (method, csize, usize_, nlen, xlen, clen, lho) =
            (u16at(&cd, o + 10), u32at(&cd, o + 20), u32at(&cd, o + 24), u16at(&cd, o + 28) as usize, u16at(&cd, o + 30) as usize, u16at(&cd, o + 32) as usize, u32at(&cd, o + 42));
        let name = String::from_utf8_lossy(cd.get(o + 46..o + 46 + nlen).context("damaged zip directory")?).to_string();
        o += 46 + nlen + xlen + clen;
        if name.ends_with('/') {
            continue;
        }
        let entry = want.get(&name).with_context(|| format!("unexpected file {name} in the package"))?;
        if entry["Size"].as_u64() != Some(usize_) {
            bail!("{name}: size differs");
        }
        f.seek(SeekFrom::Start(lho))?;
        let mut lh = [0u8; 30];
        f.read_exact(&mut lh)?;
        if &lh[..4] != b"PK\x03\x04" {
            bail!("damaged local header");
        }
        f.seek(SeekFrom::Start(lho + 30 + u16at(&lh, 26) + u16at(&lh, 28)))?;
        let data = (&mut f).take(csize);
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buf = vec![0u8; 1 << 16];
        let mut total = 0u64;
        let mut rd: Box<dyn Read> = match method {
            0 => Box::new(data),
            8 => Box::new(flate2::read::DeflateDecoder::new(data)),
            m => bail!("{name}: compression method {m} is not supported"),
        };
        loop {
            let n = rd.read(&mut buf)?;
            if n == 0 {
                break;
            }
            ctx.update(&buf[..n]);
            total += n as u64;
        }
        let hex: String = ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if total != usize_ || entry["Sha256"].as_str().map(str::to_ascii_lowercase).as_deref() != Some(hex.as_str()) {
            bail!("{name}: digest differs");
        }
        seen += 1;
    }
    if seen != want.len() {
        bail!("the package holds {seen} files, the feed lists {}", want.len());
    }
    Ok(())
}

// ---- the steps -----------------------------------------------------------------------------

pub enum Found {
    UpToDate,
    Newer(Plan),
}

/// Steps 1 to 3.
pub fn check() -> Result<Found> {
    let (Some(key), Some(feed)) = (PUBKEY_B64, FEED) else {
        bail!("this build has no update key or feed pinned");
    };
    let current = current_version().context("this build has no package version")?;
    let mut raw = Vec::new();
    http_get(feed, &format!("releases.{CHANNEL}.signed.json"), FEED_LIMIT, &mut raw, Instant::now() + Duration::from_secs(20))?;
    let payload = verify_envelope(&raw, key)?;
    Ok(match plan(&payload, CHANNEL, PACK_ID, &current)? {
        Some(p) => Found::Newer(p),
        None => Found::UpToDate,
    })
}

/// Step 4 and 5. Returns once the AppImage on disk has been replaced.
pub fn apply(plan: &Plan) -> Result<()> {
    let root = install_root()?;
    let updater = root.join("UpdateNix");
    let appimage = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()).context("not running from an AppImage")?;
    if !updater.is_file() {
        bail!("no UpdateNix next to prim");
    }
    let feed = FEED.context("no feed")?;
    let dir = cache_dir()?;
    let deadline = Instant::now() + DEADLINE;
    let current = current_version().context("no package version")?;
    let base = dir.join(format!("{PACK_ID}-{current}-{CHANNEL}-full.nupkg"));
    let mut package = None;
    if let (Some(delta), true) = (&plan.delta, base.is_file()) {
        // The delta is signed and hashed in the feed; the patched result must hash like the full package.
        let r = (|| -> Result<PathBuf> {
            let d = fetch_file(feed, delta, &dir, deadline)?;
            let out = dir.join(format!("patched-{}.nupkg", plan.full.version));
            let st = Command::new(&updater).args(["patch", "--old"]).arg(&base).arg("--delta").arg(&d).arg("--output").arg(&out).status()?;
            if !st.success() {
                bail!("UpdateNix patch failed ({st})");
            }
            let want = plan.contents.as_ref().context("the signed feed lists no contents for the full package")?;
            if let Err(e) = verify_contents(&out, want) {
                let _ = std::fs::remove_file(&out);
                return Err(e.context("the patched package does not match the signed feed"));
            }
            let final_path = dir.join(&plan.full.file);
            std::fs::rename(&out, &final_path)?;
            let _ = std::fs::remove_file(&d);
            Ok(final_path)
        })();
        match r {
            Ok(p) => {
                eprintln!("prim: patched {} from the small delta", plan.full.version);
                package = Some(p);
            }
            Err(e) => eprintln!("prim: the delta did not work ({e:#}); downloading the full package"),
        }
    }
    let package = match package {
        Some(p) => p,
        None => fetch_file(feed, &plan.full, &dir, deadline)?,
    };
    let pkgdir = dir.join("velopack");
    std::fs::create_dir_all(&pkgdir)?;
    let st = Command::new(&updater)
        .args(["apply", "--norestart", "--silent", "--package"])
        .arg(&package)
        .arg("--packageDir")
        .arg(&pkgdir)
        .arg("--log")
        .arg(dir.join("apply.log"))
        .env("APPIMAGE", &appimage)
        .status()
        .context("running UpdateNix")?;
    if !st.success() {
        bail!("UpdateNix apply failed ({st}); log in {}", dir.join("apply.log").display());
    }
    // Keep the package we are now running as the base for the next delta; drop the older ones.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.ends_with("-full.nupkg") && e.path() != package {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(())
}

/// Before `prim play` starts anything: update if there is something newer, and restart into it.
/// Returns (to start the running version) on any problem. `args` are `prim play`'s own arguments.
pub fn on_start(args: &[String]) {
    if std::env::var_os("APPIMAGE").is_none() || FEED.is_none() || PUBKEY_B64.is_none() || current_version().is_none() {
        return; // not an installed, update-capable copy: nothing to say
    }
    match check() {
        Ok(Found::UpToDate) => {}
        Ok(Found::Newer(p)) => {
            eprintln!("prim: updating {} to {}", prim_client::PACKAGE_VERSION, p.full.version);
            match apply(&p) {
                Ok(()) => {
                    let appimage = std::env::var_os("APPIMAGE").unwrap_or_default();
                    let mut c = Command::new(&appimage);
                    c.arg("play").arg("--no-update").args(args);
                    let e = c.exec();
                    eprintln!("prim: updated, but could not restart ({e}); run prim play again");
                }
                Err(e) => eprintln!("prim: update failed ({e:#}); starting {}", prim_client::PACKAGE_VERSION),
            }
        }
        Err(e) => eprintln!("prim: no update check ({e:#}); starting {}", prim_client::PACKAGE_VERSION),
    }
}

pub fn run(args: Vec<String>) -> Result<ExitCode> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!("prim update [--check]\n\nLooks for a newer version of this install on the feed it was built with, verifies it and\nreplaces this install. --check only reports. `prim play` does this by itself at start.");
        return Ok(ExitCode::from(2));
    }
    let check_only = args.iter().any(|a| a == "--check");
    match check()? {
        Found::UpToDate => {
            println!("prim {} is the newest version", prim_client::PACKAGE_VERSION);
        }
        Found::Newer(p) if check_only => println!("prim {} is available (running {})", p.full.version, prim_client::PACKAGE_VERSION),
        Found::Newer(p) => {
            apply(&p)?;
            println!("updated to prim {}; run `prim play` to use it", p.full.version);
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asset(id: &str, v: &str, ty: &str, file: &str) -> Value {
        json!({"PackageId": id, "Version": v, "Type": ty, "FileName": file, "SHA256": "a".repeat(64), "Size": 10})
    }

    fn payload(channel: &str, assets: Vec<Value>) -> Value {
        json!({"Schema": 1, "Channel": channel, "Feed": {"Assets": assets}})
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn prerelease_numbers_order_as_numbers() {
        assert!(v("0.4.0-beta.10") > v("0.4.0-beta.2"));
        assert!(v("0.4.0") > v("0.4.0-beta.10"));
        let p = payload("c", vec![asset("P", "0.4.0-beta.2", "Full", "a.nupkg"), asset("P", "0.4.0-beta.10", "Full", "b.nupkg")]);
        assert_eq!(plan(&p, "c", "P", &v("0.4.0-beta.1")).unwrap().unwrap().full.version, v("0.4.0-beta.10"));
        assert!(plan(&p, "c", "P", &v("0.4.0-beta.10")).unwrap().is_none());
        assert!(plan(&p, "c", "P", &v("0.4.0-beta.11")).unwrap().is_none());
    }

    #[test]
    fn wrong_channel_and_other_pack_ids_are_not_ours() {
        let p = payload("friends-linux", vec![asset("P", "0.4.0-beta.2", "Full", "a.nupkg")]);
        assert!(plan(&p, "beta-linux", "P", &v("0.4.0-beta.1")).is_err());
        let p = payload("beta-linux", vec![asset("Prim", "9.9.9", "Full", "a.nupkg")]);
        assert!(plan(&p, "beta-linux", "PrimBeta", &v("0.4.0-beta.1")).unwrap().is_none());
    }

    #[test]
    fn file_names_cannot_leave_the_download_directory() {
        for bad in ["../x.nupkg", "/etc/passwd.nupkg", "a/b.nupkg", ".hidden.nupkg", "x.exe", ""] {
            let p = payload("c", vec![asset("P", "0.4.0-beta.2", "Full", bad)]);
            assert!(plan(&p, "c", "P", &v("0.4.0-beta.1")).unwrap().is_none(), "{bad}");
        }
    }

    #[test]
    fn a_delta_is_used_only_from_the_version_it_was_made_against() {
        let p = payload(
            "c",
            vec![
                asset("P", "0.4.0-beta.2", "Full", "f2.nupkg"),
                asset("P", "0.4.0-beta.3", "Full", "f3.nupkg"),
                asset("P", "0.4.0-beta.3", "Delta", "d3.nupkg"),
            ],
        );
        assert!(plan(&p, "c", "P", &v("0.4.0-beta.2")).unwrap().unwrap().delta.is_some());
        assert!(plan(&p, "c", "P", &v("0.4.0-beta.1")).unwrap().unwrap().delta.is_none());
    }

    #[test]
    fn spki_parse_rejects_garbage() {
        assert!(spki_rsa(b"nonsense").is_none());
        assert!(verify_envelope(b"{}", "AAAA").is_err());
        assert!(verify_envelope(b"not json", "AAAA").is_err());
    }
}
