//! Which file are we updating, and is it really this program's own install?
//!
//! `$APPIMAGE` names the file to replace, but an environment variable is only a claim (it can be
//! stale, inherited from another launch, or point at a sibling copy). So the claim is never judged
//! by who is running or what is mounted. The named file is opened and its own contents are read:
//! an AppImage is an ELF runtime followed by a squashfs, and Velopack puts its manifest in the
//! squashfs as `usr/bin/sq.version`. That manifest must say the same pack id, channel and version
//! as this running build says of itself. A different copy with the same identity is, by
//! definition, the same product at the same version, so replacing it is correct. If the file cannot
//! be read or says something else, nothing is updated and the message says what was found.
//!
//! This works the same for a FUSE-mounted run and for extract-and-run, since only the file is read.
//! The file's device, inode, size and time are recorded at that read and compared again right
//! before the helper is started.

use std::fs;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::{Kind, Result, UpdateError};
use crate::fsx::{self, Dir};
use crate::package::{self, Manifest};

const MANIFEST_PATH: &str = "/usr/bin/sq.version";
const MANIFEST_CAP: u64 = 1 << 20;

/// The install that is running and that we may replace.
#[derive(Debug)]
pub struct Install {
    pub image: PathBuf,
    /// Where `UpdateNix` lives: next to this executable inside the running image.
    pub updater: PathBuf,
    pub state: Dir,
    /// The real path of the state directory, for the one place a path must be handed to another
    /// program.
    pub state_path: PathBuf,
}

fn writable(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| {
        // SAFETY: access(2) on a valid C string.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    })
}

impl Install {
    /// Locate the install from `$APPIMAGE`. Nothing is read from inside the file here.
    pub fn detect(cfg: &Config) -> Result<Install> {
        let raw = cfg.appimage.as_ref().ok_or_else(|| UpdateError::new(Kind::NotInstalled, "not running from an AppImage"))?;
        if !raw.is_absolute() {
            return Err(UpdateError::new(Kind::Identity, format!("$APPIMAGE ({}) is not an absolute path", raw.display())));
        }
        let image = fs::canonicalize(raw).map_err(|e| UpdateError::new(Kind::Identity, format!("$APPIMAGE ({}): {e}", raw.display())))?;
        if !fs::metadata(&image).is_ok_and(|m| m.is_file()) {
            return Err(UpdateError::new(Kind::Identity, format!("$APPIMAGE ({}) is not a file", image.display())));
        }
        let dir = image.parent().ok_or_else(|| UpdateError::new(Kind::Identity, "the AppImage has no directory"))?.to_path_buf();
        if !writable(&image) || !writable(&dir) {
            return Err(UpdateError::new(
                Kind::Identity,
                format!("{} is installed where you cannot write, so Prim will not update it (it never asks for administrator rights); update it as its owner, or install your own copy", image.display()),
            ));
        }
        fsx::check_ancestors(&dir).map_err(|e| UpdateError::new(Kind::Identity, format!("the install directory is not private enough to update from: {e:#}")))?;
        let name = image.file_name().ok_or_else(|| UpdateError::new(Kind::Identity, "the AppImage has no name"))?.to_string_lossy().to_string();
        let state_name = format!(".{name}.update");
        let state = Dir::open(&dir)?.private_sub(&state_name).map_err(|e| UpdateError::new(Kind::Identity, format!("{e:#}")))?;
        let exe = fs::canonicalize(&cfg.exe).unwrap_or_else(|_| cfg.exe.clone());
        let updater = exe.parent().map(|p| p.join("UpdateNix")).unwrap_or_default();
        Ok(Install { state_path: dir.join(&state_name), image, updater, state })
    }
}

/// What the destination file was when its manifest was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_ns: i128,
}

impl Stamp {
    fn of(m: &fs::Metadata) -> Stamp {
        Stamp { dev: m.dev(), ino: m.ino(), size: m.size(), mtime_ns: i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()) }
    }
}

#[derive(Debug, Clone)]
pub struct Destination {
    pub manifest: Manifest,
    pub stamp: Stamp,
}

fn cannot(path: &Path, why: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(Kind::Identity, format!("cannot tell what {} is ({why}); not updating it", path.display()))
}

/// Where the squashfs starts in an AppImage: right after the ELF runtime, i.e. after its section
/// header table (the same rule the AppImage tools use).
fn squashfs_offset(f: &mut fs::File, size: u64) -> std::result::Result<u64, String> {
    let mut h = [0u8; 64];
    f.seek(SeekFrom::Start(0)).and_then(|_| f.read_exact(&mut h)).map_err(|e| format!("reading its header: {e}"))?;
    if &h[..4] != b"\x7fELF" || h[4] != 2 || h[5] != 1 {
        return Err("it is not a 64-bit little-endian ELF file".into());
    }
    let shoff = u64::from_le_bytes(h[0x28..0x30].try_into().expect("8 bytes"));
    let shentsize = u64::from(u16::from_le_bytes(h[0x3a..0x3c].try_into().expect("2 bytes")));
    let shnum = u64::from(u16::from_le_bytes(h[0x3c..0x3e].try_into().expect("2 bytes")));
    let off = shoff.checked_add(shentsize.checked_mul(shnum).ok_or("bad section table")?).ok_or("bad section table")?;
    if off == 0 || off >= size {
        return Err("it has no filesystem after its runtime".into());
    }
    Ok(off)
}

/// Read pack id, channel and version out of the image at `path`.
pub fn read_destination(path: &Path) -> Result<Destination> {
    let mut f = fsx::open_regular(path).map_err(|e| cannot(path, format!("{e:#}")))?.ok_or_else(|| cannot(path, "it is gone"))?;
    let meta = f.metadata().map_err(|e| cannot(path, e))?;
    let stamp = Stamp::of(&meta);
    let offset = squashfs_offset(&mut f, meta.len()).map_err(|e| cannot(path, e))?;
    let fs = backhand::FilesystemReader::from_reader_with_offset(BufReader::new(f), offset).map_err(|e| cannot(path, format!("its filesystem: {e}")))?;
    let mut manifest = None;
    for node in fs.files() {
        if node.fullpath == Path::new(MANIFEST_PATH) {
            if let backhand::InnerNode::File(file) = &node.inner {
                let mut buf = Vec::new();
                // One byte more than the cap: a longer manifest is refused, never read as a prefix.
                fs.file(file).reader().take(MANIFEST_CAP + 1).read_to_end(&mut buf).map_err(|e| cannot(path, format!("its manifest: {e}")))?;
                if buf.len() as u64 > MANIFEST_CAP {
                    return Err(cannot(path, "its manifest is larger than expected"));
                }
                manifest = Some(buf);
            }
        }
    }
    let bytes = manifest.ok_or_else(|| cannot(path, "it has no Velopack manifest (usr/bin/sq.version)"))?;
    let manifest = package::parse(&bytes).map_err(|e| cannot(path, e))?;
    Ok(Destination { manifest, stamp })
}

/// This running build's own identity must be what the destination says.
pub fn require_same(cfg: &Config, d: &Destination) -> Result<()> {
    let m = &d.manifest;
    if m.id == cfg.pack_id && m.channel == cfg.channel && m.version == cfg.current {
        return Ok(());
    }
    Err(UpdateError::new(
        Kind::Identity,
        format!(
            "the file to update says it is {} {} on {}, but this running program is {} {} on {}; not updating it (if it was already updated, start Prim again)",
            m.id, m.version, m.channel, cfg.pack_id, cfg.current, cfg.channel
        ),
    ))
}

/// Is the file at `path` still the one that was read?
pub fn unchanged(path: &Path, stamp: &Stamp) -> bool {
    fs::metadata(path).is_ok_and(|m| Stamp::of(&m) == *stamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_not_an_elf_is_refused_by_name() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.AppImage");
        std::fs::write(&p, b"#!/bin/sh\necho hi\n").unwrap();
        let e = read_destination(&p).unwrap_err();
        assert_eq!(e.kind, Kind::Identity);
        assert!(e.msg.contains("not updating"), "{e}");
    }
}
