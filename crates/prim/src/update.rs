//! In-app updater for an installed copy (the Velopack AppImage layout `tools/pack-prim.py` makes).
//!
//! `prim play` calls [`on_start`] before it starts anything; `prim update [--check]` runs the same
//! steps on request. The steps are ours, the replacing is Velopack's own `UpdateNix` (shipped in the
//! install next to `prim`):
//!
//!   1. fetch `releases.<channel>.signed.json` from the feed this build was configured with
//!      (one 5 s deadline for connect, headers and body)
//!   2. verify its RSA-PSS/SHA-256 signature with the public key pinned in this binary, and refuse
//!      a feed whose signed `Sequence` is lower than one already seen (a replayed old feed)
//!   3. check channel and pack id, pick the newest Full release above our own version (semver
//!      precedence, build metadata ignored)
//!   4. stage the package in a private (0700, ours) cache directory under unique temp names:
//!      a full download is checked for size and sha256 against the signed feed; a delta is
//!      applied to a cached base package that is first authenticated against the signed
//!      per-file digests, and the patched result must match the signed file map exactly
//!   5. under a lock: read the identity and version of the AppImage that will be replaced (not of
//!      the running binary), refuse unless it is this pack and the new version is strictly newer,
//!      re-verify the exact file handed over, then `UpdateNix apply --package ...`
//!
//! Everything that can go wrong before step 5 leaves the running version untouched, and a failure
//! anywhere never stops the caller from starting the current version. The key, the feed address,
//! the channel and the pack id are fixed by `build.rs` at build time; nothing here reads them from
//! the environment. Only plain `http://127.0.0.1:PORT` feeds are accepted in this build.
//!
//! Accepted limits (a hostile process running as the same user is out of scope): `UpdateNix` itself
//! installs whatever package a same-user caller hands it, and its Linux apply path can ask for
//! elevation (`pkexec`) when the install is not writable. We never reach that path: a install the
//! user cannot write is refused up front, and nothing here runs elevated.

use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpStream;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use semver::Version;
use serde_json::Value;

const PUBKEY_B64: Option<&str> = option_env!("PRIM_UPDATE_PUBKEY_B64");
const FEED: Option<&str> = option_env!("PRIM_UPDATE_FEED");
const CHANNEL: &str = env!("PRIM_UPDATE_CHANNEL");
const PACK_ID: &str = env!("PRIM_UPDATE_PACK_ID");

const FEED_LIMIT: u64 = 2 << 20;
const PACKAGE_LIMIT: u64 = 1 << 30;
/// No bytes for this long ends a transfer.
const STALL: Duration = Duration::from_secs(8);
/// The whole feed check, so a slow server cannot hold `prim play` back.
const CHECK_DEADLINE: Duration = Duration::from_secs(5);
/// A whole package download.
const DEADLINE: Duration = Duration::from_secs(300);
const LOCK_WAIT: Duration = Duration::from_secs(120);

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
    /// The signed file map of the base (our own current version's full package), to authenticate
    /// a cached copy before patching it.
    pub base: Option<(String, Value)>,
}

pub fn current_version() -> Option<Version> {
    Version::parse(prim_client::PACKAGE_VERSION).ok()
}

/// SemVer precedence: build metadata does not count.
fn prec(v: &Version) -> Version {
    let mut v = v.clone();
    v.build = semver::BuildMetadata::EMPTY;
    v
}

fn install_root() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize()?.parent().context("no install directory")?.to_path_buf())
}

/// The staging directory: `$XDG_CACHE_HOME/prim/updates`, mode 0700, ours, not a symlink.
fn cache_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("no HOME or XDG_CACHE_HOME")?;
    private_dir(&base.join("prim/updates"))
}

/// Create (0700) or check a directory that only we may use.
pub fn private_dir(d: &Path) -> Result<PathBuf> {
    if let Some(parent) = d.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(d) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", d.display())),
    }
    let m = std::fs::symlink_metadata(d)?;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    if !m.file_type().is_dir() {
        bail!("{} is not a plain directory (a symlink?); refusing to stage updates there", d.display());
    }
    if m.uid() != me {
        bail!("{} belongs to another user; refusing to stage updates there", d.display());
    }
    if m.mode() & 0o077 != 0 {
        bail!("{} is accessible to other users (mode {:o}); refusing to stage updates there", d.display(), m.mode() & 0o777);
    }
    Ok(d.to_path_buf())
}

fn unique_suffix() -> String {
    let n = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}.{n}", std::process::id())
}

/// A new file for writing: exclusive, 0600, never through a symlink.
fn create_new(p: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(p)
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
    fulls.sort_by(|a, b| prec(&a.version).cmp(&prec(&b.version)));
    let cur = prec(current);
    let Some(full) = fulls.iter().filter(|a| prec(&a.version) > cur).last().cloned() else {
        return Ok(None);
    };
    let before = fulls.iter().rev().find(|a| prec(&a.version) < prec(&full.version)).map(|a| prec(&a.version));
    let delta = deltas.into_iter().find(|d| prec(&d.version) == prec(&full.version)).filter(|_| before.as_ref() == Some(&cur));
    let contents = payload["PackageContents"].get(&full.file).cloned();
    let base = fulls
        .iter()
        .find(|a| prec(&a.version) == cur)
        .and_then(|a| payload["PackageContents"].get(&a.file).map(|c| (a.file.clone(), c.clone())));
    Ok(Some(Plan { full, delta, contents, base }))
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

/// Time left before `deadline`, capped at the stall timeout; an error when there is none.
fn budget(deadline: Instant) -> Result<Duration> {
    let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(|| anyhow!("took too long"))?;
    Ok(left.min(STALL))
}

/// GET `name` from the loopback feed. `deadline` bounds connect, headers and body together; each
/// single read is also bounded by the stall timeout.
fn http_get(base: &str, name: &str, limit: u64, sink: &mut dyn Write, deadline: Instant, progress: bool) -> Result<u64> {
    let rest = base.strip_prefix("http://127.0.0.1:").context("feed must be http://127.0.0.1:PORT in this build")?;
    let (port, prefix) = rest.split_once('/').map(|(p, r)| (p, format!("/{r}"))).unwrap_or((rest, String::new()));
    let addr = format!("127.0.0.1:{port}");
    let mut s = TcpStream::connect_timeout(&addr.parse()?, budget(deadline)?.min(Duration::from_secs(3))).with_context(|| format!("connecting to {addr}"))?;
    s.set_write_timeout(Some(budget(deadline)?))?;
    write!(s, "GET {prefix}/{name} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nUser-Agent: prim-update\r\n\r\n")?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 << 10 {
            bail!("response header too long");
        }
        s.set_read_timeout(Some(budget(deadline)?))?;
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
    let mut shown = Instant::now();
    while got < len {
        s.set_read_timeout(Some(budget(deadline)?))?;
        let want = buf.len().min((len - got) as usize);
        let n = s.read(&mut buf[..want]).with_context(|| format!("reading {name} after {got} of {len} bytes"))?;
        if n == 0 {
            bail!("{name}: the server went away after {got} of {len} bytes");
        }
        sink.write_all(&buf[..n])?;
        got += n as u64;
        if progress && shown.elapsed() > Duration::from_secs(3) {
            eprintln!("prim: downloading {name}: {} of {} MB", got >> 20, len >> 20);
            shown = Instant::now();
        }
    }
    Ok(got)
}

/// Download one asset into `dir` under a unique temp name, check size and sha256 against the signed
/// feed, then move it to its own name.
fn fetch_file(base: &str, a: &Asset, dir: &Path, deadline: Instant) -> Result<PathBuf> {
    let part = dir.join(format!("{}.part.{}", a.file, unique_suffix()));
    let dest = dir.join(&a.file);
    let r = (|| {
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let f = create_new(&part)?;
        let n = http_get(base, &a.file, PACKAGE_LIMIT.min(a.size), &mut Hashing { inner: f, ctx: &mut ctx }, deadline, true)?;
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

// ---- checking a package against the signed file map ------------------------------------------

fn le16(b: &[u8], o: usize) -> Result<u64> {
    let x = b.get(o..o + 2).context("truncated zip")?;
    Ok(u16::from_le_bytes([x[0], x[1]]) as u64)
}

fn le32(b: &[u8], o: usize) -> Result<u64> {
    let x = b.get(o..o + 4).context("truncated zip")?;
    Ok(u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as u64)
}

/// Compare a zip (nupkg) with a signed `PackageContents` entry: exactly the same set of files
/// (no extras, none missing, no name twice, local-header names equal to directory names), each
/// with the signed size and sha256. Malformed or truncated archives are errors, never panics.
/// Stored and deflate members only.
pub fn verify_contents(zip: &Path, want: &Value) -> Result<()> {
    use std::collections::HashSet;
    let want = want.as_object().context("contents is not a map")?;
    let mut f = std::fs::File::open(zip)?;
    let len = f.metadata()?.len();
    let tail_len = len.min(70_000);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    let eocd = tail.windows(4).rposition(|w| w == b"PK\x05\x06").context("no zip directory")?;
    let count = le16(&tail, eocd + 10)?;
    let (cd_size, cd_off) = (le32(&tail, eocd + 12)?, le32(&tail, eocd + 16)?);
    if cd_off == 0xFFFF_FFFF || count == 0xFFFF || cd_off.checked_add(cd_size).is_none_or(|e| e > len) || cd_size > 64 << 20 {
        bail!("unsupported or damaged zip directory");
    }
    f.seek(SeekFrom::Start(cd_off))?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd)?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut o = 0usize;
    for _ in 0..count {
        if cd.get(o..o + 4) != Some(b"PK\x01\x02") {
            bail!("damaged zip directory");
        }
        let flags = le16(&cd, o + 8)?;
        let (method, csize, usize_) = (le16(&cd, o + 10)?, le32(&cd, o + 20)?, le32(&cd, o + 24)?);
        let (nlen, xlen, clen) = (le16(&cd, o + 28)? as usize, le16(&cd, o + 30)? as usize, le16(&cd, o + 32)? as usize);
        let lho = le32(&cd, o + 42)?;
        let name = String::from_utf8_lossy(cd.get(o + 46..o + 46 + nlen).context("damaged zip directory")?).to_string();
        o = o.checked_add(46 + nlen + xlen + clen).context("damaged zip directory")?;
        if name.ends_with('/') {
            if usize_ != 0 || csize > 2 {
                bail!("{name}: a directory entry with data");
            }
            continue;
        }
        if flags & 1 != 0 {
            bail!("{name}: encrypted member");
        }
        if !seen.insert(name.clone()) {
            bail!("{name}: listed twice in the package");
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
        let (lnl, lxl) = (le16(&lh, 26)?, le16(&lh, 28)?);
        if lnl as usize != nlen {
            bail!("{name}: the local header names a different file");
        }
        let mut lname = vec![0u8; nlen];
        f.read_exact(&mut lname)?;
        if String::from_utf8_lossy(&lname) != name {
            bail!("{name}: the local header names a different file");
        }
        f.seek(SeekFrom::Start(lho + 30 + lnl + lxl))?;
        let data = (&mut f).take(csize);
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buf = vec![0u8; 1 << 16];
        let mut total = 0u64;
        let mut rd: Box<dyn Read> = match method {
            0 => Box::new(data),
            8 => Box::new(flate2::read::DeflateDecoder::new(data).take(usize_.saturating_add(1))),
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
    }
    let missing: Vec<&String> = want.keys().filter(|k| !seen.contains(*k)).collect();
    if !missing.is_empty() {
        bail!("the package lacks {} file(s) the feed lists, e.g. {}", missing.len(), missing[0]);
    }
    Ok(())
}

// ---- state kept between runs ------------------------------------------------------------------

/// Refuse a feed whose signed `Sequence` is lower than one we have seen; remember the highest.
fn check_sequence(dir: &Path, payload: &Value) -> Result<()> {
    let seq = payload["Sequence"].as_u64().context("the signed feed has no Sequence")?;
    let file = dir.join(format!("sequence.{CHANNEL}"));
    let seen: u64 = std::fs::read_to_string(&file).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    if seq < seen {
        bail!("this feed (sequence {seq}) is older than one already seen ({seen}); ignoring it");
    }
    if seq > seen {
        let tmp = dir.join(format!("sequence.tmp.{}", unique_suffix()));
        let mut f = create_new(&tmp)?;
        f.write_all(seq.to_string().as_bytes())?;
        drop(f);
        std::fs::rename(&tmp, &file)?;
    }
    Ok(())
}

struct Lock(#[allow(dead_code)] std::fs::File);

/// An exclusive lock on the staging directory, held until the value is dropped.
fn lock(dir: &Path) -> Result<Lock> {
    use std::os::fd::AsRawFd;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(dir.join("update.lock"))?;
    let end = Instant::now() + LOCK_WAIT;
    loop {
        // SAFETY: flock on an fd we own.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Lock(f));
        }
        if Instant::now() > end {
            bail!("another update is running and did not finish");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// What the AppImage that would be replaced says it is: (pack id, version, channel), read with the
/// AppImage runtime's own `--appimage-extract` (it does not run the payload).
fn destination(appimage: &Path, dir: &Path) -> Result<(String, Version, String)> {
    let tmp = dir.join(format!("probe.{}", unique_suffix()));
    std::fs::DirBuilder::new().mode(0o700).create(&tmp)?;
    let r = (|| {
        let st = Command::new(appimage)
            .args(["--appimage-extract", "usr/bin/sq.version"])
            .current_dir(&tmp)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .context("reading the identity of the install to replace")?;
        if !st.success() {
            bail!("{} did not say what it is", appimage.display());
        }
        let text = std::fs::read_to_string(tmp.join("squashfs-root/usr/bin/sq.version")).context("the install to replace has no version manifest")?;
        parse_manifest(&text)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

fn parse_manifest(text: &str) -> Result<(String, Version, String)> {
    let tag = |t: &str| -> Result<String> {
        let open = format!("<{t}>");
        let a = text.find(&open).context("manifest incomplete")? + open.len();
        let b = text[a..].find(&format!("</{t}>")).context("manifest incomplete")?;
        Ok(text[a..a + b].trim().to_string())
    };
    Ok((tag("id")?, Version::parse(&tag("version")?)?, tag("channel")?))
}

fn writable(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| {
        // SAFETY: access(2) on a valid C string.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    })
}

/// An install this user cannot write is not updated by us (Velopack would try to elevate for it).
fn ensure_updatable(appimage: &Path) -> Result<()> {
    let dir = appimage.parent().context("APPIMAGE has no directory")?;
    if !appimage.is_absolute() || !appimage.is_file() {
        bail!("APPIMAGE ({}) is not an absolute path to a file", appimage.display());
    }
    if !writable(appimage) || !writable(dir) {
        bail!(
            "{} is installed where you cannot write, so Prim will not update it (it never asks for administrator rights); \
             update it as its owner, or install your own copy",
            appimage.display()
        );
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
    let dir = cache_dir()?;
    let mut raw = Vec::new();
    http_get(feed, &format!("releases.{CHANNEL}.signed.json"), FEED_LIMIT, &mut raw, Instant::now() + CHECK_DEADLINE, false)?;
    let payload = verify_envelope(&raw, key)?;
    check_sequence(&dir, &payload)?;
    Ok(match plan(&payload, CHANNEL, PACK_ID, &current)? {
        Some(p) => Found::Newer(p),
        None => Found::UpToDate,
    })
}

/// Step 4 and 5. Returns once the AppImage on disk has been replaced.
pub fn apply(plan: &Plan) -> Result<()> {
    let root = install_root()?;
    let updater = root.join("UpdateNix");
    let appimage = PathBuf::from(std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()).context("not running from an AppImage")?);
    ensure_updatable(&appimage)?;
    if !updater.is_file() {
        bail!("no UpdateNix next to prim");
    }
    let feed = FEED.context("no feed")?;
    let dir = cache_dir()?;
    let deadline = Instant::now() + DEADLINE;
    let mut package = None;
    let mut patched = false;
    if let (Some(delta), Some((base_file, base_contents))) = (&plan.delta, &plan.base) {
        // The cached base must itself match the signed file map before anything patches it.
        let base = dir.join(base_file);
        let r = (|| -> Result<PathBuf> {
            if !base.is_file() {
                bail!("no cached base package");
            }
            verify_contents(&base, base_contents).context("the cached base package does not match the signed feed")?;
            let want = plan.contents.as_ref().context("the signed feed lists no contents for the full package")?;
            let d = fetch_file(feed, delta, &dir, deadline)?;
            let out = dir.join(format!("patched.{}.nupkg", unique_suffix()));
            let st = Command::new(&updater).env("PATH", "/usr/bin:/bin").args(["patch", "--old"]).arg(&base).arg("--delta").arg(&d).arg("--output").arg(&out).status();
            let _ = std::fs::remove_file(&d);
            let st = st?;
            if !st.success() {
                let _ = std::fs::remove_file(&out);
                bail!("UpdateNix patch failed ({st})");
            }
            if let Err(e) = verify_contents(&out, want) {
                let _ = std::fs::remove_file(&out);
                return Err(e.context("the patched package does not match the signed feed"));
            }
            let final_path = dir.join(&plan.full.file);
            std::fs::rename(&out, &final_path)?;
            Ok(final_path)
        })();
        match r {
            Ok(p) => {
                eprintln!("prim: patched {} from the small delta", plan.full.version);
                package = Some(p);
                patched = true;
            }
            Err(e) => eprintln!("prim: the delta did not work ({e:#}); downloading the full package"),
        }
    }
    let package = match package {
        Some(p) => p,
        None => fetch_file(feed, &plan.full, &dir, deadline)?,
    };
    // From here to the end: one updater at a time, deciding from the install on disk.
    let _lock = lock(&dir)?;
    let (id, installed, channel) = destination(&appimage, &dir)?;
    if id != PACK_ID || channel != CHANNEL {
        bail!("{} is a {id}/{channel} install, not {PACK_ID}/{CHANNEL}; refusing to replace it", appimage.display());
    }
    if prec(&plan.full.version) <= prec(&installed) {
        bail!("the installed copy is already {installed}; {} is not newer, not replacing it", plan.full.version);
    }
    // The exact file that is handed over, hashed right now.
    if patched {
        verify_contents(&package, plan.contents.as_ref().context("no signed contents")?).context("the staged package changed")?;
    } else if sha256_file(&package)? != plan.full.sha256 {
        bail!("the staged package changed after it was verified");
    }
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
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin") // the helper runs mv and friends by name
        .status()
        .context("running UpdateNix")?;
    if !st.success() {
        bail!("UpdateNix apply failed ({st}); log in {}", dir.join("apply.log").display());
    }
    // Keep the package we are now running as the base for the next delta. Remove only this pack's
    // older packages and its own stale temp files.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let ours = format!("{PACK_ID}-");
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if !n.starts_with(&ours) {
                continue;
            }
            let stale_part = n.contains(".nupkg.part.") && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(3600)));
            if (n.ends_with("-full.nupkg") && e.path() != package) || stale_part {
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
        eprintln!("prim update [--check]\n\nLooks for a newer version of this install on the feed it was built with, verifies it and\nreplaces this install. --check only reports. `prim play` does this by itself at start.\nAn install you cannot write to is never updated (Prim does not ask for administrator rights).");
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
        let p = payload("test-not-a-channel", vec![asset("P", "0.4.0-beta.2", "Full", "a.nupkg")]);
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

    // ---- hardening ----

    fn mkzip(entries: &[(&str, &[u8])], local_names: Option<&[&str]>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (i, (name, data)) in entries.iter().enumerate() {
            let lname = local_names.map(|l| l[i]).unwrap_or(name);
            let off = out.len() as u32;
            out.extend(b"PK\x03\x04");
            out.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((lname.len() as u16).to_le_bytes());
            out.extend([0, 0]);
            out.extend(lname.as_bytes());
            out.extend(*data);
            cd.extend(b"PK\x01\x02");
            cd.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            cd.extend((data.len() as u32).to_le_bytes());
            cd.extend((data.len() as u32).to_le_bytes());
            cd.extend((name.len() as u16).to_le_bytes());
            cd.extend([0u8; 12]);
            cd.extend(off.to_le_bytes());
            cd.extend(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        out.extend(&cd);
        out.extend(b"PK\x05\x06");
        out.extend([0, 0, 0, 0]);
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((cd.len() as u32).to_le_bytes());
        out.extend(cd_off.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    fn contents(entries: &[(&str, &[u8])]) -> Value {
        let mut m = serde_json::Map::new();
        for (n, d) in entries {
            let h: String = ring::digest::digest(&ring::digest::SHA256, d).as_ref().iter().map(|b| format!("{b:02x}")).collect();
            m.insert(n.to_string(), json!({"Size": d.len(), "Sha256": h, "Executable": false}));
        }
        Value::Object(m)
    }

    fn check_zip(bytes: &[u8], want: &Value) -> Result<()> {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.nupkg");
        std::fs::write(&p, bytes).unwrap();
        verify_contents(&p, want)
    }

    #[test]
    fn package_contents_must_match_the_signed_map_exactly() {
        let files: [(&str, &[u8]); 2] = [("a/x", b"hello"), ("b", b"world")];
        let want = contents(&files);
        check_zip(&mkzip(&files, None), &want).unwrap();
        // an extra file
        let extra: [(&str, &[u8]); 3] = [("a/x", b"hello"), ("b", b"world"), ("c", b"!")];
        assert!(check_zip(&mkzip(&extra, None), &want).is_err());
        // a missing file
        assert!(check_zip(&mkzip(&files[..1], None), &want).is_err());
        // a repeated member standing in for a missing one
        let dup: [(&str, &[u8]); 2] = [("a/x", b"hello"), ("a/x", b"hello")];
        assert!(check_zip(&mkzip(&dup, None), &want).is_err());
        // changed bytes, local header naming another file
        let changed: [(&str, &[u8]); 2] = [("a/x", b"hellO"), ("b", b"world")];
        assert!(check_zip(&mkzip(&changed, None), &want).is_err());
        assert!(check_zip(&mkzip(&files, Some(&["a/y", "b"])), &want).is_err());
    }

    #[test]
    fn truncated_or_malformed_archives_are_errors_not_panics() {
        let files: [(&str, &[u8]); 2] = [("a/x", b"hello"), ("b", b"world")];
        let want = contents(&files);
        let good = mkzip(&files, None);
        for cut in 0..good.len() {
            let _ = check_zip(&good[..cut], &want); // must return, whatever it says
        }
        assert!(check_zip(&good[..good.len() - 3], &want).is_err());
        assert!(check_zip(b"", &want).is_err());
        assert!(check_zip(b"PK\x05\x06", &want).is_err());
        let mut bad = good.clone();
        let n = bad.len();
        bad[n - 6] = 0xFF; // directory size field
        assert!(check_zip(&bad, &want).is_err());
        assert!(check_zip(&vec![0xAB; 5000], &want).is_err());
    }

    #[test]
    fn build_metadata_does_not_change_precedence() {
        assert_eq!(prec(&v("0.4.0-beta.2+a")), prec(&v("0.4.0-beta.2+b")));
        let p = payload("c", vec![asset("P", "0.4.0-beta.2+zzz", "Full", "a.nupkg")]);
        assert!(plan(&p, "c", "P", &v("0.4.0-beta.2+aaa")).unwrap().is_none());
        assert!(plan(&p, "c", "P", &v("0.4.0-beta.1")).unwrap().is_some());
    }

    #[test]
    fn an_older_signed_sequence_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let mk = |s: u64| json!({"Sequence": s});
        check_sequence(d.path(), &mk(100)).unwrap();
        check_sequence(d.path(), &mk(100)).unwrap();
        check_sequence(d.path(), &mk(200)).unwrap();
        assert!(check_sequence(d.path(), &mk(150)).is_err());
        assert!(check_sequence(d.path(), &json!({})).is_err());
        check_sequence(d.path(), &mk(201)).unwrap();
    }

    #[test]
    fn staging_directory_must_be_private_and_ours() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let ok = private_dir(&d.path().join("u")).unwrap();
        assert_eq!(std::fs::metadata(&ok).unwrap().permissions().mode() & 0o777, 0o700);
        let open = d.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&open).is_err());
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&ok, &link).unwrap();
        assert!(private_dir(&link).is_err());
    }

    #[test]
    fn the_destination_manifest_names_pack_version_channel() {
        let m = "<package><metadata><id>PrimBeta</id><version>0.4.0-beta.2</version><channel>beta-linux</channel></metadata></package>";
        assert_eq!(parse_manifest(m).unwrap(), ("PrimBeta".to_string(), v("0.4.0-beta.2"), "beta-linux".to_string()));
        assert!(parse_manifest("<package></package>").is_err());
    }

    #[test]
    fn an_install_the_user_cannot_write_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("A.AppImage");
        std::fs::write(&f, b"x").unwrap();
        ensure_updatable(&f).unwrap();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = ensure_updatable(&f);
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(r.is_err());
        assert!(ensure_updatable(Path::new("relative/A.AppImage")).is_err());
    }

    #[test]
    fn a_server_trickling_its_headers_cannot_hold_the_check() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = s.read(&mut b);
            for c in b"HTTP/1.1 200 OK\r\nX-Slow: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n".iter() {
                if s.write_all(&[*c]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250)); // each byte inside the stall timeout
            }
        });
        let t0 = Instant::now();
        let mut sink = Vec::new();
        let r = http_get(&format!("http://127.0.0.1:{port}/"), "f.json", 1 << 20, &mut sink, Instant::now() + Duration::from_secs(2), false);
        assert!(r.is_err());
        assert!(t0.elapsed() < Duration::from_secs(4), "took {:?}", t0.elapsed());
        drop(t);
    }
}
