#![allow(dead_code)]
use prim_view::*;

pub const T0: u64 = 10_000;

pub fn dev(id: &str, name: &str) -> Device {
    Device { id: id.into(), name: name.into() }
}

pub fn voice(mic: bool, deaf: bool) -> VoiceState {
    VoiceState {
        running: true,
        wanted: true,
        mic,
        deaf,
        state: "running".into(),
        pid: Some(4242),
        starts: 1,
        audio_open: true,
        phase: "ready".into(),
        ..Default::default()
    }
}

/// A voice that answers, with the devices not open: `phase` and `audio_error` as the session writes them.
pub fn not_open(mic: bool, phase: &str, why: &str) -> VoiceState {
    VoiceState { audio_open: false, audio_error: why.into(), phase: phase.into(), ..voice(mic, false) }
}

pub fn testing(v: &mut VoiceState, state: &str, t: f32, of: f32) {
    v.loopback = Loopback { state: state.into(), t, of, ..Default::default() };
}

/// A healthy muted room with two people, fresh at T0.
pub fn ready() -> Reports {
    Reports {
        now_ms: T0,
        voice: Some(voice(false, false)),
        voice_at_ms: Some(T0),
        level: None,
        level_at_ms: None,
        devices: Devices {
            inputs: vec![dev("usb", "USB microphone"), dev("built-in", "Built-in microphone")],
            outputs: vec![dev("hp", "Headphones"), dev("spk", "Speakers")],
            input: Some("usb".into()),
            output: Some("hp".into()),
        },
        unwired: vec![],
        room: RoomInfo::default(),
        watch: None,
        fit: None,
        worlds: None,
        avatars: None,
        people: vec![
            Person { id: "a".into(), name: "Ana".into(), speaking: false },
            Person { id: "b".into(), name: "Bo".into(), speaking: true },
        ],
    }
}

pub fn at(mut r: Reports, now: u64) -> Reports {
    r.now_ms = now;
    r
}

pub fn click(ui: UiState, r: &Reports, id: &str) -> (UiState, Vec<Intent>) {
    update(ui, r, Event::Activate { id: id.into() })
}

pub fn tree(r: &Reports, ui: &UiState) -> UiTree {
    view(r, ui)
}

pub fn node<'a>(t: &'a UiTree, id: &str) -> &'a Node {
    t.find(id).unwrap_or_else(|| panic!("no node {id}"))
}

/// All the states the panel can be in, for layout checks.
pub fn all_states() -> Vec<Reports> {
    let mut v = vec![ready()];
    let mut live = ready();
    live.voice = Some(voice(true, false));
    live.level = Some(MicLevel { rms_db: -24.0, peak_db: -9.0 });
    live.level_at_ms = Some(T0);
    v.push(live);
    let mut deaf = ready();
    deaf.voice = Some(voice(false, true));
    v.push(deaf);
    let mut starting = ready();
    starting.voice = Some(not_open(false, "starting", "starting voice"));
    v.push(starting);
    let mut nodev = ready();
    nodev.voice = Some(not_open(true, "device_error", "no input device"));
    nodev.devices.inputs.clear();
    v.push(nodev);
    let mut restarting = ready();
    restarting.voice = Some(VoiceState { running: false, state: "restarting".into(), detail: "voice exited, restarting".into(), phase: "restarting".into(), ..voice(false, false) });
    v.push(restarting);
    let mut off = ready();
    off.voice = Some(VoiceState { running: false, state: "failed".into(), detail: "could not start voice".into(), phase: "off".into(), ..voice(false, false) });
    v.push(off);
    let mut stale = ready();
    stale.now_ms = T0 + 5000;
    v.push(stale);
    let mut none = ready();
    none.voice = None;
    none.voice_at_ms = None;
    v.push(none);
    for (st, t, of, why) in [("recording", 1.2, 3.0, ""), ("playing", 0.9, 3.0, ""), ("failed", 0.0, 0.0, "the input device is busy"), ("done", 3.0, 3.0, ""), ("unknown", 0.0, 0.0, "")] {
        let mut x = ready();
        let mut vv = voice(false, false);
        vv.loopback = Loopback { state: st.into(), t, of, reason: why.into(), refused: String::new() };
        x.voice = Some(vv);
        v.push(x);
    }
    let mut busy = ready();
    busy.voice = Some(VoiceState { running: false, state: "busy".into(), phase: "busy".into(), ..voice(false, false) });
    v.push(busy);
    let mut unav = ready();
    unav.voice = Some(VoiceState { phase: "unavailable".into(), audio_open: false, audio_error: "voice is not answering".into(), ..voice(true, false) });
    v.push(unav);
    let mut empty = ready();
    empty.people.clear();
    v.push(empty);
    v
}
