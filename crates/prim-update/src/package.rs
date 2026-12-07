//! What a Velopack package or installed image says it is: pack id, version and channel, read from
//! its `.nuspec` manifest with a real XML parser (comments and nesting cannot spoof a field).
//!
//! The same manifest is in two places: top level of a `.nupkg` (a zip), and as `usr/bin/sq.version`
//! inside an installed AppImage (see `identity`).

use std::io::Read;
use std::path::Path;

use semver::Version;

use crate::error::{Kind, Result, UpdateError};
use crate::fsx;

const NUSPEC_NS: &str = "http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd";
const LIMIT: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub version: Version,
    pub channel: String,
}

fn bad(what: impl std::fmt::Display) -> UpdateError {
    UpdateError::new(Kind::Package, format!("the package manifest is not usable: {what}"))
}

/// Parse a nuspec: root `package` holding exactly one `metadata`, which holds exactly one each of
/// `id`, `version` and `channel`, all in the root's namespace and none empty.
pub fn parse(bytes: &[u8]) -> Result<Manifest> {
    let text = std::str::from_utf8(bytes).map_err(|_| bad("it is not text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut opts = roxmltree::ParsingOptions::default();
    opts.allow_dtd = false;
    opts.nodes_limit = 10_000;
    let doc = roxmltree::Document::parse_with_options(text, opts).map_err(bad)?;
    let root = doc.root_element();
    let ns = root.tag_name().namespace().unwrap_or("");
    if root.tag_name().name() != "package" || (!ns.is_empty() && ns != NUSPEC_NS) {
        return Err(bad("its root is not a nuspec package"));
    }
    let in_ns = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name && n.tag_name().namespace().unwrap_or("") == ns;
    let mut metadata = root.children().filter(|n| in_ns(n, "metadata"));
    let (Some(metadata), None) = (metadata.next(), metadata.next()) else { return Err(bad("it must have exactly one metadata element")) };
    let field = |name: &str| -> Result<String> {
        let mut it = metadata.children().filter(|n| in_ns(n, name));
        let (Some(n), None) = (it.next(), it.next()) else { return Err(bad(format!("it must have exactly one {name}"))) };
        if n.children().any(|c| c.is_element()) {
            return Err(bad(format!("{name} has nested elements")));
        }
        // Character data only: roxmltree gives a comment's body through `text()` too, and a comment
        // inside a required field must not satisfy it.
        let v: String = n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect::<String>().trim().to_string();
        if v.is_empty() {
            return Err(bad(format!("{name} is empty")));
        }
        Ok(v)
    };
    let version = Version::parse(&field("version")?).map_err(|e| bad(format!("version: {e}")))?;
    Ok(Manifest { id: field("id")?, version, channel: field("channel")? })
}

/// The manifest of a `.nupkg`: its one top-level `.nuspec`.
pub fn read_nupkg(path: &Path) -> Result<Manifest> {
    let file = fsx::open_regular(path)
        .map_err(|e| UpdateError::new(Kind::Package, format!("the package cannot be read: {e:#}")))?
        .ok_or_else(|| UpdateError::new(Kind::Package, "the package is gone"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| UpdateError::new(Kind::Package, format!("the package is not a zip archive: {e}")))?;
    let mut found = None;
    for i in 0..zip.len() {
        let f = zip.by_index(i).map_err(|e| UpdateError::new(Kind::Package, format!("the package archive is damaged: {e}")))?;
        let n = f.name();
        if !n.contains('/') && !n.contains('\\') && n.to_ascii_lowercase().ends_with(".nuspec") {
            if found.is_some() {
                return Err(bad("the package has more than one manifest"));
            }
            found = Some(i);
        }
    }
    let i = found.ok_or_else(|| bad("the package has no manifest"))?;
    let f = zip.by_index(i).map_err(|e| UpdateError::new(Kind::Package, format!("the package archive is damaged: {e}")))?;
    if f.size() > LIMIT {
        return Err(bad("the manifest is too large"));
    }
    let mut buf = Vec::new();
    f.take(LIMIT + 1).read_to_end(&mut buf).map_err(|e| UpdateError::new(Kind::Package, format!("the package archive is damaged: {e}")))?;
    if buf.len() as u64 > LIMIT {
        return Err(bad("the manifest is too large"));
    }
    parse(&buf)
}

/// A package must be the one the signed feed entry said it is, for this install: the same version
/// string, build metadata included.
pub fn check(m: &Manifest, pack_id: &str, channel: &str, signed: &Version) -> Result<()> {
    if m.id != pack_id || m.channel != channel || m.version != *signed {
        return Err(UpdateError::new(
            Kind::Package,
            format!("the package says it is {} {} on {}, not the {} {} on {} the feed signed; discarded", m.id, m.version, m.channel, pack_id, signed, channel),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"";

    fn ok(body: &str) -> Manifest {
        parse(format!("<?xml version=\"1.0\"?><package {NS}><metadata>{body}</metadata></package>").as_bytes()).unwrap()
    }

    fn bad(text: &str) -> String {
        parse(text.as_bytes()).unwrap_err().to_string()
    }

    #[test]
    fn a_velopack_manifest_is_read() {
        let m = ok("<id>PrimBeta</id><version>2.0.0</version><channel>beta-linux</channel><title>x</title>");
        assert_eq!((m.id.as_str(), m.version.to_string().as_str(), m.channel.as_str()), ("PrimBeta", "2.0.0", "beta-linux"));
        // no namespace, a byte order mark and padding are all fine
        parse("\u{feff}<package><metadata><id> A </id><version>1.0.0</version><channel>c</channel></metadata></package>".as_bytes()).unwrap();
    }

    #[test]
    fn a_field_inside_a_comment_is_not_a_field() {
        let e = bad(&format!("<package {NS}><metadata><id>A</id><version>1.0.0</version><!-- <channel>c</channel> --></metadata></package>"));
        assert!(e.contains("exactly one channel"), "{e}");
        let m = ok("<!-- <id>Evil</id> --><id>A</id><version>1.0.0</version><channel>c</channel>");
        assert_eq!(m.id, "A");
    }

    #[test]
    fn a_missing_duplicated_empty_or_nested_field_is_refused() {
        for body in [
            "<id>A</id><version>1.0.0</version>",
            "<version>1.0.0</version><channel>c</channel>",
            "<id>A</id><id>B</id><version>1.0.0</version><channel>c</channel>",
            "<id>A</id><version>1.0.0</version><channel> </channel>",
            "<id>A</id><version>not-semver</version><channel>c</channel>",
            "<id>A</id><version>1.0.0</version><channel><x>c</x></channel>",
        ] {
            let r = parse(format!("<package {NS}><metadata>{body}</metadata></package>").as_bytes());
            assert!(r.is_err(), "{body}");
        }
    }

    #[test]
    fn a_comment_inside_a_required_field_does_not_satisfy_it() {
        for body in ["<id>A</id><version>1.0.0</version><channel><!--beta-linux--></channel>", "<id><!--A--></id><version>1.0.0</version><channel>c</channel>", "<id>A</id><version><!--1.0.0--></version><channel>c</channel>"] {
            let r = parse(format!("<package {NS}><metadata>{body}</metadata></package>").as_bytes());
            assert!(r.is_err(), "{body}");
        }
        // text around a comment is still the field's text
        let m = ok("<id>A</id><version>1.0.0</version><channel>be<!--x-->ta</channel>");
        assert_eq!(m.channel, "beta");
    }

    #[test]
    fn build_metadata_is_part_of_the_identity() {
        let m = ok("<id>PrimBeta</id><version>2.0.0+release2</version><channel>c</channel>");
        assert!(check(&m, "PrimBeta", "c", &"2.0.0+release2".parse().unwrap()).is_ok());
        assert!(check(&m, "PrimBeta", "c", &"2.0.0+release1".parse().unwrap()).is_err());
        assert!(check(&m, "PrimBeta", "c", &"2.0.0".parse().unwrap()).is_err());
    }

    #[test]
    fn a_wrong_namespace_a_second_metadata_or_a_dtd_is_refused() {
        assert!(parse(b"<package xmlns=\"urn:other\"><metadata><id>A</id><version>1.0.0</version><channel>c</channel></metadata></package>").is_err());
        let two = format!("<package {NS}><metadata><id>A</id><version>1.0.0</version><channel>c</channel></metadata><metadata/></package>");
        assert!(parse(two.as_bytes()).is_err());
        assert!(parse(b"<!DOCTYPE package [<!ENTITY e \"x\">]><package><metadata><id>&e;</id><version>1.0.0</version><channel>c</channel></metadata></package>").is_err());
        assert!(parse(&[0xff, 0xfe]).is_err());
    }
}
