//! What a package says it is, read from inside it.
//!
//! A signed feed entry names the package and gives its hash, but the signature only vouches for
//! those bytes. A publisher who signs the wrong archive under the right name would otherwise pass
//! every other check. The manifest (`*.nuspec`, at the top of the archive) carries the pack id and
//! version, and the channel when the packer wrote one; they must agree with the signed entry and with
//! this install before the package is staged.

use std::io::Read;
use std::path::Path;

use crate::error::{Kind, Result, UpdateError};

#[derive(Debug, PartialEq, Eq)]
pub struct Embedded {
    pub id: String,
    pub version: String,
    pub channel: Option<String>,
}

fn bad(why: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(Kind::Package, format!("the package is not a usable Velopack package ({why}); discarded"))
}

pub fn read_embedded(path: &Path) -> Result<Embedded> {
    let f = std::fs::File::open(path).map_err(|e| bad(e))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| bad(e))?;
    let mut found = None;
    for i in 0..z.len() {
        let e = z.by_index(i).map_err(|e| bad(e))?;
        let n = e.name();
        if !n.contains('/') && n.ends_with(".nuspec") {
            if found.is_some() {
                return Err(bad("it has more than one manifest"));
            }
            found = Some(i);
        }
    }
    let i = found.ok_or_else(|| bad("it has no manifest"))?;
    let e = z.by_index(i).map_err(|e| bad(e))?;
    let mut xml = String::new();
    e.take(1 << 20).read_to_string(&mut xml).map_err(|e| bad(e))?;
    parse(&xml)
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&format!("</{name}>"))? + s;
    let v = xml[s..e].trim();
    (!v.is_empty()).then(|| v.to_string())
}

pub fn parse(xml: &str) -> Result<Embedded> {
    let id = tag(xml, "id").ok_or_else(|| bad("its manifest has no id"))?;
    let version = tag(xml, "version").ok_or_else(|| bad("its manifest has no version"))?;
    Ok(Embedded { id, version, channel: tag(xml, "channel") })
}

/// The package must be the one the signed entry and this install expect.
pub fn check(e: &Embedded, pack_id: &str, channel: &str, version: &semver::Version) -> Result<()> {
    if e.id != pack_id {
        return Err(UpdateError::new(Kind::Package, format!("the package says it is {}, but this install is {pack_id}; discarded", e.id)));
    }
    if semver::Version::parse(&e.version).ok().as_ref() != Some(version) {
        return Err(UpdateError::new(Kind::Package, format!("the package says it is version {}, but the feed says {version}; discarded", e.version)));
    }
    if let Some(c) = &e.channel {
        if c != channel {
            return Err(UpdateError::new(Kind::Package, format!("the package is built for channel {c}, not {channel}; discarded")));
        }
    }
    Ok(())
}
