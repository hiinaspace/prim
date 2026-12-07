//! A TUF repository writer for tests. Every key is generated here, per test, and thrown away.
//! (`tough`'s own editor is built for release signing; tests need to write broken repositories
//! on purpose, so this builds the JSON by hand: canonical form, Ed25519, consistent snapshots.)

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use olpc_cjson::CanonicalFormatter;
use ring::digest;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::Serialize;
use serde_json::{json, Map, Value};

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn canon(v: &Value) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, CanonicalFormatter::new());
    v.serialize(&mut ser).unwrap();
    buf
}

pub fn sha256(b: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, b).as_ref())
}

#[derive(Clone)]
pub struct Key {
    pkcs8: Vec<u8>,
    pub public_hex: String,
}

impl Key {
    pub fn new() -> Key {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref().to_vec();
        let pair = Ed25519KeyPair::from_pkcs8(&pkcs8).unwrap();
        Key { public_hex: hex(pair.public_key().as_ref()), pkcs8 }
    }

    pub fn json(&self) -> Value {
        json!({"keytype": "ed25519", "scheme": "ed25519", "keyval": {"public": self.public_hex}})
    }

    pub fn id(&self) -> String {
        sha256(&canon(&self.json()))
    }

    fn sign(&self, msg: &[u8]) -> String {
        let pair = Ed25519KeyPair::from_pkcs8(&self.pkcs8).unwrap();
        hex(pair.sign(msg).as_ref())
    }
}

#[derive(Clone)]
pub struct Keys {
    pub root: Key,
    pub timestamp: Key,
    pub snapshot: Key,
    pub targets: Key,
    pub channels: BTreeMap<String, Key>,
}

impl Keys {
    pub fn new(channels: &[&str]) -> Keys {
        Keys { root: Key::new(), timestamp: Key::new(), snapshot: Key::new(), targets: Key::new(), channels: channels.iter().map(|c| (c.to_string(), Key::new())).collect() }
    }
}

/// `{"signed": ..., "signatures": [...]}` signed by each key given.
pub fn signed(body: Value, keys: &[&Key]) -> Vec<u8> {
    let msg = canon(&body);
    let sigs: Vec<Value> = keys.iter().map(|k| json!({"keyid": k.id(), "sig": k.sign(&msg)})).collect();
    serde_json::to_vec_pretty(&json!({"signed": body, "signatures": sigs})).unwrap()
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn at(offset_secs: i64) -> String {
    jiff::Timestamp::from_second(now() + offset_secs).unwrap().to_string()
}

const DAY: i64 = 86_400;

#[derive(Clone)]
pub struct Pkg {
    /// The delegated role that lists it, and the channel in its name.
    pub channel: String,
    pub role: String,
    pub pack: String,
    pub version: String,
    /// The package file. Built from the embedded fields by `Pkg::new`; replace it to serve other bytes.
    pub bytes: Vec<u8>,
    /// What the manifest inside the package says (`Pkg::rebuild` regenerates `bytes` from these).
    pub embed_pack: String,
    pub embed_version: String,
    pub embed_channel: Option<String>,
    /// What the feed claims in `custom`, when it should disagree with the above.
    pub custom_channel: Option<String>,
    pub custom_pack: Option<String>,
    pub custom_version: Option<String>,
    pub custom_kind: Option<String>,
    pub file: Option<String>,
    /// A manifest to write verbatim instead of the generated one.
    pub nuspec_override: Option<String>,
}

impl Pkg {
    /// A real zip archive with a Velopack-style manifest and some payload. The manifest's text is
    /// stored uncompressed so the stand-in updater can read the version with `grep`.
    pub fn new(channel: &str, pack: &str, version: &str) -> Pkg {
        let mut p = Pkg { channel: channel.into(), role: channel.into(), pack: pack.into(), version: version.into(), bytes: vec![], embed_pack: pack.into(), embed_version: version.into(), embed_channel: Some(channel.into()), custom_channel: None, custom_pack: None, custom_version: None, custom_kind: None, file: None, nuspec_override: None };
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

    fn file_name(&self) -> String {
        self.file.clone().unwrap_or_else(|| format!("{}-{}-full.nupkg", self.pack, self.version))
    }

    pub fn target_name(&self) -> String {
        format!("{}@{}", self.channel, self.file_name())
    }
}

#[derive(Clone)]
pub struct Feed {
    pub keys: Keys,
    /// The keys the root file lists for the root role, and how many must sign it.
    pub root_keys: Vec<Key>,
    pub root_threshold: u64,
    pub root_version: u64,
    pub consistent_snapshot: bool,
    pub root_signers: Vec<Key>,
    /// Every root version written, so a client can walk `N.root.json`.
    pub roots: BTreeMap<u64, Vec<u8>>,
    pub timestamp_version: u64,
    /// The snapshot version the timestamp points at, when it should not be `snapshot_version`.
    pub timestamp_points_at: Option<u64>,
    pub snapshot_version: u64,
    pub targets_version: u64,
    pub channel_versions: BTreeMap<String, u64>,
    /// What the snapshot says a role's version is, when it should differ from the role file.
    pub snapshot_role_version: BTreeMap<String, u64>,
    /// Seconds from now.
    pub expires_root: i64,
    pub expires_timestamp: i64,
    pub expires_snapshot: i64,
    pub expires_targets: i64,
    pub expires_channel: i64,
    pub packages: Vec<Pkg>,
    /// Roles whose signatures come from a key the root has never heard of.
    pub forge: BTreeSet<&'static str>,
    /// Roles signed by nobody.
    pub unsigned: BTreeSet<&'static str>,
}

impl Feed {
    pub fn new(channels: &[&str]) -> Feed {
        let keys = Keys::new(channels);
        Feed {
            root_keys: vec![keys.root.clone()],
            root_signers: vec![keys.root.clone()],
            keys,
            root_threshold: 1,
            root_version: 1,
            consistent_snapshot: true,
            roots: BTreeMap::new(),
            timestamp_version: 1,
            timestamp_points_at: None,
            snapshot_version: 1,
            targets_version: 1,
            channel_versions: channels.iter().map(|c| (c.to_string(), 1)).collect(),
            snapshot_role_version: BTreeMap::new(),
            expires_root: 365 * DAY,
            expires_timestamp: 7 * DAY,
            expires_snapshot: 30 * DAY,
            expires_targets: 90 * DAY,
            expires_channel: 90 * DAY,
            packages: Vec::new(),
            forge: BTreeSet::new(),
            unsigned: BTreeSet::new(),
        }
    }

    /// Bump every role's version (a new publish).
    pub fn publish(&mut self, n: u64) {
        self.timestamp_version = n;
        self.snapshot_version = n;
        self.targets_version = n;
        for v in self.channel_versions.values_mut() {
            *v = n;
        }
        self.timestamp_points_at = None;
        self.snapshot_role_version.clear();
    }

    pub fn with_package(mut self, p: Pkg) -> Feed {
        self.packages.push(p);
        self
    }

    fn signers(&self, role: &'static str, honest: &[&Key]) -> Vec<Key> {
        if self.unsigned.contains(role) {
            return vec![];
        }
        if self.forge.contains(role) {
            return vec![Key::new()];
        }
        honest.iter().map(|k| (*k).clone()).collect()
    }

    fn root_json(&self) -> Vec<u8> {
        let mut keys = Map::new();
        for k in self.root_keys.iter().chain([&self.keys.timestamp, &self.keys.snapshot, &self.keys.targets]) {
            keys.insert(k.id(), k.json());
        }
        let body = json!({
            "_type": "root", "spec_version": "1.0.0", "consistent_snapshot": self.consistent_snapshot,
            "version": self.root_version, "expires": at(self.expires_root), "keys": keys,
            "roles": {
                "root": {"keyids": self.root_keys.iter().map(Key::id).collect::<Vec<_>>(), "threshold": self.root_threshold},
                "timestamp": {"keyids": [self.keys.timestamp.id()], "threshold": 1},
                "snapshot": {"keyids": [self.keys.snapshot.id()], "threshold": 1},
                "targets": {"keyids": [self.keys.targets.id()], "threshold": 1},
            }
        });
        let signers: Vec<Key> = self.root_signers.clone();
        let refs: Vec<&Key> = signers.iter().collect();
        signed(body, &refs)
    }

    /// The root file for the current `root_version`, as a client would be built with.
    pub fn root_bytes(&mut self) -> Vec<u8> {
        let b = self.root_json();
        self.roots.insert(self.root_version, b.clone());
        b
    }

    fn channel_doc(&self, role: &str) -> Vec<u8> {
        let mut targets = Map::new();
        for p in self.packages.iter().filter(|p| p.role == role) {
            targets.insert(
                p.target_name(),
                json!({
                    "length": p.bytes.len(), "hashes": {"sha256": sha256(&p.bytes)},
                    "custom": {
                        "kind": p.custom_kind.clone().unwrap_or("velopack-full".into()),
                        "channel": p.custom_channel.clone().unwrap_or(p.channel.clone()),
                        "pack_id": p.custom_pack.clone().unwrap_or(p.pack.clone()),
                        "version": p.custom_version.clone().unwrap_or(p.version.clone()),
                    }
                }),
            );
        }
        let body = json!({"_type": "targets", "spec_version": "1.0.0", "version": self.channel_versions[role], "expires": at(self.expires_channel), "targets": targets});
        let honest = self.keys.channels[role].clone();
        let sg = self.signers("channel", &[&honest]);
        let refs: Vec<&Key> = sg.iter().collect();
        signed(body, &refs)
    }

    fn targets_doc(&self) -> Vec<u8> {
        let mut keys = Map::new();
        let mut roles = Vec::new();
        for (name, k) in &self.keys.channels {
            if !self.channel_versions.contains_key(name) {
                continue;
            }
            keys.insert(k.id(), k.json());
            roles.push(json!({"name": name, "keyids": [k.id()], "threshold": 1, "paths": [format!("{name}@*")], "terminating": true}));
        }
        let body = json!({
            "_type": "targets", "spec_version": "1.0.0", "version": self.targets_version, "expires": at(self.expires_targets),
            "targets": {}, "delegations": {"keys": keys, "roles": roles}
        });
        let sg = self.signers("targets", &[&self.keys.targets]);
        let refs: Vec<&Key> = sg.iter().collect();
        signed(body, &refs)
    }

    fn snapshot_doc(&self) -> Vec<u8> {
        let mut meta = Map::new();
        meta.insert("targets.json".into(), json!({"version": self.targets_version}));
        for (name, v) in &self.channel_versions {
            let v = self.snapshot_role_version.get(name).copied().unwrap_or(*v);
            meta.insert(format!("{name}.json"), json!({"version": v}));
        }
        let body = json!({"_type": "snapshot", "spec_version": "1.0.0", "version": self.snapshot_version, "expires": at(self.expires_snapshot), "meta": meta});
        let sg = self.signers("snapshot", &[&self.keys.snapshot]);
        let refs: Vec<&Key> = sg.iter().collect();
        signed(body, &refs)
    }

    fn timestamp_doc(&self, snapshot: &[u8]) -> Vec<u8> {
        let pointed = self.timestamp_points_at.unwrap_or(self.snapshot_version);
        let body = json!({
            "_type": "timestamp", "spec_version": "1.0.0", "version": self.timestamp_version, "expires": at(self.expires_timestamp),
            "meta": {"snapshot.json": {"version": pointed, "length": snapshot.len(), "hashes": {"sha256": sha256(snapshot)}}}
        });
        let sg = self.signers("timestamp", &[&self.keys.timestamp]);
        let refs: Vec<&Key> = sg.iter().collect();
        signed(body, &refs)
    }

    /// Write the repository under `dir` (`metadata/` and `targets/`). Existing files stay, as on
    /// a server that keeps old versions: only `timestamp.json` is rewritten in place.
    pub fn write(&mut self, dir: &Path) {
        let meta = dir.join("metadata");
        let targets = dir.join("targets");
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::create_dir_all(&targets).unwrap();
        let root = self.root_bytes();
        for (v, b) in &self.roots {
            std::fs::write(meta.join(format!("{v}.root.json")), b).unwrap();
        }
        let _ = root;
        let snap = self.snapshot_doc();
        // Written under the version the timestamp names, so a rolled-back timestamp finds its
        // (older) snapshot, and a bad pointer finds the file it points at.
        let pointed = self.timestamp_points_at.unwrap_or(self.snapshot_version);
        std::fs::write(meta.join(format!("{}.snapshot.json", self.snapshot_version)), &snap).unwrap();
        if pointed != self.snapshot_version && !meta.join(format!("{pointed}.snapshot.json")).exists() {
            std::fs::write(meta.join(format!("{pointed}.snapshot.json")), &snap).unwrap();
        }
        let pointed_bytes = std::fs::read(meta.join(format!("{pointed}.snapshot.json"))).unwrap();
        std::fs::write(meta.join(format!("{}.targets.json", self.targets_version)), self.targets_doc()).unwrap();
        for name in self.channel_versions.keys() {
            let v = self.channel_versions[name];
            std::fs::write(meta.join(format!("{v}.{name}.json")), self.channel_doc(name)).unwrap();
            // A snapshot that lists a different version than the file has needs that file too.
            if let Some(sv) = self.snapshot_role_version.get(name) {
                let p = meta.join(format!("{sv}.{name}.json"));
                if !p.exists() {
                    std::fs::write(p, self.channel_doc(name)).unwrap();
                }
            }
        }
        std::fs::write(meta.join("timestamp.json"), self.timestamp_doc(&pointed_bytes)).unwrap();
        for p in &self.packages {
            let name = format!("{}.{}", sha256(&p.bytes), p.target_name());
            std::fs::write(targets.join(name), &p.bytes).unwrap();
        }
    }
}
