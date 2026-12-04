//! Inputs: what the owners report, what the panel remembers, what the user did, what it asks for.
//!
//! The report types mirror the real ones field for field (see `tests/drift.rs`): `VoiceState`
//! is `prim_client::session::VoiceState`, which the session builds from voice's own answer.
//! `MicLevel` and `MicTest` are the assumed shape of the meter and loopback backend (branch
//! `claude/voice-meter`); adjust them here only.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `prim_client::session::VoiceState`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct VoiceState {
    pub running: bool,
    pub wanted: bool,
    /// The microphone is live, as voice reports it.
    pub mic: bool,
    pub deaf: bool,
    /// "off", "running", "restarting", "busy" or "failed".
    pub state: String,
    pub detail: String,
    pub pid: Option<u32>,
    pub starts: u32,
    pub audio_open: bool,
    pub audio_error: String,
}

/// About 20 Hz while the capture stream is open.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct MicLevel {
    pub rms_db: f64,
    pub peak_db: f64,
}

/// The loopback test: record a few seconds, play them back through the system output.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MicTest {
    #[default]
    Idle,
    Recording { elapsed_ms: u32, total_ms: u32 },
    Playing { elapsed_ms: u32, total_ms: u32 },
    Failed { reason: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Devices {
    pub inputs: Vec<Device>,
    pub outputs: Vec<Device>,
    /// The selected ones (None: the system default).
    pub input: Option<String>,
    pub output: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub speaking: bool,
}

/// Everything the owners last said, with when. `now_ms` is the host's monotonic clock.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Reports {
    pub now_ms: u64,
    /// None: the session never answered (or is gone).
    pub voice: Option<VoiceState>,
    pub voice_at_ms: Option<u64>,
    pub mic_level: Option<MicLevel>,
    pub mic_level_at_ms: Option<u64>,
    pub mic_test: MicTest,
    pub devices: Devices,
    pub people: Vec<Person>,
}

/// Which request-and-confirm control. Volumes are not here: they are local settings.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Mic,
    Deaf,
    Input,
    Output,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum Want {
    Bool(bool),
    Device(String),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InFlight {
    pub seq: u64,
    pub want: Want,
    pub sent_ms: u64,
}

/// One control's request state: at most one in flight, and the latest wish behind it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Slot {
    pub in_flight: Option<InFlight>,
    pub queued: Option<Want>,
}

impl Slot {
    pub fn pending(&self) -> bool {
        self.in_flight.is_some() || self.queued.is_some()
    }
    /// What the person last asked for.
    pub fn target(&self) -> Option<&Want> {
        self.queued.as_ref().or(self.in_flight.as_ref().map(|f| &f.want))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Transient {
    pub text: String,
    pub until_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PersonVol {
    /// Percent, 0..200.
    pub vol: f64,
    /// The volume to come back to when un-muted.
    pub premute: Option<f64>,
}

/// Local settings, kept by the host between sessions.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub film: f64,
    pub voice: f64,
    pub people: BTreeMap<String, PersonVol>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { film: 100.0, voice: 100.0, people: BTreeMap::new() }
    }
}

/// Local UI state: requests in flight, what to say once, volumes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct UiState {
    pub seq: u64,
    pub slots: BTreeMap<Control, Slot>,
    pub notice: Option<Transient>,
    pub settings: Settings,
}

impl UiState {
    pub fn slot(&self, c: Control) -> Slot {
        self.slots.get(&c).cloned().unwrap_or_default()
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Confirmed,
    Refused,
}

/// What the renderer or the host tells the panel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    Activate { id: String },
    SetValue { id: String, value: f64 },
    Select { id: String, option: String },
    /// The owner answered request `seq` (stale answers are dropped).
    Reply { control: Control, seq: u64, outcome: Outcome, reason: Option<String> },
    Tick { now_ms: u64 },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TestAction {
    Start,
    Cancel,
}

/// What the panel asks its owners to do.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Intent {
    SetMic { seq: u64, on: bool },
    SetDeaf { seq: u64, on: bool },
    SetInput { seq: u64, id: String },
    SetOutput { seq: u64, id: String },
    MicTest { action: TestAction },
    SetFilmVolume { percent: f64 },
    SetVoiceVolume { percent: f64 },
    SetPersonVolume { id: String, percent: f64 },
}
