//! A signed Velopack feed writer for tests. Keys are throwaway: random per test, never anyone's.
//! The feed file has the shape `vpk` writes (`releases.<channel>.json`, `{"Assets": [...]}`), and
//! the signature is an sshsig made in-process with the same crate the updater verifies with.

#![allow(dead_code)]

use std::path::Path;

use ring::digest;
use ssh_key::private::Ed25519Keypair;
use ssh_key::{HashAlg, LineEnding, PrivateKey};

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256(b: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, b).as_ref())
}

/// A throwaway ed25519 key.
#[derive(Clone)]
pub struct Key {
    sk: PrivateKey,
}

impl Key {
    pub fn new() -> Key {
        use std::io::Read;
        let mut seed = [0u8; 32];
        std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut seed).unwrap();
        Key { sk: PrivateKey::from(Ed25519Keypair::from_seed(&seed)) }
    }

    /// `ssh-ed25519 AAAA...`: what a build bakes in.
    pub fn public_line(&self) -> String {
        self.sk.public_key().to_openssh().unwrap()
    }

    pub fn sign(&self, namespace: &str, msg: &[u8]) -> String {
        self.sk.sign(namespace, HashAlg::Sha512, msg).unwrap().to_pem(LineEnding::LF).unwrap()
    }
}

pub fn namespace(pack: &str, channel: &str) -> String {
    format!("prim-release:{pack}:{channel}")
}

#[derive(Clone)]
pub struct Pkg {
    pub pack: String,
    pub version: String,
    /// The package file. Built from the embedded fields by `Pkg::new`; replace it to serve other bytes.
    pub bytes: Vec<u8>,
    /// What the manifest inside the package says (`Pkg::rebuild` regenerates `bytes` from these).
    pub embed_pack: String,
    pub embed_version: String,
    pub embed_channel: Option<String>,
    pub file: Option<String>,
    /// A manifest to write verbatim instead of the generated one.
    pub nuspec_override: Option<String>,
    /// What the feed says, when it should differ from the bytes.
    pub kind: String,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    /// Written to the feed (false: the file is served but not listed).
    pub listed: bool,
}

impl Pkg {
    /// A real zip archive with a Velopack-style manifest and some payload. The manifest's text is
    /// stored uncompressed so the stand-in updater can read the version with `grep`.
    pub fn new(channel: &str, pack: &str, version: &str) -> Pkg {
        let mut p = Pkg { pack: pack.into(), version: version.into(), bytes: vec![], embed_pack: pack.into(), embed_version: version.into(), embed_channel: Some(channel.into()), file: None, nuspec_override: None, kind: "Full".into(), sha256: None, size: None, listed: true };
        p.rebuild();
        p
    }

    pub fn rebuild(&mut self) {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let ch = self.embed_channel.as_ref().map(|c| format!("<channel>{c}</channel>")).unwrap_or_default();
        let nuspec = self.nuspec_override.clone().unwrap_or_else(|| format!("<?xml version=\"1.0\"?><package xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\"><metadata><id>{}</id><version>{}</version>{ch}</metadata></package>", self.embed_pack, self.embed_version));
        z.start_file(format!("{}.nuspec", self.embed_pack), stored).unwrap();
        z.write_all(nuspec.as_bytes()).unwrap();
        z.start_file("lib/app/payload.bin", stored).unwrap();
        z.write_all(&(0..4096u32).map(|i| (i % 251) as u8).collect::<Vec<_>>()).unwrap();
        self.bytes = z.finish().unwrap().into_inner();
    }

    pub fn file_name(&self) -> String {
        self.file.clone().unwrap_or_else(|| format!("{}-{}-full.nupkg", self.pack, self.version))
    }
}

#[derive(Clone)]
pub struct Feed {
    pub pack: String,
    pub channel: String,
    pub packages: Vec<Pkg>,
    /// The key that signs the feed.
    pub key: Key,
    /// Sign for another namespace than the channel's own.
    pub namespace: Option<String>,
    /// Write no signature file.
    pub unsigned: bool,
}

impl Feed {
    pub fn new(pack: &str, channel: &str, key: &Key) -> Feed {
        Feed { pack: pack.into(), channel: channel.into(), packages: Vec::new(), key: key.clone(), namespace: None, unsigned: false }
    }

    pub fn with_package(mut self, p: Pkg) -> Feed {
        self.packages.push(p);
        self
    }

    pub fn file_name(&self) -> String {
        format!("releases.{}.json", self.channel)
    }

    pub fn json(&self) -> Vec<u8> {
        let assets: Vec<serde_json::Value> = self
            .packages
            .iter()
            .filter(|p| p.listed)
            .map(|p| {
                serde_json::json!({
                    "PackageId": p.pack,
                    "Version": p.version,
                    "Type": p.kind,
                    "FileName": p.file_name(),
                    "SHA1": "0000000000000000000000000000000000000000",
                    "SHA256": p.sha256.clone().unwrap_or_else(|| sha256(&p.bytes)),
                    "Size": p.size.unwrap_or(p.bytes.len() as u64),
                    "NotesMarkdown": "",
                    "NotesHtml": ""
                })
            })
            .collect();
        serde_json::to_vec_pretty(&serde_json::json!({ "Assets": assets })).unwrap()
    }

    pub fn signature(&self, feed_bytes: &[u8]) -> String {
        self.key.sign(&self.namespace.clone().unwrap_or_else(|| namespace(&self.pack, &self.channel)), feed_bytes)
    }

    /// Write the packages, the feed and (unless `unsigned`) its signature into `dir`.
    pub fn write(&self, dir: &Path) {
        for p in &self.packages {
            if !p.file_name().contains('/') {
                std::fs::write(dir.join(p.file_name()), &p.bytes).unwrap();
            }
        }
        let json = self.json();
        std::fs::write(dir.join(self.file_name()), &json).unwrap();
        let sig = dir.join(format!("{}.sig", self.file_name()));
        if self.unsigned {
            let _ = std::fs::remove_file(&sig);
        } else {
            std::fs::write(sig, self.signature(&json)).unwrap();
        }
    }
}
