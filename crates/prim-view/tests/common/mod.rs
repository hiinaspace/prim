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
        ..Default::default()
    }
}

/// A healthy muted room with two people, fresh at T0.
pub fn ready() -> Reports {
    Reports {
        now_ms: T0,
        voice: Some(voice(false, false)),
        voice_at_ms: Some(T0),
        mic_level: None,
        mic_level_at_ms: None,
        mic_test: MicTest::Idle,
        devices: Devices {
            inputs: vec![dev("usb", "USB microphone"), dev("built-in", "Built-in microphone")],
            outputs: vec![dev("hp", "Headphones"), dev("spk", "Speakers")],
            input: Some("usb".into()),
            output: Some("hp".into()),
        },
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
    live.mic_level = Some(MicLevel { rms_db: -24.0, peak_db: -9.0 });
    live.mic_level_at_ms = Some(T0);
    v.push(live);
    let mut deaf = ready();
    deaf.voice = Some(voice(false, true));
    v.push(deaf);
    let mut starting = ready();
    starting.voice = Some(VoiceState { audio_open: false, audio_error: "starting voice".into(), ..voice(false, false) });
    v.push(starting);
    let mut nodev = ready();
    nodev.voice = Some(VoiceState { audio_open: false, audio_error: "no input device".into(), ..voice(true, false) });
    nodev.devices.inputs.clear();
    v.push(nodev);
    let mut restarting = ready();
    restarting.voice = Some(VoiceState { running: false, state: "restarting".into(), detail: "voice exited, restarting".into(), ..voice(false, false) });
    v.push(restarting);
    let mut off = ready();
    off.voice = Some(VoiceState { running: false, state: "failed".into(), detail: "could not start voice".into(), ..voice(false, false) });
    v.push(off);
    let mut stale = ready();
    stale.now_ms = T0 + 5000;
    v.push(stale);
    let mut none = ready();
    none.voice = None;
    none.voice_at_ms = None;
    v.push(none);
    for t in [
        MicTest::Recording { elapsed_ms: 1200, total_ms: 3000 },
        MicTest::Playing { elapsed_ms: 900, total_ms: 3000 },
        MicTest::Failed { reason: "the input device is busy".into() },
    ] {
        let mut x = ready();
        x.mic_test = t;
        v.push(x);
    }
    let mut empty = ready();
    empty.people.clear();
    v.push(empty);
    v
}
