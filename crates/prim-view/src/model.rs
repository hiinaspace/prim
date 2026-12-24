//! Inputs: what the owners report, what the panel remembers, what the user did, what it asks for.
//!
//! The report types mirror the real ones field for field (see `tests/drift.rs`): `VoiceState`
//! is `prim_client::session::VoiceState`, which the session builds from voice's own answer.
//! `MicLevel` and `Loopback` mirror `prim_client::wire` (the voice meter backend), and
//! `VoiceState::phase` is the structured phase the session decides (`prim-session`'s `phase_of`);
//! adjust them here only.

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
    /// "ready", "starting", "device_error", "unavailable", "restarting", "busy" or "off":
    /// the session's decision. Empty: a session that predates it (the panel then says so).
    pub phase: String,
    /// The microphone level over voice's last ~50 ms, null (never zero) with no stream; the
    /// coarse copy at the 0.5 s poll (`Reports::level` is the smooth one).
    pub mic_level: Option<MicLevel>,
    pub loopback: Loopback,
    /// The device lists, the selection and the gains, as voice publishes them (None until it
    /// has). When present they are the devices the panel offers (`Reports::devices` is for hosts
    /// that have no voice process).
    pub audio: Option<AudioState>,
}

/// `prim_client::audiostate::AudioState`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AudioState {
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
    pub input: AudioChoice,
    pub output: AudioChoice,
    pub voice_cdb: i32,
    pub people: BTreeMap<String, i32>,
    pub notice: String,
    pub seq: u32,
}

/// `prim_client::audiostate::AudioDevice`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// `prim_client::audiostate::AudioChoice`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AudioChoice {
    pub selected: Option<String>,
    pub active: String,
}

/// `prim_client::wire::MicLevel`: dBFS, floor -100. About 20 Hz from the levels file.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct MicLevel {
    pub rms_db: f32,
    pub peak_db: f32,
}

/// `prim_client::wire::Loopback`: the test as voice reports it. `state` is "idle",
/// "recording", "playing", "done" (played to its end), "failed" or "unknown" (voice's report
/// is stale); `t` and `of` are seconds into the phase and its length.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Loopback {
    pub state: String,
    pub t: f32,
    pub of: f32,
    pub reason: String,
    pub refused: String,
}

impl Default for Loopback {
    fn default() -> Self {
        Loopback { state: "idle".into(), t: 0.0, of: 0.0, reason: String::new(), refused: String::new() }
    }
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

/// One member of the room, as the session lists them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Member {
    /// The short form of the member's id.
    pub id: String,
    pub name: String,
    pub me: bool,
    pub online: bool,
    /// "online", "dropped" (the connection was lost: presence went stale without a goodbye) or
    /// "offline" (left cleanly). "" falls back to `online`.
    pub presence: String,
}

impl Member {
    /// "online", "dropped" or "offline".
    pub fn presence(&self) -> &str {
        match self.presence.as_str() {
            "online" | "dropped" | "offline" => &self.presence,
            _ if self.online => "online",
            _ => "offline",
        }
    }
}

/// What the room session says about the room (`RoomSession` in the Godot client).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RoomInfo {
    /// "connecting", "choose", "pending", "in_room" or "removed" ("" counts as connecting).
    pub phase: String,
    /// Pending, and the request is a join (not a host).
    pub joining: bool,
    /// This is the implicit room of one a `--solo` session founded (not one you made or joined):
    /// there is nothing to leave, and another room can be joined from it.
    pub implicit: bool,
    /// "open", "closed", ... as the room reports.
    pub lifecycle: String,
    pub attached: bool,
    pub error: String,
    /// My display name as the room has it.
    pub name: String,
    pub my_id: String,
    pub invite: String,
    pub members: Vec<Member>,
}

/// The theater screen, when this client can play video.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct WatchInfo {
    pub status: String,
    pub spatial: bool,
}

/// One hand on the Fit page: how far the avatar's wrist is from the pose driving it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct FitHand {
    /// "left" or "right".
    pub side: String,
    /// False: no controller pose arrives for this hand, so the errors mean nothing.
    pub tracked: bool,
    /// Distance between the wrist target (driving pose plus today's wrist offset) and the solved hand bone.
    pub pos_cm: f64,
    /// Angle between the same two.
    pub rot_deg: f64,
    /// The hand-data probe for this hand: "controller, 26 joints", "no tracker", ... "" when the probe is not running.
    pub probe: String,
}

/// The Fit page (avatar fit tools; local to this client). None: this client has no such tools.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct FitInfo {
    pub mirror: bool,
    pub overlay: bool,
    /// Which pose drives the wrists: "default" (what the client always did), "grip", "aim" or "palm".
    pub source: String,
    /// The hand-data probe is wanted at the next start / is running now.
    pub probe_next: bool,
    pub probe_now: bool,
    pub left: FitHand,
    pub right: FitHand,
    /// The tracked eye height and the one the avatar shows, metres; None before there is a head.
    pub eye_tracked_m: Option<f64>,
    pub eye_avatar_m: Option<f64>,
    /// A line for the notice slot (what the triads mean; why a switch did not take).
    pub status: String,
    /// Wrist offsets (round 2). The hand being edited ("left" or "right"), and whether the two hands are linked
    /// (one edit sets both, mirrored).
    pub edit_side: String,
    pub link: bool,
    /// The controller profile in words ("Valve Index controller"), for the hand being edited.
    pub profile: String,
    /// The edited hand's controller is bound to a known interaction profile, so its offsets can be saved. False until the
    /// controller is picked up: the offset controls are then off ("Pick up the controller to adjust").
    pub bound: bool,
    /// The edited hand's offsets: roll about the forearm in degrees (positive turns the palm up), and the position
    /// nudge in centimetres along the fingers, toward the thumb, out of the palm.
    pub roll_deg: f64,
    pub along_cm: f64,
    pub across_cm: f64,
    pub out_cm: f64,
    /// The person's standing eye height in centimetres (what the avatar is scaled to: the tracked space is scaled by the
    /// avatar's eye height over this), and whether they set it (else the default, 160).
    pub height_cm: f64,
    pub height_set: bool,
    /// The arm fit (up to 10 percent longer or shorter arms so the hands reach the controllers) is on.
    pub arm_fit: bool,
    /// "Measure now" is running; `measure_note` is the line it (or its last result) has for the person.
    pub measuring: bool,
    pub measure_note: String,
    /// "Measure now" is available: a headset is on and tracking the head. False on the desktop (nothing to measure there).
    pub can_measure: bool,
    /// The world scale now applied (avatar eye height over the standing height; 1 on the desktop) and the arm scale (1 = none).
    pub world_scale: f64,
    pub arm_scale: f64,
    /// The hand-data view (client/avatar/hand_view.gd: the runtime's hand joints drawn over the avatar's hand) is on, and
    /// its one line for the page (where each hand's joints come from).
    pub hand_view: bool,
    pub hand_view_text: String,
}

/// The range the Fit page's offset controls offer.
pub const FIT_ROLL_MAX: f64 = 45.0;
pub const FIT_NUDGE_MAX: f64 = 5.0;
/// The standing eye height the page offers, in centimetres (the same limits as client/avatar/fit_scale.gd), and an untouched install's.
pub const FIT_HEIGHT_MIN: f64 = 100.0;
pub const FIT_HEIGHT_MAX: f64 = 220.0;
pub const FIT_HEIGHT_DEFAULT: f64 = 160.0;
/// The world scale limits (client/avatar/fit_scale.gd: an avatar eye height of 0.05 m to 10 m over the page's 2.2 m to 1.0 m).
pub const FIT_K_MIN: f64 = 0.05 / 2.2;
pub const FIT_K_MAX: f64 = 10.0;

/// An eye height set on the slider and not yet applied. It belongs to the height that was committed when it was
/// started (`base_cm`): once that changes (an Apply that landed, a measurement, another hand on the settings) it is stale
/// and not shown, so nothing here can hold a newer committed height back.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct FitPending {
    pub cm: f64,
    pub base_cm: f64,
}

/// One world the client can show (local to this client).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct WorldEntry {
    pub id: String,
    pub name: String,
    /// One short line: what distinguishes it.
    pub detail: String,
}

/// The world list and what loading is doing. None: this client has no world list, and the page is absent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct WorldsInfo {
    pub entries: Vec<WorldEntry>,
    /// The id of the world on screen.
    pub current: String,
    /// The id being loaded in the background, "" when none.
    pub loading: String,
    /// "Loading X... 12 s", or why the last load failed, or "".
    pub status: String,
    /// The folder where the person's own worlds go, as text to show ("" when this client has none).
    pub folder: String,
}

/// One avatar this client can wear (local to this client; nothing here travels to peers).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AvatarEntry {
    pub id: String,
    /// The file or folder stem, already cleaned for display.
    pub name: String,
    /// One short line: size, sidecar.
    pub detail: String,
    /// "" (nothing yet), "loading" (its preview is being made), "ready" (its preview is showing or can show) or
    /// "failed" (the loader refused it; the reason is in the notice while it is the selected one).
    pub state: String,
}

/// The avatar list, the selected entry (previewed) and the worn one. None: this client has no avatar
/// list, and the page is absent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AvatarsInfo {
    pub entries: Vec<AvatarEntry>,
    /// The entry whose preview is on the pedestal ("" when none).
    pub selected: String,
    /// The entry the local body wears now.
    pub worn: String,
    /// One line for the notice slot: "Loading X... 2 s", why a load or a swap failed, or "".
    pub status: String,
    /// One line about where avatars go, when the list is only the default.
    pub hint: String,
    /// The folder the avatars are read from, as text to show ("" when none).
    pub folder: String,
}

/// Everything the owners last said, with when. `now_ms` is the host's monotonic clock.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Reports {
    pub now_ms: u64,
    /// None: the session never answered (or is gone).
    pub voice: Option<VoiceState>,
    pub voice_at_ms: Option<u64>,
    /// The smooth meter (`prim_client::levels`, 20 Hz) and when it was read. Falls back to
    /// `voice.mic_level` (0.5 s poll) when absent or older than `LEVEL_FRESH_MS`.
    pub level: Option<MicLevel>,
    pub level_at_ms: Option<u64>,
    pub devices: Devices,
    pub people: Vec<Person>,
    pub room: RoomInfo,
    /// None: this client cannot play video, and the theater page is absent.
    pub watch: Option<WatchInfo>,
    /// None: this client has no avatar fit tools, and the Fit page is absent.
    pub fit: Option<FitInfo>,
    /// None: this client has no world list, and the worlds page is absent.
    pub worlds: Option<WorldsInfo>,
    /// None: this client has no avatar list, and the avatars page is absent.
    pub avatars: Option<AvatarsInfo>,
    /// What this host cannot do yet, by name: "devices", "media_volume", "voice_volume",
    /// "person_volume". Those controls are shown off, with the reason.
    pub unwired: Vec<String>,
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
    #[serde(alias = "film")]
    pub media: f64,
    pub voice: f64,
    pub people: BTreeMap<String, PersonVol>,
    /// Show the mute hint when the microphone hears you while muted. It needs the capture stream
    /// open while muted (nothing is sent), which is why it is a setting and not a given.
    pub mute_hint: bool,
    /// The developer's text in the room (status lines, the roster board, the metre labels): off unless
    /// turned on in Settings > Advanced (or F3).
    pub debug_text: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { media: 100.0, voice: 100.0, people: BTreeMap::new(), mute_hint: true, debug_text: false }
    }
}

/// The menu's pages: the room (host, join, invite, who is here), your own voice, volumes, and the
/// theater screen (only when the client can play video).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Room,
    #[default]
    Own,
    Volumes,
    Theater,
    Fit,
    Worlds,
    Avatars,
}

impl Tab {
    pub fn name(self) -> &'static str {
        match self {
            Tab::Room => "room",
            Tab::Own => "own",
            Tab::Volumes => "volumes",
            Tab::Theater => "theater",
            Tab::Fit => "fit",
            Tab::Worlds => "worlds",
            Tab::Avatars => "avatars",
        }
    }
}

/// Local UI state: which tab and page, requests in flight, what to say once, volumes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct UiState {
    /// The Quick Menu is showing (else the Main Menu, on `tab`).
    pub quick: bool,
    pub tab: Tab,
    /// The Settings section last shown (Voice, Volumes or Advanced): the Settings tab goes back to it.
    pub section: Option<Tab>,
    /// The page within the tab (0-based); clamped to the pages that exist.
    pub page: u32,
    pub seq: u64,
    pub slots: BTreeMap<Control, Slot>,
    pub notice: Option<Transient>,
    pub settings: Settings,
    /// What the person has typed into the text fields, by node id.
    pub fields: BTreeMap<String, String>,
    /// When a volume was last moved here (host clock): voice's report of it is not taken over
    /// the slider for a moment after.
    pub gain_edit_ms: Option<u64>,
    /// The gains voice last reported, as already taken over (`adopt`).
    pub gains_seen: Option<(i32, BTreeMap<String, i32>)>,
    pub hud: HudState,
    /// The Fit page's eye height as set on the slider and not yet applied (the world scale changes only on Apply).
    pub fit_pending: Option<FitPending>,
}

/// What the on-screen hint remembers between ticks (see `rules.rs` for the numbers).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct HudState {
    /// The microphone's state at the last tick that knew it (a change shows the hint).
    pub last_mic: Option<bool>,
    /// The level has been above the on-threshold since then (the attack has not elapsed yet).
    pub above_since: Option<u64>,
    /// The hint is held on by speech (hysteresis latch).
    pub active: bool,
    /// The last tick on which the latch was on and the level was above the off-threshold.
    pub last_loud_ms: Option<u64>,
    /// A change of mute shows the hint until this time, with this word.
    pub pulse_until_ms: u64,
    pub pulse: String,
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
    /// The person typed into a text field (or the host filled it, as a paste does).
    SetText { id: String, text: String },
    /// Something the host wants said in the notice slot (a refused test, a failed request).
    Note { text: String },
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
    SetMediaVolume { percent: f64 },
    /// The on-screen "you are muted" hint, on or off (kept with the other menu settings).
    SetMuteHint { on: bool },
    SetDebugText { on: bool },
    /// `cdb`: the gain in hundredths of a dB (`curve`), what voice is asked for.
    SetVoiceVolume { percent: f64, cdb: i32 },
    SetPersonVolume { id: String, percent: f64, cdb: i32 },
    RoomSetName { name: String },
    RoomHost { name: String },
    RoomJoin { token: String, name: String },
    RoomCancel,
    RoomInvite,
    /// Make a new invite and put it on the clipboard as soon as it is there (one press: "Invite a friend").
    RoomInviteCopy,
    /// Join the room whose invite is on the clipboard (one press: "Join a friend"). With no invite on the
    /// clipboard the host opens the Room page's join row instead (`menu.join`).
    RoomPasteJoin,
    RoomCopyInvite { text: String },
    /// Read the clipboard into the invite field (the host answers with `SetText`).
    RoomPaste,
    RoomLeave,
    RoomQuit,
    WatchLoad { source: String },
    WatchSeek { secs: f64 },
    WatchToggle,
    WatchSpatial { on: bool },
    /// The personal mirror, on or off (local to this client).
    FitMirror { on: bool },
    /// The debug triads at controller poses and avatar bones, on or off.
    FitOverlay { on: bool },
    /// Which pose drives the wrists: "default", "grip", "aim" or "palm".
    FitSource { source: String },
    /// The hand-data probe at the next start, on or off.
    FitProbe { on: bool },
    /// The hand-data view (the runtime's hand joints over the avatar's hand), on or off.
    FitHandView { on: bool },
    /// Which hand the offset controls edit.
    FitEditSide { side: String },
    /// Edit both hands at once (mirrored), or each on its own.
    FitLink { on: bool },
    /// Wrist roll about the forearm, degrees (the edited hand; both when linked).
    FitRoll { deg: f64 },
    /// Position nudge along "along" (fingers), "across" (toward the thumb) or "out" (out of the palm), centimetres.
    FitNudge { axis: String, cm: f64 },
    /// Back to the profile's default offsets (the edited hand; both when linked).
    FitReset,
    /// The person's standing eye height, centimetres (whole, within the page's range).
    FitHeight { cm: f64 },
    /// Measure the standing eye height from the headset now (a one second average while the head is steady).
    FitMeasure,
    /// The arm fit, on or off.
    FitArmFit { on: bool },
    /// Show this world (local to this client).
    WorldChoose { id: String },
    /// Show the worlds folder in the file manager (desktop; the page also shows its path).
    WorldsOpenFolder,
    /// Show the avatars folder in the file manager (desktop; the page also shows its path).
    AvatarsOpenFolder,
    /// Show this avatar on the pedestal beside the menu (not worn yet).
    AvatarSelect { id: String },
    /// Wear this avatar (the selected one, once its preview is ready).
    AvatarWear { id: String },
}

