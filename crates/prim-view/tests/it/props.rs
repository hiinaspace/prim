//! Properties over random event sequences: owner reports change, time passes, answers arrive
//! (stale ones too), the person clicks, drags and picks.

mod common;
use common::*;
use prim_view::*;
use proptest::prelude::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
enum Op {
    Click(usize),
    Slide(usize, f64),
    Pick(usize, usize),
    Voice(usize, bool, bool),
    Advance(u64),
    Reply(usize, bool, bool),
    Test(usize),
    Level(bool),
}

const CLICKS: [&str; 10] = ["voice.mic", "voice.deaf", "voice.test", "person.a.mute", "person.b.mute", "voice.mic", "tab.own", "tab.volumes", "pager.next", "pager.prev"];
const SLIDERS: [&str; 4] = ["volume.media", "volume.voice", "person.a.volume", "person.b.volume"];
const CONTROLS: [Control; 4] = [Control::Mic, Control::Deaf, Control::Input, Control::Output];

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (0..CLICKS.len()).prop_map(Op::Click),
        1 => (0..SLIDERS.len(), 0.0..250.0f64).prop_map(|(i, v)| Op::Slide(i, v)),
        1 => (0..2usize, 0..2usize).prop_map(|(c, o)| Op::Pick(c, o)),
        3 => (0..8usize, any::<bool>(), any::<bool>()).prop_map(|(s, m, d)| Op::Voice(s, m, d)),
        3 => prop_oneof![Just(100u64), Just(900), Just(1600), Just(2100), 0..3000u64].prop_map(Op::Advance),
        3 => (0..4usize, any::<bool>(), any::<bool>()).prop_map(|(c, cur, ok)| Op::Reply(c, cur, ok)),
        1 => (0..4usize).prop_map(Op::Test),
        1 => any::<bool>().prop_map(Op::Level),
    ]
}

fn voice_scenario(i: usize, mic: bool, deaf: bool) -> VoiceState {
    let v = voice(mic, deaf);
    match i {
        0 | 1 => v,
        2 => VoiceState { audio_open: false, audio_error: "starting voice".into(), phase: "starting".into(), ..v },
        3 => VoiceState { audio_open: false, audio_error: "no input device".into(), phase: "device_error".into(), ..v },
        4 => VoiceState { running: false, state: "restarting".into(), detail: "restarting".into(), phase: "restarting".into(), ..v },
        5 => VoiceState { running: false, state: "failed".into(), detail: "voice stopped".into(), phase: "off".into(), ..v },
        6 => VoiceState { audio_open: false, audio_error: "voice is not answering".into(), phase: "unavailable".into(), ..v },
        _ => VoiceState { running: false, state: "busy".into(), phase: "busy".into(), ..v },
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn invariants_hold_over_any_event_sequence(ops in proptest::collection::vec(op(), 1..60)) {
        let mut r = ready();
        let base_own = tree(&r, &UiState::default()).slot_signature();
        let base_vol = tree(&r, &UiState { tab: Tab::Volumes, ..Default::default() }).slot_signature();
        let mut ui = UiState::default();
        let mut sent: BTreeMap<Control, u64> = BTreeMap::new();
        for o in ops {
            let before = ui.clone();
            let mut intents = vec![];
            let mut was_click = None;
            match o {
                Op::Click(i) => {
                    let (u, out) = click(ui, &r, CLICKS[i]);
                    ui = u; intents = out;
                    was_click = Some(CLICKS[i]);
                }
                Op::Slide(i, v) => { let (u, out) = update(ui, &r, Event::SetValue { id: SLIDERS[i].into(), value: v }); ui = u; intents = out; }
                Op::Pick(c, o) => {
                    let (id, list) = if c == 0 { ("voice.input", &r.devices.inputs) } else { ("voice.output", &r.devices.outputs) };
                    if let Some(d) = list.get(o) {
                        let (u, out) = update(ui, &r, Event::Select { id: id.into(), option: d.id.clone() });
                        ui = u; intents = out;
                        was_click = Some(id);
                    } else { /* nothing to pick */ }
                }
                Op::Voice(s, m, d) => { r.voice = Some(voice_scenario(s, m, d)); r.voice_at_ms = Some(r.now_ms); }
                Op::Advance(ms) => {
                    r.now_ms += ms;
                    let (u, out) = update(ui, &r, Event::Tick { now_ms: r.now_ms });
                    ui = u; intents = out;
                }
                Op::Reply(c, current, ok) => {
                    let control = CONTROLS[c];
                    let seq = if current { ui.slot(control).in_flight.map_or(1, |f| f.seq) } else { 1 + (ui.seq % 7) };
                    let outcome = if ok { Outcome::Confirmed } else { Outcome::Refused };
                    let (u, out) = update(ui, &r, Event::Reply { control, seq, outcome, reason: None });
                    ui = u; intents = out;
                }
                Op::Test(k) => {
                    if let Some(v) = r.voice.as_mut() {
                        v.loopback = match k { 0 => Loopback::default(), 1 => Loopback { state: "recording".into(), t: 0.5, of: 3.0, ..Default::default() }, 2 => Loopback { state: "playing".into(), t: 0.5, of: 3.0, ..Default::default() }, _ => Loopback { state: "failed".into(), reason: "busy".into(), ..Default::default() } };
                    }
                }
                Op::Level(on) => {
                    r.level = on.then_some(MicLevel { rms_db: -30.0, peak_db: -12.0 });
                    r.level_at_ms = on.then_some(r.now_ms);
                }
            }

            // One request per control in flight: a click never sends while one is out.
            if was_click.is_some() {
                for i in &intents {
                    let c = match i { Intent::SetMic { .. } => Some(Control::Mic), Intent::SetDeaf { .. } => Some(Control::Deaf),
                        Intent::SetInput { .. } => Some(Control::Input), Intent::SetOutput { .. } => Some(Control::Output), _ => None };
                    if let Some(c) = c {
                        prop_assert!(before.slot(c).in_flight.is_none(), "{c:?} sent while one was in flight: {i:?}");
                    }
                }
            }
            for i in &intents {
                let (c, seq) = match i { Intent::SetMic { seq, .. } => (Control::Mic, seq), Intent::SetDeaf { seq, .. } => (Control::Deaf, seq),
                    Intent::SetInput { seq, .. } => (Control::Input, seq), Intent::SetOutput { seq, .. } => (Control::Output, seq), _ => continue };
                let last = sent.insert(c, *seq);
                prop_assert!(last.is_none_or(|l| *seq > l), "sequence numbers only grow");
            }

            let t = tree(&r, &ui);
            // The tree never shows the microphone (or deafness) as on when the last owner report says it is not,
            // and never shows anything but "unknown" when the report is too old to trust.
            let v = r.voice.clone().unwrap();
            let fresh = r.now_ms.saturating_sub(r.voice_at_ms.unwrap_or(0)) <= 2000;
            let own = tree(&r, &UiState { tab: Tab::Own, ..ui.clone() });
            if node(&own, "voice.mic").value == Value::Bool(true) { prop_assert!(v.mic && fresh, "mic shown live but report says muted/stale"); }
            if node(&own, "voice.deaf").value == Value::Bool(true) { prop_assert!(v.deaf && fresh); }
            if !fresh { prop_assert_eq!(&node(&own, "voice.mic").value, &Value::Unknown); }
            // Every disabled control has a reason; every enabled one has none.
            for n in t.nodes() {
                prop_assert_eq!(n.enabled, n.disabled_reason.as_deref().is_none_or(|_| false) , "{}: enabled/reason mismatch", n.id);
                if let Some(w) = &n.disabled_reason { prop_assert!(!w.is_empty()); }
            }
            // The layout does not move.
            prop_assert_eq!(&t.slot_signature(), if t.tab == "own" { &base_own } else { &base_vol });
            // Every page is within the slot budget and the panel never changes size.
            let page = t.find("voice.page").unwrap();
            prop_assert_eq!(page.children.len(), prim_view::layout::ROWS);
            prop_assert!(t.page < t.pages);
            // The tree is data: it survives JSON.
            let back: UiTree = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
            prop_assert_eq!(back, t);
        }
    }
}
