//! Per-computer audio settings for the voice client and its window: which microphone and
//! speakers to use (by name, overriding the OS default), input gain, output volume, a live
//! level meter, and the microphone loopback test.
//!
//! Nothing here touches the wire. The settings are a small JSON file on this computer
//! (`$XDG_CONFIG_HOME/prim/audio.json`, or `PRIM_AUDIO_SETTINGS`), read by `prim voice` and
//! written by the room window. Levels go to a small file the window polls (`--levels PATH`,
//! 32 bytes rewritten ~30 times a second), so there is no extra socket and the room's
//! `rt.sock` stays voice frames plus listener pose.
//!
//! Where processing would slot in later: `Audio::condition_input` is the one place the
//! capture path touches samples before the encoder (and before the meter). Noise
//! suppression or echo cancellation belong there, after gain and before the meter
//! reads. The automatic gain on the sent voice (`agc.rs`) is not there: it is applied by the
//! encoder thread (`send::level_voice`) after the meter, so the meter keeps showing the
//! microphone's own level (what its gain setting does) while the loopback test and the viseme
//! analyzer take the levelled samples that are sent.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::config::Flags;
use crate::ring::Ring;

/// A device as saved and as listed: a backend id (stable) and a display name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRef {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// None: the system default.
    pub input: Option<DeviceRef>,
    pub output: Option<DeviceRef>,
    pub gain_db: f32,
    /// Automatic gain on the voice that is sent (`agc.rs`): quiet and loud talkers come out at a similar level.
    /// On unless the file says `"agc": false`.
    pub agc: bool,
    /// Noise suppression on the voice that is sent (`denoise.rs`, RNNoise). Off unless the file says `"denoise": true`
    /// (or `--denoise`); read live, so it can be flipped in a running session by editing the file.
    pub denoise: bool,
    /// Linear output volume, 0.0..=2.0.
    pub volume: f32,
    /// Master gain on everyone's received voice, hundredths of a dB (`gains::SILENT`: off).
    pub voice_cdb: i32,
    /// Gain on one member's received voice, by the member's key in hex, hundredths of a dB.
    /// Only members whose gain is not unity are kept; members who left are kept too.
    pub people: std::collections::BTreeMap<String, i32>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            input: None,
            output: None,
            gain_db: 0.0,
            agc: true,
            denoise: false,
            volume: 1.0,
            voice_cdb: 0,
            people: Default::default(),
        }
    }
}

/// A gain from a file, into the range, without wrapping a value that does not fit 32 bits.
fn clamp_i64_cdb(g: i64) -> i32 {
    crate::gains::clamp_cdb(g.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

pub const GAIN_DB_RANGE: (f32, f32) = (-20.0, 30.0);

fn dev_to_json(d: &Option<DeviceRef>) -> Value {
    match d {
        Some(d) => json!({"id": d.id, "name": d.name}),
        None => Value::Null,
    }
}

fn dev_from_json(v: &Value) -> Option<DeviceRef> {
    Some(DeviceRef {
        id: v.get("id")?.as_str()?.to_string(),
        name: v.get("name")?.as_str()?.to_string(),
    })
}

impl Settings {
    pub fn path() -> PathBuf {
        if let Some(p) = std::env::var_os("PRIM_AUDIO_SETTINGS").filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
        let base = prim_sys::paths::config_home();
        base.join("prim").join("audio.json")
    }

    /// Missing or unreadable file: the defaults (nothing saved is not an error).
    pub fn load() -> Settings {
        Settings::load_from(&Settings::path())
    }

    pub fn load_from(path: &Path) -> Settings {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Settings::default();
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            return Settings::default();
        };
        Settings {
            input: v.get("input").and_then(dev_from_json),
            output: v.get("output").and_then(dev_from_json),
            gain_db: v
                .get("gain_db")
                .and_then(Value::as_f64)
                .map(|g| (g as f32).clamp(GAIN_DB_RANGE.0, GAIN_DB_RANGE.1))
                .unwrap_or(0.0),
            agc: v.get("agc").and_then(Value::as_bool).unwrap_or(true),
            denoise: v.get("denoise").and_then(Value::as_bool).unwrap_or(false),
            volume: v
                .get("volume")
                .and_then(Value::as_f64)
                .map(|g| (g as f32).clamp(0.0, 2.0))
                .unwrap_or(1.0),
            voice_cdb: v.get("voice_cdb").and_then(Value::as_i64).map(clamp_i64_cdb).unwrap_or(0),
            people: v
                .get("people")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, g)| Some((k.clone(), clamp_i64_cdb(g.as_i64()?))))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Settings::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let v = json!({"v": 1, "input": dev_to_json(&self.input), "output": dev_to_json(&self.output),
                       "gain_db": self.gain_db, "agc": self.agc, "denoise": self.denoise, "volume": self.volume,
                       "voice_cdb": self.voice_cdb, "people": self.people});
        write_atomic(path, &v)
    }
}

/// Write `v` to `path` through a temp file of its own (process and counter in the name), so two
/// writers never rename each other's bytes, and a leftover name does not stop a save.
fn write_atomic(path: &Path, v: &Value) -> Result<()> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = path.with_extension(format!("json.tmp.{}.{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let r = std::fs::write(&tmp, serde_json::to_vec_pretty(v)?).and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(r?)
}

/// Read-modify-write: set `keys` in the JSON object at `path` and keep the rest. A file that
/// is there but is not a JSON object is set aside as `<name>.bad` first (`Ok(true)`), so a
/// fresh one never destroys what could still be read by hand.
fn update_file(path: &Path, keys: &[(&str, Value)]) -> Result<bool> {
    let mut set_aside = false;
    let mut v = match std::fs::read_to_string(path) {
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(v) if v.is_object() => v,
            _ => {
                let bad = path.with_extension("json.bad");
                std::fs::rename(path, &bad).with_context(|| format!("keeping the unreadable {} as {}", path.display(), bad.display()))?;
                set_aside = true;
                json!({"v": 1})
            }
        },
        Err(_) => json!({"v": 1}),
    };
    for (k, x) in keys {
        v[*k] = x.clone();
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    write_atomic(path, &v)?;
    Ok(set_aside)
}

/// The devices the room would accept a choice of: an id longer than `DEVICE_ID_MAX` bytes cannot
/// be carried, so it is not offered.
pub fn selectable(v: Vec<DeviceRef>) -> Vec<DeviceRef> {
    v.into_iter().filter(|d| d.id.len() <= room_core::rt::DEVICE_ID_MAX).collect()
}

pub fn db_to_linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// What a saved device resolves to against the devices that exist now.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    /// Nothing was chosen: the system default.
    Default,
    /// Index into the list.
    Named(usize),
    /// The saved device is gone: use the system default and say so.
    Missing(String),
}

/// Match by backend id first, then by display name (ids can change across a reboot while
/// the name stays).
pub fn resolve(want: &Option<DeviceRef>, avail: &[DeviceRef]) -> Resolved {
    let Some(w) = want else {
        return Resolved::Default;
    };
    if let Some(i) = avail.iter().position(|d| d.id == w.id) {
        return Resolved::Named(i);
    }
    // Names repeat (two hosts list the same card; two identical headsets): a name that
    // matches more than one device does not say which, so it counts as missing and the
    // system default is used instead of a guess.
    let mut same = avail.iter().enumerate().filter(|(_, d)| d.name == w.name);
    if let (Some((i, _)), None) = (same.next(), same.next()) {
        return Resolved::Named(i);
    }
    Resolved::Missing(w.name.clone())
}

/// Input level, published by the capture path and sampled by the levels writer.
#[derive(Default)]
pub struct Levels {
    /// Largest |sample| since the last `take_peak`, as f32 bits.
    in_peak: AtomicU32,
    /// Sum of squares (f32 bits, high half) and sample count (low half) since the last
    /// reading, in ONE word so a reading never pairs one callback's energy with another's
    /// count (two words did, and gave a window that read 3 dB low). The RMS is over that
    /// window (~50 ms), not one callback block, so it does not jitter with block size.
    in_acc: AtomicU64,
    /// Samples at or above full scale since start.
    clips: AtomicU32,
    out_peak: AtomicU32,
    /// `mono_us` of the latest input callback with samples (0: none yet).
    last_in_us: AtomicU64,
    /// The newest window's reading, published by the levels writer for reports: RMS and peak
    /// as f32 bits, and whether samples are arriving at all.
    pub_rms: AtomicU32,
    pub_peak: AtomicU32,
    pub_present: AtomicBool,
}

/// The floor of the dBFS scale: what silence reads.
pub const DB_FLOOR: f32 = -100.0;

/// A linear amplitude as dBFS, clamped to [`DB_FLOOR`].
pub fn to_dbfs(lin: f32) -> f32 {
    if lin <= 1e-5 {
        DB_FLOOR
    } else {
        (20.0 * lin.log10()).max(DB_FLOOR)
    }
}

/// How long after the last samples a microphone still counts as delivering them. A device
/// callback is 10 to 40 ms apart; this is several missed ones.
pub const PRESENT_US: u64 = 300_000;

fn max_bits(a: &AtomicU32, v: f32) {
    let mut cur = a.load(Ordering::Relaxed);
    while v > f32::from_bits(cur) {
        match a.compare_exchange_weak(cur, v.to_bits(), Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(c) => cur = c,
        }
    }
}

/// The live audio state shared by the callbacks, the levels writer and the settings watcher.
pub struct Audio {
    /// The chosen microphone and speakers (`None`: the system default). They change while
    /// voice runs (`set_input`, `set_output`).
    sel: Mutex<(Option<DeviceRef>, Option<DeviceRef>)>,
    gain: AtomicU32,
    agc: AtomicBool,
    denoise: AtomicBool,
    volume: AtomicU32,
    pub levels: Levels,
    /// Receive-mix gains, see `gains`.
    pub gains: crate::gains::Gains,
    /// Where the choices are kept (this profile's `audio.json`); `None` keeps nothing (tests).
    store: Option<PathBuf>,
    /// About the settings file itself (set aside as unreadable); empty when all is well.
    file_notice: Mutex<String>,
}

impl Audio {
    pub fn new(s: &Settings) -> Audio {
        Audio {
            sel: Mutex::new((s.input.clone(), s.output.clone())),
            gain: AtomicU32::new(db_to_linear(s.gain_db).to_bits()),
            agc: AtomicBool::new(s.agc),
            denoise: AtomicBool::new(s.denoise),
            volume: AtomicU32::new(s.volume.to_bits()),
            levels: Levels::default(),
            gains: crate::gains::Gains::new(s.voice_cdb, &s.people),
            store: None,
            file_notice: Mutex::new(String::new()),
        }
    }

    /// As `new`, and every accepted change is written to `path`.
    pub fn stored(s: &Settings, path: PathBuf) -> Audio {
        let mut a = Audio::new(s);
        a.store = Some(path);
        a
    }

    pub fn input(&self) -> Option<DeviceRef> {
        self.sel.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
    }

    pub fn output(&self) -> Option<DeviceRef> {
        self.sel.lock().unwrap_or_else(|e| e.into_inner()).1.clone()
    }

    pub fn set_input(&self, d: Option<DeviceRef>) {
        self.sel.lock().unwrap_or_else(|e| e.into_inner()).0 = d;
    }

    pub fn set_output(&self, d: Option<DeviceRef>) {
        self.sel.lock().unwrap_or_else(|e| e.into_inner()).1 = d;
    }

    /// Write what this client chose (devices and gains) into the profile's `audio.json`,
    /// leaving every other key (`gain_db`, `volume`, anything newer) as the file has it.
    pub fn persist(&self) -> Result<()> {
        let Some(path) = &self.store else { return Ok(()) };
        if crate::devstate::fault("no-persist") {
            return Ok(());
        }
        let (i, o) = {
            let g = self.sel.lock().unwrap_or_else(|e| e.into_inner());
            (g.0.clone(), g.1.clone())
        };
        let set_aside = update_file(
            path,
            &[
                ("input", dev_to_json(&i)),
                ("output", dev_to_json(&o)),
                ("voice_cdb", json!(self.gains.voice_cdb())),
                ("people", json!(self.gains.people_cdb())),
            ],
        )?;
        if set_aside {
            *self.file_notice.lock().unwrap_or_else(|e| e.into_inner()) =
                "The saved audio settings could not be read: kept as audio.json.bad and started a fresh file".into();
        }
        Ok(())
    }

    /// What to tell the person about the settings file itself (one line; empty when all is well).
    pub fn file_notice(&self) -> String {
        self.file_notice.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_gain_db(&self, db: f32) {
        self.gain
            .store(db_to_linear(db.clamp(GAIN_DB_RANGE.0, GAIN_DB_RANGE.1)).to_bits(), Ordering::Relaxed);
    }

    /// Is the sent voice levelled (`agc.rs`)? Read by the encoder thread every pass.
    pub fn agc_enabled(&self) -> bool {
        self.agc.load(Ordering::Relaxed)
    }

    pub fn set_agc(&self, on: bool) {
        self.agc.store(on, Ordering::Relaxed);
    }

    /// Is the sent voice denoised (`denoise.rs`)? Read by the encoder thread every pass.
    pub fn denoise_enabled(&self) -> bool {
        self.denoise.load(Ordering::Relaxed)
    }

    pub fn set_denoise(&self, on: bool) {
        self.denoise.store(on, Ordering::Relaxed);
    }

    pub fn set_volume(&self, v: f32) {
        self.volume.store(v.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
    }

    /// Gain, then the meter. Called on the capture path before the encoder, so the meter,
    /// the clip mark and the loopback test all see what other members are sent. Real-time
    /// safe: no allocation, no locks.
    pub fn condition_input(&self, buf: &mut [f32]) {
        let g = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let (mut peak, mut sq, mut clips) = (0f32, 0f32, 0u32);
        for s in buf.iter_mut() {
            if g != 1.0 {
                *s *= g;
            }
            let a = s.abs();
            peak = peak.max(a);
            sq += *s * *s;
            if a >= 0.999 {
                clips += 1;
            }
            // Processing (noise suppression) would go here, per sample or per block. The sent voice's AGC runs later, on the encoder thread.
        }
        if !buf.is_empty() {
            self.levels.last_in_us.store(crate::clock::mono_us(), Ordering::Relaxed);
            max_bits(&self.levels.in_peak, peak);
            let mut cur = self.levels.in_acc.load(Ordering::Relaxed);
            loop {
                let sq_sum = f32::from_bits((cur >> 32) as u32) + sq;
                let n = (cur as u32).saturating_add(buf.len() as u32);
                let new = ((sq_sum.to_bits() as u64) << 32) | n as u64;
                match self.levels.in_acc.compare_exchange_weak(cur, new, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => break,
                    Err(c) => cur = c,
                }
            }
            if clips > 0 {
                self.levels.clips.fetch_add(clips, Ordering::Relaxed);
            }
        }
    }

    /// Output volume, then the limiter (identity up to 0.8, bends towards 1.0 above, never past
    /// it), then the output meter. The last stage before the device: the voice mix, the
    /// loopback test and an output volume above unity all end up under the same ceiling, so
    /// nothing is hard-clipped by the device callback.
    pub fn condition_output(&self, buf: &mut [f32]) {
        let v = f32::from_bits(self.volume.load(Ordering::Relaxed));
        let mut peak = 0f32;
        for s in buf.iter_mut() {
            if v != 1.0 {
                *s *= v;
            }
            if s.abs() > 0.8 {
                *s = crate::gains::soft_limit(*s);
            }
            peak = peak.max(s.abs());
        }
        max_bits(&self.levels.out_peak, peak);
    }

    /// The microphone is delivering samples right now (a stream is open and calling back).
    fn mic_present(&self) -> bool {
        let t = self.levels.last_in_us.load(Ordering::Relaxed);
        t != 0 && crate::clock::mono_us().saturating_sub(t) < PRESENT_US
    }

    /// The microphone level over the writer's last window, in dBFS (RMS, peak): `None` while
    /// no microphone stream is delivering samples (closed, failed, not configured). Silence
    /// from an open microphone reads [`DB_FLOOR`], which is not the same thing.
    pub fn mic_level(&self) -> Option<(f32, f32)> {
        let (peak, rms) = self.mic_level_linear()?;
        Some((to_dbfs(rms), to_dbfs(peak)))
    }

    fn mic_level_linear(&self) -> Option<(f32, f32)> {
        if !self.levels.pub_present.load(Ordering::Relaxed) {
            return None;
        }
        Some((
            f32::from_bits(self.levels.pub_peak.load(Ordering::Relaxed)),
            f32::from_bits(self.levels.pub_rms.load(Ordering::Relaxed)),
        ))
    }

    /// Fold the window into the published reading. Called once per writer tick. A window
    /// with no samples (the callback was late) keeps the previous reading while the
    /// microphone still counts as present.
    fn publish(&self, peak: f32, rms: f32, n: u64) {
        let present = self.mic_present();
        if n > 0 {
            self.levels.pub_rms.store(rms.to_bits(), Ordering::Relaxed);
            self.levels.pub_peak.store(peak.to_bits(), Ordering::Relaxed);
        }
        self.levels.pub_present.store(present, Ordering::Relaxed);
    }

    fn snapshot(&self) -> (f32, f32, u32, f32, u64) {
        let peak = f32::from_bits(self.levels.in_peak.swap(0, Ordering::Relaxed));
        let acc = self.levels.in_acc.swap(0, Ordering::Relaxed);
        let n = acc & 0xffff_ffff;
        let sq = f32::from_bits((acc >> 32) as u32);
        let rms = if n > 0 {
            let r = ((sq as f64 / n as f64) as f32).sqrt();
            r
        } else {
            // No samples this window (no source is running): silence.
            0.0
        };
        let clips = self.levels.clips.load(Ordering::Relaxed);
        let out = f32::from_bits(self.levels.out_peak.swap(0, Ordering::Relaxed));
        (peak, rms, clips, out, n)
    }
}

// ---- the levels file

pub const LEVELS_MAGIC: &[u8; 4] = b"LVL1";
pub const LEVELS_LEN: usize = 32;
/// Bit 0 of the flags word at byte 24: a microphone stream is delivering samples. The
/// reader must treat the peak and RMS as absent, not zero, when it is clear.
pub const LEVELS_MIC_PRESENT: u32 = 1;
/// The levels writer's period: one window (about 50 ms, 20 readings a second).
pub const LEVELS_PERIOD_MS: u64 = 50;

/// One reading of the levels file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LevelsReading {
    /// Increments on every write: unchanged for a while means the writer is gone.
    pub seq: u32,
    pub peak: f32,
    pub rms: f32,
    pub clips: u32,
    pub out_peak: f32,
    /// A microphone stream is delivering samples; when false `peak` and `rms` mean nothing.
    pub mic_present: bool,
}

pub fn read_levels(path: &Path) -> Option<LevelsReading> {
    let f = std::fs::File::open(path).ok()?;
    let mut b = [0u8; LEVELS_LEN];
    prim_sys::fs::read_exact_at(&f, &mut b, 0).ok()?;
    if &b[0..4] != LEVELS_MAGIC {
        return None;
    }
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f = |i: usize| f32::from_bits(u(i));
    Some(LevelsReading {
        seq: u(4),
        peak: f(8),
        rms: f(12),
        clips: u(16),
        out_peak: f(20),
        mic_present: u(24) & LEVELS_MIC_PRESENT != 0,
    })
}

/// Rewrites the levels file 20 times a second (one ~50 ms window each), publishes the same
/// reading for reports, and re-reads gain, volume, agc and denoise from the settings file twice a second (only the keys that were edited, see `SettingsWatch`).
/// Ends when `stop` is set.
pub fn spawn_levels_writer(
    audio: Arc<Audio>,
    path: Option<PathBuf>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    spawn_levels_writer_at(audio, path, Settings::path(), stop)
}

/// As `spawn_levels_writer`, watching the settings file at `settings_path`.
pub fn spawn_levels_writer_at(
    audio: Arc<Audio>,
    path: Option<PathBuf>,
    settings_path: PathBuf,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("voice-levels".into())
        .spawn(move || {
            let file = path.as_ref().and_then(|p| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(p)
                    .ok()
            });
            let mut seq = 0u32;
            let mut tick = 0u32;
            let mut watch = SettingsWatch::new(settings_path);
            while !stop.load(Ordering::Relaxed) {
                let (peak, rms, clips, out, n) = audio.snapshot();
                audio.publish(peak, rms, n);
                if let Some(f) = &file {
                    // The published reading carries a late window over; with no microphone it is zeros and the flag says so.
                    let (peak, rms) = match audio.mic_level_linear() {
                        Some(v) => v,
                        None => (0.0, 0.0),
                    };
                    let mut b = [0u8; LEVELS_LEN];
                    b[0..4].copy_from_slice(LEVELS_MAGIC);
                    seq = seq.wrapping_add(1);
                    b[4..8].copy_from_slice(&seq.to_le_bytes());
                    b[8..12].copy_from_slice(&peak.to_bits().to_le_bytes());
                    b[12..16].copy_from_slice(&rms.to_bits().to_le_bytes());
                    b[16..20].copy_from_slice(&clips.to_le_bytes());
                    b[20..24].copy_from_slice(&out.to_bits().to_le_bytes());
                    let flags = if audio.levels.pub_present.load(Ordering::Relaxed) { LEVELS_MIC_PRESENT } else { 0 };
                    b[24..28].copy_from_slice(&flags.to_le_bytes());
                    let _ = prim_sys::fs::write_all_at(&f, &b, 0);
                }
                tick += 1;
                if tick % 10 == 0 {
                    watch.poll(&audio);
                }
                std::thread::sleep(Duration::from_millis(LEVELS_PERIOD_MS));
            }
        })
        .expect("spawn levels writer")
}

/// The keys the running voice process re-reads from the settings file.
const WATCHED: [&str; 4] = ["gain_db", "agc", "denoise", "volume"];

/// Watches the settings file for edits made while voice runs.
///
/// Precedence: a command-line flag (`--gain-db`, `--no-agc`, `--denoise`, `--volume`) wins over the file's value at start;
/// with no flag the file's value applies at start; after that an edit of a key (its value or its presence in the file
/// changed since the last look) wins from then on. A key the edit leaves alone keeps what it has, so the first look at
/// a file that already existed at start changes nothing, and a device choice saved by `persist` does not undo a flag.
struct SettingsWatch {
    path: PathBuf,
    mtime: Option<std::time::SystemTime>,
    seen: [Option<Value>; 4],
}

impl SettingsWatch {
    /// The file as it is now is the baseline.
    fn new(path: PathBuf) -> SettingsWatch {
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let seen = Self::raw(&path).unwrap_or_default();
        SettingsWatch { path, mtime, seen }
    }

    /// The watched keys as the file has them; `None` when the file cannot be read or parsed (half written: look again).
    fn raw(path: &Path) -> Option<[Option<Value>; 4]> {
        let v = serde_json::from_str::<Value>(&std::fs::read_to_string(path).ok()?).ok()?;
        Some(WATCHED.map(|k| v.get(k).cloned()))
    }

    fn poll(&mut self, audio: &Audio) {
        let m = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if m == self.mtime {
            return;
        }
        if m.is_none() {
            self.mtime = m;
            return;
        }
        let Some(now) = Self::raw(&self.path) else { return };
        self.mtime = m;
        let s = Settings::load_from(&self.path);
        if now[0] != self.seen[0] {
            audio.set_gain_db(s.gain_db);
        }
        if now[1] != self.seen[1] {
            audio.set_agc(s.agc);
        }
        if now[2] != self.seen[2] {
            audio.set_denoise(s.denoise);
        }
        if now[3] != self.seen[3] {
            audio.set_volume(s.volume);
        }
        self.seen = now;
    }
}

/// Build the shared audio state from the saved settings and the command line.
pub fn from_flags(f: &dyn Flags) -> Result<Arc<Audio>> {
    from_flags_at(f, Settings::path())
}

/// As `from_flags`, with the settings file at `path`.
pub fn from_flags_at(f: &dyn Flags, path: PathBuf) -> Result<Arc<Audio>> {
    let mut s = Settings::load_from(&path);
    if let Some(v) = f.value("input-device") {
        s.input = Some(DeviceRef { id: v.to_string(), name: v.to_string() });
    }
    if let Some(v) = f.value("output-device") {
        s.output = Some(DeviceRef { id: v.to_string(), name: v.to_string() });
    }
    if let Some(v) = f.value("gain-db") {
        s.gain_db = v.parse().with_context(|| format!("--gain-db {v:?}"))?;
    }
    if f.has("no-agc") {
        s.agc = false;
    }
    if f.has("denoise") {
        s.denoise = true;
    }
    if let Some(v) = f.value("volume") {
        s.volume = v.parse().with_context(|| format!("--volume {v:?}"))?;
    }
    Ok(Arc::new(Audio::stored(&s, path)))
}

// ---- devices (cpal)

#[cfg(feature = "device")]
pub mod dev {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait};

    fn info(d: &cpal::Device) -> Option<DeviceRef> {
        Some(DeviceRef {
            id: d.id().ok()?.to_string(),
            name: d.description().ok()?.name().to_string(),
        })
    }

    pub struct Listing {
        pub inputs: Vec<DeviceRef>,
        pub outputs: Vec<DeviceRef>,
        pub default_input: Option<DeviceRef>,
        pub default_output: Option<DeviceRef>,
    }

    /// The ALSA backend lists dozens of plugin pseudo-devices (rate converters, upmixers,
    /// raw hw: nodes). Keep the ones a person would pick: the sound server entries and the
    /// per-card `sysdefault`. Other backends are listed as they come.
    fn tidy(v: Vec<DeviceRef>) -> Vec<DeviceRef> {
        if !v.iter().any(|d| d.id.starts_with("alsa:")) {
            return v;
        }
        v.into_iter()
            .filter(|d| matches!(d.id.as_str(), "alsa:default" | "alsa:pipewire" | "alsa:pulse") || d.id.starts_with("alsa:sysdefault:"))
            .collect()
    }

    /// The audio host. With a PulseAudio-protocol socket present (PulseAudio itself, or PipeWire's
    /// pipewire-pulse, which is what every PipeWire desktop runs) it is cpal's pure-Rust PulseAudio
    /// client: no ALSA plugin and no sound-server library has to exist on the machine, which the
    /// bundle's own libasound could not rely on (it cannot load the system's `pcm.!default`
    /// pipewire plugin). Otherwise ALSA. `PRIM_AUDIO_HOST=alsa|pulse` forces one.
    /// A forced host is strict: if it cannot start, that is the error (no quiet fall back to
    /// the automatic choice), and an unknown name is an error too.
    ///
    /// There is one host for the whole process, made on first use and reused by every listing,
    /// default lookup and pick. A PulseAudio host is one connection to the server, and cpal's
    /// client never closes it when the host is dropped: its reader thread sleeps in `poll` and
    /// only ends when a server reply happens to arrive after the last handle went away. A host per
    /// call therefore leaked a connection now and then (the 2 s device relist: about one in a
    /// hundred), until the server refused every client. The connection ends with the process.
    pub fn host() -> Result<Arc<cpal::Host>> {
        let want = std::env::var("PRIM_AUDIO_HOST").ok();
        HOST.lock().unwrap_or_else(|e| e.into_inner()).get(&want, &make_host)
    }

    fn make_host(want: &Option<String>) -> Result<cpal::Host> {
        Ok(match host_choice(want.as_deref())? {
            Some((name, id)) => cpal::host_from_id(id)
                .map_err(|e| anyhow::anyhow!("PRIM_AUDIO_HOST={name}: that audio host cannot start: {e}"))?,
            None => cpal::default_host(),
        })
    }

    static HOST: Mutex<Cache<cpal::Host>> = Mutex::new(Cache::new());

    /// How soon after a rebuild the next one may happen, first and at most.
    const REBUILD_FIRST: Duration = Duration::from_secs(30);
    const REBUILD_MAX: Duration = Duration::from_secs(300);

    /// The shared host, and the policy for replacing it. Replacing a host whose connection is
    /// still alive leaks that connection (see `host`), so a listing that keeps failing against a
    /// server that still accepts connections must not rebuild every time it runs: the first
    /// rebuild is at once, the next no sooner than 30 s later, then the wait doubles up to 5
    /// minutes; a listing that works resets it. Between rebuilds the failure is returned as it is.
    pub(crate) struct Cache<H> {
        slot: Option<(Option<String>, Arc<H>)>,
        next_rebuild: Option<Instant>,
        wait: Duration,
    }

    impl<H> Cache<H> {
        pub(crate) const fn new() -> Self {
            Cache { slot: None, next_rebuild: None, wait: Duration::ZERO }
        }

        pub(crate) fn get(&mut self, key: &Option<String>, make: &dyn Fn(&Option<String>) -> Result<H>) -> Result<Arc<H>> {
            if let Some((k, h)) = &self.slot {
                if k == key {
                    return Ok(h.clone());
                }
            }
            let h = Arc::new(make(key)?);
            self.slot = Some((key.clone(), h.clone()));
            Ok(h)
        }

        /// A listing failed on `dead`: may it be replaced now? If so it is forgotten.
        fn may_rebuild(&mut self, dead: &Arc<H>, now: Instant) -> bool {
            if !self.slot.as_ref().is_some_and(|(_, h)| Arc::ptr_eq(h, dead)) {
                // Someone else already replaced it: use theirs.
                return true;
            }
            if self.next_rebuild.is_some_and(|t| now < t) {
                return false;
            }
            self.wait = if self.wait.is_zero() { REBUILD_FIRST } else { (self.wait * 2).min(REBUILD_MAX) };
            self.next_rebuild = Some(now + self.wait);
            self.slot = None;
            true
        }

        fn listed(&mut self) {
            self.next_rebuild = None;
            self.wait = Duration::ZERO;
        }
    }

    /// Run `f` on the shared host. If the host could not list devices (its connection died with
    /// the sound server), connect afresh, if the policy allows, and run it once more.
    pub(crate) fn with_cache<H, T>(
        cache: &Mutex<Cache<H>>,
        key: &Option<String>,
        make: &dyn Fn(&Option<String>) -> Result<H>,
        now: Instant,
        f: impl Fn(&H) -> (Result<T>, bool),
    ) -> Result<T> {
        let host = cache.lock().unwrap_or_else(|e| e.into_inner()).get(key, make)?;
        let (v, failed) = f(&host);
        if !failed {
            cache.lock().unwrap_or_else(|e| e.into_inner()).listed();
            return v;
        }
        let rebuild = cache.lock().unwrap_or_else(|e| e.into_inner()).may_rebuild(&host, now);
        if !rebuild {
            return v;
        }
        drop(host);
        let fresh = cache.lock().unwrap_or_else(|e| e.into_inner()).get(key, make)?;
        let (v, failed) = f(&fresh);
        if !failed {
            cache.lock().unwrap_or_else(|e| e.into_inner()).listed();
        }
        v
    }

    /// The devices of one direction, and whether the host failed to list them.
    fn devices_of(host: &cpal::Host, input: bool) -> (Vec<cpal::Device>, bool) {
        let r = if input { host.input_devices().map(|i| i.collect()) } else { host.output_devices().map(|i| i.collect()) };
        match r {
            Ok(v) => (v, false),
            Err(_) => (Vec::new(), true),
        }
    }

    /// What `PRIM_AUDIO_HOST` asks for: nothing (automatic), a host, or an error for a name
    /// this build does not know.
    pub(crate) fn host_choice(value: Option<&str>) -> Result<Option<(&'static str, cpal::HostId)>> {
        Ok(match value {
            None | Some("") | Some("auto") => None,
            #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "netbsd"))]
            Some("alsa") => Some(("alsa", cpal::HostId::Alsa)),
            #[cfg(target_os = "linux")]
            Some("pulse") => Some(("pulse", cpal::HostId::PulseAudio)),
            Some(other) => bail!("PRIM_AUDIO_HOST={other:?} is not an audio host this build has (alsa and pulse on Linux, or auto)"),
        })
    }

    /// Stream buffering for `device`. The PulseAudio protocol's default is a buffer of about two
    /// seconds, far too deep for voice: ask for 40 ms periods on output and 20 ms fragments on
    /// input. ALSA keeps its own default.
    pub fn buffer_size(device: &cpal::Device, rate: u32, output: bool) -> cpal::BufferSize {
        match device.id() {
            #[cfg(target_os = "linux")]
            Ok(id) if id.host() == cpal::HostId::PulseAudio => {
                cpal::BufferSize::Fixed(if output { rate / 25 } else { rate / 50 })
            }
            _ => {
                let _ = (rate, output);
                cpal::BufferSize::Default
            }
        }
    }

    fn with_host<T>(f: impl Fn(&cpal::Host) -> (Result<T>, bool)) -> Result<T> {
        let want = std::env::var("PRIM_AUDIO_HOST").ok();
        with_cache(&HOST, &want, &make_host, Instant::now(), f)
    }

    /// Enumerates without opening any stream (no microphone is touched).
    pub fn list() -> Result<Listing> {
        with_host(|host| {
            let (inputs, e1) = devices_of(host, true);
            let (outputs, e2) = devices_of(host, false);
            let l = Listing {
                inputs: super::selectable(tidy(inputs.iter().filter_map(info).collect())),
                outputs: super::selectable(tidy(outputs.iter().filter_map(info).collect())),
                default_input: host.default_input_device().and_then(|d| info(&d)),
                default_output: host.default_output_device().and_then(|d| info(&d)),
            };
            (Ok(l), e1 || e2)
        })
    }

    /// The device to open, and whether a saved choice was missing (so the default is used).
    pub fn pick(input: bool, want: &Option<DeviceRef>) -> Result<(cpal::Device, Option<String>)> {
        with_host(|host| {
            let (devices, failed) = devices_of(host, input);
            let avail: Vec<DeviceRef> = devices.iter().filter_map(info).collect();
            let default = || {
                if input { host.default_input_device() } else { host.default_output_device() }
                    .context(if input { "no default input device" } else { "no default output device" })
            };
            let picked = (|| {
                Ok(match resolve(want, &avail) {
                    Resolved::Default => (default()?, None),
                    Resolved::Named(i) => {
                        let id = &avail[i].id;
                        let d = devices
                            .into_iter()
                            .find(|d| d.id().ok().map(|x| x.to_string()).as_ref() == Some(id))
                            .context("device vanished")?;
                        (d, None)
                    }
                    Resolved::Missing(name) => (default()?, Some(name)),
                })
            })();
            (picked, failed)
        })
    }
}

/// `prim voice devices [--json]`
pub fn run_devices(_f: &dyn Flags) -> Result<()> {
    #[cfg(feature = "device")]
    {
        let l = dev::list()?;
        let j = |d: &DeviceRef| json!({"id": d.id, "name": d.name});
        let v = json!({
            "inputs": l.inputs.iter().map(j).collect::<Vec<_>>(),
            "outputs": l.outputs.iter().map(j).collect::<Vec<_>>(),
            "default_input": l.default_input.as_ref().map(j),
            "default_output": l.default_output.as_ref().map(j),
        });
        println!("{v}");
        Ok(())
    }
    #[cfg(not(feature = "device"))]
    bail!("this build has no audio devices (feature `device` is off)")
}

// ---- sources and sinks shared by `meter` and `test`

/// Mono samples from the chosen source into `ring`, with `audio.condition_input` applied.
/// Returns the source rate. The stream (if any) lives in the returned guard.
pub struct Source {
    pub rate: u32,
    _guard: Box<dyn std::any::Any>,
    stop: Arc<AtomicBool>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

pub fn open_source(f: &dyn Flags, audio: &Arc<Audio>, ring: &Arc<Ring>) -> Result<Source> {
    use crate::capture;
    use crate::config::CaptureSpec;
    let spec = f.value("capture").unwrap_or("device");
    let stop = Arc::new(AtomicBool::new(false));
    if spec == "device" {
        #[cfg(feature = "device")]
        {
            let (guard, rate) = open_cpal_input(audio, ring)?;
            return Ok(Source { rate, _guard: Box::new(guard), stop });
        }
        #[cfg(not(feature = "device"))]
        bail!("this build has no audio devices (feature `device` is off)");
    }
    let cs = crate::config::parse_capture(spec)?;
    let mut gen = capture::generator(&cs, 1)?.with_context(|| format!("--capture {spec}: not a source"))?;
    if matches!(cs, CaptureSpec::None) {
        bail!("--capture none has nothing to record");
    }
    let rate = gen.rate();
    let (a, r, st) = (audio.clone(), ring.clone(), stop.clone());
    let h = std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut produced = 0u64;
        let mut buf = vec![0f32; 4096];
        while !st.load(Ordering::Relaxed) {
            let due = (t0.elapsed().as_secs_f64() * rate as f64) as u64;
            while produced < due {
                let n = ((due - produced) as usize).min(buf.len());
                gen.fill(&mut buf[..n]);
                a.condition_input(&mut buf[..n]);
                r.push(&buf[..n]);
                produced += n as u64;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    Ok(Source { rate, _guard: Box::new(h), stop })
}

#[cfg(feature = "device")]
fn open_cpal_input(audio: &Arc<Audio>, ring: &Arc<Ring>) -> Result<(cpal::Stream, u32)> {
    use cpal::traits::{DeviceTrait, StreamTrait};
    use cpal::SampleFormat;
    let (device, missing) = dev::pick(true, &audio.input())?;
    if let Some(n) = missing {
        eprintln!("prim voice: saved microphone {n:?} is not connected; using the system default");
    }
    let sc = device.default_input_config().context("input config")?;
    let (fmt, channels, rate) = (sc.sample_format(), sc.channels() as usize, sc.sample_rate());
    let mut cfg: cpal::StreamConfig = sc.into();
    cfg.buffer_size = dev::buffer_size(&device, rate, false);
    fn build<T>(d: &cpal::Device, cfg: cpal::StreamConfig, ch: usize, a: Arc<Audio>, r: Arc<Ring>) -> Result<cpal::Stream, cpal::Error>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        d.build_input_stream(
            cfg,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mut mono = [0f32; 1024];
                for chunk in data.chunks(ch * mono.len()) {
                    let frames = chunk.len() / ch;
                    for (i, f) in chunk.chunks(ch).take(frames).enumerate() {
                        mono[i] = f.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / ch as f32;
                    }
                    a.condition_input(&mut mono[..frames]);
                    r.push(&mono[..frames]);
                }
            },
            |_e| {},
            None,
        )
    }
    let (a, r) = (audio.clone(), ring.clone());
    let stream = match crate::device::client_format(fmt) {
        SampleFormat::F32 => build::<f32>(&device, cfg, channels, a, r),
        SampleFormat::I16 => build::<i16>(&device, cfg, channels, a, r),
        SampleFormat::I32 => build::<i32>(&device, cfg, channels, a, r),
        SampleFormat::U16 => build::<u16>(&device, cfg, channels, a, r),
        other => bail!("input sample format {other} is not supported"),
    }
    .context("opening the input stream")?;
    stream.play().context("starting the input stream")?;
    Ok((stream, rate))
}

/// Where the loopback test plays back: the selected speakers, or a test sink.
pub enum Playback {
    Wav(hound::WavWriter<std::io::BufWriter<std::fs::File>>),
    Null,
    #[cfg(feature = "device")]
    Device(Arc<Ring>, cpal::Stream),
}

impl Playback {
    pub fn open(f: &dyn Flags, audio: &Arc<Audio>) -> Result<Playback> {
        let spec = f.value("output").unwrap_or("device");
        Ok(match spec {
            "null" => Playback::Null,
            "device" => {
                #[cfg(feature = "device")]
                {
                    use cpal::traits::{DeviceTrait, StreamTrait};
                    let (device, missing) = dev::pick(false, &audio.output())?;
                    if let Some(n) = missing {
                        eprintln!("prim voice: saved speakers {n:?} are not connected; using the system default");
                    }
                    let ring = Ring::new(48_000 * 2);
                    let r = ring.clone();
                    let cfg = cpal::StreamConfig {
                        channels: 2,
                        sample_rate: crate::shared::SAMPLE_RATE,
                        buffer_size: dev::buffer_size(&device, crate::shared::SAMPLE_RATE, true),
                    };
                    let stream = device
                        .build_output_stream(
                            cfg,
                            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                                let got = r.pop(data);
                                data[got..].fill(0.0);
                            },
                            |_e| {},
                            None,
                        )
                        .context("opening the output stream (48 kHz stereo f32)")?;
                    stream.play().context("starting the output stream")?;
                    Playback::Device(ring, stream)
                }
                #[cfg(not(feature = "device"))]
                bail!("this build has no audio devices (feature `device` is off)")
            }
            p => {
                let path = p.strip_prefix("wav:").with_context(|| format!("--output {p:?}: expected device, wav:PATH or null"))?;
                Playback::Wav(hound::WavWriter::create(
                    path,
                    hound::WavSpec { channels: 2, sample_rate: 48_000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float },
                )?)
            }
        })
    }

    /// Mono 48 kHz in; stereo out through the output volume.
    pub fn write(&mut self, audio: &Audio, mono: &[f32]) {
        let mut st: Vec<f32> = mono.iter().flat_map(|s| [*s, *s]).collect();
        audio.condition_output(&mut st);
        match self {
            Playback::Null => {}
            Playback::Wav(w) => {
                for s in &st {
                    let _ = w.write_sample(*s);
                }
            }
            #[cfg(feature = "device")]
            Playback::Device(r, _) => {
                let mut off = 0;
                while off < st.len() {
                    off += r.push(&st[off..]);
                    if off < st.len() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        }
    }

    pub fn finish(self) {
        if let Playback::Wav(w) = self {
            let _ = w.finalize();
        }
    }
}

fn emit(v: Value) {
    use std::io::Write;
    println!("{v}");
    let _ = std::io::stdout().flush();
}

fn term() -> bool {
    crate::signals::TERM.load(Ordering::SeqCst)
}

/// `prim voice meter --levels PATH [--capture SRC]`: read the selected microphone through
/// the same gain stage as voice and publish its level, until stopped. No room, no lease.
pub fn run_meter(f: &dyn Flags) -> Result<()> {
    let audio = from_flags(f)?;
    let ring = Ring::new(48_000);
    let path = f.value("levels").map(PathBuf::from).context("meter needs --levels PATH")?;
    let src = open_source(f, &audio, &ring)?;
    let stop = Arc::new(AtomicBool::new(false));
    let _w = spawn_levels_writer(audio.clone(), Some(path), stop.clone());
    let duration = f.value("duration").map(|v| v.parse::<f64>()).transpose()?;
    let t0 = Instant::now();
    let mut sink = vec![0f32; 4096];
    emit(json!({"phase": "metering", "rate": src.rate}));
    while !term() && duration.is_none_or(|d| t0.elapsed().as_secs_f64() < d) {
        while ring.pop(&mut sink) > 0 {} // nobody needs the samples; keep the ring from filling
        std::thread::sleep(Duration::from_millis(20));
    }
    stop.store(true, Ordering::SeqCst);
    Ok(())
}

/// The record side of the test, then through the real send path (same Opus encoder, 16 kbps,
/// DTX), then the real receive path (PlayoutReceiver), to the selected speakers. Prints JSON lines
/// for the window: recording progress, playing, done (with sizes), or an error.
pub fn run_test(f: &dyn Flags) -> Result<()> {
    use voice_core::{PacketObservation, PlayoutReceiver, VoiceEncoder, VoiceEncoderConfig};
    let audio = from_flags(f)?;
    let secs: f64 = f.value("seconds").map(str::parse).transpose().context("--seconds")?.unwrap_or(5.0);
    let ring = Ring::new(48_000 * 2);
    let src = open_source(f, &audio, &ring)?;
    let stop = Arc::new(AtomicBool::new(false));
    let _w = spawn_levels_writer(audio.clone(), f.value("levels").map(PathBuf::from), stop.clone());

    // Record. Samples go through the encoder as they arrive, as in a live send.
    let rate = src.rate.max(8000);
    let mut enc = VoiceEncoder::new(VoiceEncoderConfig { input_sample_rate: rate, enable_dtx: !f.has("no-dtx"), ..Default::default() })
        .map_err(|e| anyhow::anyhow!("opus encoder: {e}"))?;
    let mut packets: Vec<(u64, voice_core::VoicePacket)> = vec![];
    let mut recorded = 0u64;
    let t0 = Instant::now();
    let mut tmp = vec![0f32; 4096];
    let mut last_emit = -1.0;
    while t0.elapsed().as_secs_f64() < secs && !term() {
        let n = ring.pop(&mut tmp);
        if n > 0 {
            enc.push_pcm(&tmp[..n]);
            recorded += n as u64;
            let at = (recorded * 1_000_000 / rate as u64).saturating_sub(20_000);
            for _ in 0..crate::send::poll_budget(n, rate) {
                match enc.poll_packet() {
                    Ok(Some(p)) => packets.push((at, p)),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
        let t = (t0.elapsed().as_secs_f64() * 10.0).floor() / 10.0;
        if t != last_emit {
            last_emit = t;
            emit(json!({"phase": "recording", "t": t, "of": secs}));
        }
    }
    if let Some(p) = enc.finish_talkspurt() {
        packets.push((recorded * 1_000_000 / rate as u64, p));
    }
    drop(src);
    if term() {
        return Ok(());
    }
    let sent_bytes: usize = packets.iter().map(|(_, p)| p.payload.len()).sum();
    if packets.iter().all(|(_, p)| p.payload.is_empty()) {
        emit(json!({"phase": "done", "packets": packets.len(), "bytes": 0, "silent": true}));
        return Ok(());
    }

    // Play back through the receive path in real time, as a friend's client would hear it.
    emit(json!({"phase": "playing", "of": secs}));
    let mut play = Playback::open(f, &audio)?;
    let mut rx = PlayoutReceiver::new().map_err(|e| anyhow::anyhow!("receiver: {e}"))?;
    let start = Instant::now();
    let mut next = 0usize;
    let mut frame = vec![0f32; 480]; // 10 ms at 48 kHz mono
    let mut frames = 0u64;
    let total_frames = ((secs + 0.6) * 100.0) as u64;
    while frames < total_frames && !term() {
        let due = start.elapsed().as_micros() as u64;
        while next < packets.len() && packets[next].0 <= due {
            let (_, p) = &packets[next];
            let t = crate::clock::mono_us();
            let _ = rx.push_packet(p.clone(), PacketObservation { daemon_arrival_us: t, local_us: t });
            next += 1;
        }
        rx.pull(&mut frame);
        play.write(&audio, &frame);
        frames += 1;
        let target = Duration::from_millis(frames * 10);
        if let Some(wait) = target.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
    }
    play.finish();
    stop.store(true, Ordering::SeqCst);
    emit(json!({"phase": "done", "packets": packets.len(), "bytes": sent_bytes}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, name: &str) -> DeviceRef {
        DeviceRef { id: id.into(), name: name.into() }
    }

    fn scratch(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("prim-audio-test-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn out_of_range_integers_are_clamped_before_they_narrow() {
        let dir = scratch("clamp");
        let p = dir.join("audio.json");
        std::fs::write(&p, r#"{"voice_cdb": 4294967296, "people": {"aa": 4294967296, "bb": -4294967296, "cc": 100}}"#).unwrap();
        let s = Settings::load_from(&p);
        assert_eq!(s.voice_cdb, crate::gains::MAX_CDB);
        assert_eq!(s.people["aa"], crate::gains::MAX_CDB);
        assert_eq!(s.people["bb"], crate::gains::SILENT);
        assert_eq!(s.people["cc"], 100);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_malformed_file_is_kept_as_bad_before_a_fresh_one_is_written() {
        let dir = scratch("bad");
        let p = dir.join("audio.json");
        let broken = r#"{"input": {"id": "pulseaudio:x", "name": "Headset""#;
        std::fs::write(&p, broken).unwrap();
        let a = Audio::stored(&Settings::default(), p.clone());
        a.gains.set_voice(-600);
        a.persist().unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("audio.json.bad")).unwrap(), broken, "the old bytes are kept");
        assert_eq!(Settings::load_from(&p).voice_cdb, -600, "and a fresh file holds the choice");
        assert!(a.file_notice().contains("audio.json.bad"), "one notice says so: {:?}", a.file_notice());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_leftover_temp_name_does_not_stop_a_save() {
        let dir = scratch("tmp");
        let p = dir.join("audio.json");
        std::fs::create_dir(dir.join("audio.json.tmp")).unwrap(); // whatever sits on the old fixed name
        let a = Audio::stored(&Settings::default(), p.clone());
        a.gains.set_voice(-300);
        a.persist().expect("each write has a temp name of its own");
        assert_eq!(Settings::load_from(&p).voice_cdb, -300);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_boosted_mix_never_leaves_the_output_above_full_scale() {
        // Output volume at its top, a voice mix already limited, and a loopback added on top.
        let a = Audio::new(&Settings { volume: 2.0, ..Default::default() });
        let mut buf: Vec<f32> = (0..=100).map(|i| i as f32 / 100.0).collect();
        a.condition_output(&mut buf);
        assert!(buf.iter().all(|s| s.abs() <= 1.0), "peak {}", buf.iter().fold(0f32, |m, s| m.max(s.abs())));
        assert!(buf[60..].windows(2).all(|w| w[1] > w[0]), "still rising at the top: a limiter bends, a clamp goes flat");
        let a = Audio::new(&Settings::default());
        let mut sum = [0.95f32 + 0.4, -(0.95 + 0.4), 0.3];
        a.condition_output(&mut sum);
        assert!(sum.iter().all(|s| s.abs() <= 1.0), "voice plus loopback: {sum:?}");
        assert_eq!(sum[2], 0.3, "quiet samples are untouched");
    }

    #[test]
    fn ids_the_room_would_refuse_are_not_listed() {
        let max = room_core::rt::DEVICE_ID_MAX;
        let long = d(&"x".repeat(max + 1), "Long");
        let edge = d(&"y".repeat(max), "Edge");
        let ids: Vec<String> = selectable(vec![d("a", "A"), long, edge.clone()]).into_iter().map(|x| x.id).collect();
        assert_eq!(ids, vec!["a".to_string(), edge.id]);
    }

    #[test]
    fn resolve_prefers_id_then_name_then_reports_missing() {
        let avail = vec![d("a", "Mic A"), d("b", "Mic B")];
        assert_eq!(resolve(&None, &avail), Resolved::Default);
        assert_eq!(resolve(&Some(d("b", "x")), &avail), Resolved::Named(1));
        assert_eq!(resolve(&Some(d("zz", "Mic A")), &avail), Resolved::Named(0));
        assert_eq!(resolve(&Some(d("zz", "Gone")), &avail), Resolved::Missing("Gone".into()));
    }

    #[test]
    fn a_name_that_matches_two_devices_counts_as_missing() {
        let avail = vec![d("alsa:x", "Headset"), d("pulseaudio:y", "Headset"), d("z", "Mic B")];
        assert_eq!(resolve(&Some(d("gone", "Headset")), &avail), Resolved::Missing("Headset".into()));
        assert_eq!(resolve(&Some(d("pulseaudio:y", "Headset")), &avail), Resolved::Named(1), "the id still decides");
    }

    #[cfg(feature = "device")]
    #[test]
    fn the_audio_host_override_is_strict() {
        use super::dev::host_choice;
        assert!(host_choice(None).unwrap().is_none());
        assert!(host_choice(Some("auto")).unwrap().is_none());
        assert!(host_choice(Some("wasapi-typo")).is_err(), "an unknown name is an error, not automatic");
        #[cfg(target_os = "linux")]
        {
            assert_eq!(host_choice(Some("alsa")).unwrap().unwrap().0, "alsa");
            assert_eq!(host_choice(Some("pulse")).unwrap().unwrap().0, "pulse");
        }
    }

    #[test]
    fn settings_round_trip_and_clamp() {
        let dir = tempdir();
        let p = dir.join("audio.json");
        let s = Settings { input: Some(d("i", "In")), output: None, gain_db: 6.5, agc: false, denoise: true, volume: 0.5, voice_cdb: -600, people: [("ab".to_string(), 300)].into() };
        s.save_to(&p).unwrap();
        assert_eq!(Settings::load_from(&p), s);
        std::fs::write(&p, r#"{"gain_db": 99, "volume": -3}"#).unwrap();
        let l = Settings::load_from(&p);
        assert_eq!((l.gain_db, l.volume), (GAIN_DB_RANGE.1, 0.0));
        assert_eq!(Settings::load_from(&dir.join("missing.json")), Settings::default());
    }

    #[test]
    fn the_agc_switch_defaults_on_and_is_read_from_the_file() {
        let dir = tempdir();
        let p = dir.join("audio.json");
        assert!(Settings::load_from(&p).agc, "no file: on");
        std::fs::write(&p, r#"{"gain_db": 1}"#).unwrap();
        assert!(Settings::load_from(&p).agc, "no key: on");
        std::fs::write(&p, r#"{"agc": false}"#).unwrap();
        let s = Settings::load_from(&p);
        assert!(!s.agc);
        let a = Audio::new(&s);
        assert!(!a.agc_enabled());
        a.set_agc(true);
        assert!(a.agc_enabled());
        assert!(!Settings::load_from(&p).denoise, "denoise defaults off");
        std::fs::write(&p, r#"{"denoise": true}"#).unwrap();
        let s = Settings::load_from(&p);
        assert!(s.denoise);
        let a = Audio::new(&s);
        assert!(a.denoise_enabled());
        a.set_denoise(false);
        assert!(!a.denoise_enabled());
    }

    struct TestFlags(Vec<(&'static str, Option<&'static str>)>);
    impl Flags for TestFlags {
        fn positional(&self) -> &[String] {
            &[]
        }
        fn has(&self, name: &str) -> bool {
            self.0.iter().any(|(n, _)| *n == name)
        }
        fn value(&self, name: &str) -> Option<&str> {
            self.0.iter().find(|(n, _)| *n == name).and_then(|(_, v)| *v)
        }
        fn values(&self, name: &str) -> Vec<&str> {
            self.value(name).into_iter().collect()
        }
    }

    fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out waiting for: {what}");
    }

    /// Command-line flags against a settings file that already exists: the flag holds until that key is edited.
    /// (The watcher used to reload every key on its first look at an existing file, about half a second in.)
    fn flags_vs_file(file_at_start: &str, flags: Vec<(&'static str, Option<&'static str>)>, edit: &str, check_start: impl Fn(&Audio), check_after_edit: impl Fn(&Audio)) {
        let dir = tempdir();
        let p = dir.join("audio.json");
        std::fs::write(&p, file_at_start).unwrap();
        let audio = from_flags_at(&TestFlags(flags), p.clone()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let w = spawn_levels_writer_at(audio.clone(), None, p.clone(), stop.clone());
        std::thread::sleep(Duration::from_millis(1400)); // the watcher looks at the file every 0.5 s
        check_start(&audio);
        // An edit after start applies live (the mtime may share a granule with the first write: set it forward).
        std::fs::write(&p, edit).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
        drop(f);
        wait_for("the edit to apply", || {
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_after_edit(&audio))).is_ok();
            ok
        });
        stop.store(true, Ordering::Relaxed);
        w.join().unwrap();
    }

    #[test]
    fn flags_hold_against_an_existing_empty_settings_file_until_it_is_edited() {
        flags_vs_file(
            "{}",
            vec![("no-agc", None), ("denoise", None), ("gain-db", Some("6")), ("volume", Some("0.5"))],
            r#"{"agc": true, "denoise": false, "gain_db": -3, "volume": 1.5}"#,
            |a| {
                assert!(!a.agc_enabled(), "--no-agc lost to the file");
                assert!(a.denoise_enabled(), "--denoise lost to the file");
                assert!((f32::from_bits(a.gain.load(Ordering::Relaxed)) - db_to_linear(6.0)).abs() < 1e-6, "--gain-db lost to the file");
                assert_eq!(f32::from_bits(a.volume.load(Ordering::Relaxed)), 0.5, "--volume lost to the file");
            },
            |a| {
                assert!(a.agc_enabled() && !a.denoise_enabled());
                assert!((f32::from_bits(a.gain.load(Ordering::Relaxed)) - db_to_linear(-3.0)).abs() < 1e-6);
                assert_eq!(f32::from_bits(a.volume.load(Ordering::Relaxed)), 1.5);
            },
        );
    }

    #[test]
    fn a_flag_beats_the_files_value_at_start_and_a_key_the_edit_leaves_alone_keeps_the_flag() {
        // The file sets other keys (and agc on); --no-agc wins at start. Editing only the volume leaves agc as the flag set it;
        // editing agc itself wins from then on. With no flag, the file's value applies.
        flags_vs_file(
            r#"{"agc": true, "gain_db": 2, "volume": 0.8}"#,
            vec![("no-agc", None)],
            r#"{"agc": true, "gain_db": 2, "volume": 0.3}"#,
            |a| {
                assert!(!a.agc_enabled(), "the flag wins over the file's value at start");
                assert!((f32::from_bits(a.gain.load(Ordering::Relaxed)) - db_to_linear(2.0)).abs() < 1e-6, "no flag: the file's value");
                assert_eq!(f32::from_bits(a.volume.load(Ordering::Relaxed)), 0.8);
            },
            |a| {
                assert_eq!(f32::from_bits(a.volume.load(Ordering::Relaxed)), 0.3);
                assert!(!a.agc_enabled(), "a key that was not edited keeps the flag's value");
            },
        );
        flags_vs_file(
            r#"{"agc": true}"#,
            vec![("no-agc", None)],
            r#"{"agc": false, "denoise": true}"#,
            |a| assert!(!a.agc_enabled()),
            |a| {
                assert!(a.denoise_enabled(), "an edited key applies");
                assert!(!a.agc_enabled());
            },
        );
        flags_vs_file(
            r#"{"agc": false}"#,
            vec![("no-agc", None)],
            r#"{"agc": true}"#,
            |a| assert!(!a.agc_enabled()),
            |a| assert!(a.agc_enabled(), "editing the key the flag set wins from then on"),
        );
    }

    #[test]
    fn gain_applies_before_the_meter_and_clips_are_counted() {
        let a = Audio::new(&Settings { gain_db: 6.0, ..Default::default() });
        let mut b = vec![0.25f32; 480];
        a.condition_input(&mut b);
        assert!((b[0] - 0.25 * db_to_linear(6.0)).abs() < 1e-6);
        let (peak, rms, clips, _, _) = a.snapshot();
        assert!((peak - b[0]).abs() < 1e-6, "meter sees the amplified signal");
        assert!((rms - b[0]).abs() < 1e-5);
        assert_eq!(clips, 0);
        let mut hot = vec![0.9f32; 10];
        a.condition_input(&mut hot);
        assert_eq!(a.snapshot().2, 10, "clipping counted");
    }

    #[test]
    fn the_window_rms_pairs_energy_and_count_across_callbacks() {
        // Uneven blocks and concurrent readers: every reading of a steady tone is its RMS.
        let a = std::sync::Arc::new(Audio::new(&Settings::default()));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let w = {
            let (a, stop) = (a.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut i = 0usize;
                while !stop.load(Ordering::Relaxed) {
                    let n = 100 + (i % 7) * 37;
                    let mut b: Vec<f32> = (0..n).map(|k| 0.5 * ((k + i) as f32 * 0.3).sin()).collect();
                    a.condition_input(&mut b);
                    i += 1;
                }
            })
        };
        let mut worst = 0f32;
        let mut seen = 0;
        for _ in 0..4000 {
            let (_, rms, _, _, n) = a.snapshot();
            if n > 300 {
                worst = worst.max((rms - 0.5 / 2f32.sqrt()).abs());
                seen += 1;
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        stop.store(true, Ordering::Relaxed);
        w.join().unwrap();
        assert!(seen > 100, "readings with samples: {seen}");
        assert!(worst < 0.04, "worst deviation from the tone's RMS: {worst}");
    }

    fn tempdir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("prim-audio-test-{}-{}", std::process::id(), crate::clock::mono_us()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A listing that keeps failing on a connected server must not make a host (a connection that is
    /// never closed) every time the 2 s relist runs.
    #[cfg(feature = "device")]
    #[test]
    fn a_listing_that_keeps_failing_does_not_make_a_host_each_time() {
        use super::dev::{with_cache, Cache};
        use std::cell::Cell;
        let cache = Mutex::new(Cache::<u32>::new());
        let made = Cell::new(0u32);
        let make = |_: &Option<String>| {
            made.set(made.get() + 1);
            Ok(made.get())
        };
        let key = None;
        let t0 = Instant::now();
        let failing = |_: &u32| (Err::<(), _>(anyhow::anyhow!("introspection failed")), true);
        // A relist every 2 s for 25 s: the host and one rebuild, no more.
        for i in 0..13 {
            let _ = with_cache(&cache, &key, &make, t0 + Duration::from_secs(2 * i), failing);
        }
        assert_eq!(made.get(), 2, "hosts made in 25 s of failing relists");
        // Past 30 s one more; the wait then doubles, so the next is not before 60 s after that.
        let _ = with_cache(&cache, &key, &make, t0 + Duration::from_secs(31), failing);
        assert_eq!(made.get(), 3);
        for i in 0..20 {
            let _ = with_cache(&cache, &key, &make, t0 + Duration::from_secs(33 + 2 * i), failing);
        }
        assert_eq!(made.get(), 3, "no rebuild within the doubled wait");
        let _ = with_cache(&cache, &key, &make, t0 + Duration::from_secs(95), failing);
        assert_eq!(made.get(), 4);
        // Hours of failing relists: bounded by the 5 minute cap.
        for i in 0..1800 {
            let _ = with_cache(&cache, &key, &make, t0 + Duration::from_secs(100 + 2 * i), failing);
        }
        assert!(made.get() <= 4 + 3600 / 300 + 1, "hosts made in an hour of failing relists: {}", made.get());
        // A listing that works resets the wait: the next failure rebuilds at once.
        let ok = |_: &u32| (Ok::<(), anyhow::Error>(()), false);
        let t1 = t0 + Duration::from_secs(4000);
        with_cache(&cache, &key, &make, t1, ok).unwrap();
        let before = made.get();
        let _ = with_cache(&cache, &key, &make, t1 + Duration::from_secs(2), failing);
        assert_eq!(made.get(), before + 1);
    }
}
