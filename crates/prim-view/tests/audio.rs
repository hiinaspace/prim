//! The device selects and the volume sliders, from voice's published state.
//!
//! Rules here (each red without its `mutant-*` switch, see tools/ui-mockup/red-check.sh):
//! `clip` (a long name is cut, the full one stays in the options) and `adopt_hold` (voice's
//! report does not drag a slider back while it is being moved).

mod common;
use common::*;
use prim_view::curve::{cdb_to_percent, percent_to_cdb};
use prim_view::*;

fn dv(id: &str, name: &str, default: bool) -> AudioDevice {
    AudioDevice { id: id.into(), name: name.into(), default }
}

fn with_audio(mut r: Reports, a: AudioState) -> Reports {
    let mut v = r.voice.take().unwrap();
    v.audio = Some(a);
    r.voice = Some(v);
    r
}

fn state(n: usize) -> AudioState {
    AudioState {
        inputs: (0..n).map(|i| dv(&format!("in{i}"), &format!("Microphone {i}"), i == 0)).collect(),
        outputs: (0..n).map(|i| dv(&format!("out{i}"), &format!("Speakers {i}"), i == 0)).collect(),
        input: AudioChoice { selected: Some("in1".into()), active: "Microphone 1".into() },
        output: AudioChoice { selected: None, active: "Speakers 0".into() },
        ..Default::default()
    }
}

#[test]
fn the_selects_offer_what_voice_published_and_system_default_is_a_choice() {
    let r = with_audio(ready(), state(3));
    let t = tree(&r, &UiState::default());
    let i = node(&t, "voice.input");
    assert!(i.enabled, "{:?}", i.disabled_reason);
    let ids: Vec<&str> = i.options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["", "in0", "in1", "in2"]);
    assert_eq!(i.value, Value::Text("in1".into()));
    assert_eq!(i.text, "Microphone 1");
    let o = node(&t, "voice.output");
    assert_eq!(o.value, Value::Text(String::new()), "no choice made: the system default");
    assert_eq!(o.text, "System default");
    // Picking "System default" asks voice for it.
    let (ui, out) = update(UiState::default(), &r, Event::Select { id: "voice.input".into(), option: String::new() });
    assert_eq!(out, vec![Intent::SetInput { seq: 1, id: String::new() }]);
    // The answer arrives: voice now says it follows the system.
    let mut a = state(3);
    a.input.selected = None;
    let r2 = with_audio(ready(), a);
    let (_, out) = update(ui, &r2, Event::Reply { control: Control::Input, seq: 1, outcome: Outcome::Confirmed, reason: None });
    assert!(out.is_empty());
    assert_eq!(node(&tree(&r2, &UiState::default()), "voice.input").text, "System default");
}

#[test]
fn rule_clip_a_long_name_is_cut_and_the_full_name_stays_in_the_options() {
    let long = "Razer Seiren Elite Professional Studio Condenser USB Microphone (Analog Stereo)";
    let mut a = state(2);
    a.inputs[1] = dv("in1", long, false);
    let t = tree(&with_audio(ready(), a), &UiState::default());
    let i = node(&t, "voice.input");
    assert!(i.text.chars().count() <= 26, "{:?} is too long for the line", i.text);
    assert!(i.text.ends_with('\u{2026}'), "{:?}", i.text);
    assert_eq!(i.options.iter().find(|o| o.id == "in1").unwrap().label, long);
}

#[test]
fn many_devices_do_not_move_the_layout_and_can_all_be_reached_by_cycling() {
    let base = tree(&ready(), &UiState::default()).slot_signature();
    let r = with_audio(ready(), state(40));
    let t = tree(&r, &UiState::default());
    assert_eq!(t.slot_signature(), base, "forty devices must not reflow the panel");
    let i = node(&t, "voice.input");
    assert_eq!(i.options.len(), 41);
    // Every option is one select away (the renderer steps through them, no scrolling).
    for o in &i.options {
        let (_, out) = update(UiState::default(), &r, Event::Select { id: "voice.input".into(), option: o.id.clone() });
        assert_eq!(out.len(), 1, "{}", o.id);
    }
}

#[test]
fn a_device_that_went_away_says_so_and_a_failed_switch_says_why() {
    let mut a = state(2);
    a.input.selected = Some("gone".into());
    a.notice = "Gone mic is not connected; using the system default microphone".into();
    let r = with_audio(ready(), a);
    let t = tree(&r, &UiState::default());
    assert_eq!(node(&t, "voice.input").text, "Not connected (using the default)");
    assert_eq!(node(&t, "notice.action").text, "Gone mic is not connected; using the system default microphone");
    assert!(node(&t, "voice.input").enabled, "picking another one is the fix");
    // A refused switch: the select still shows what voice reports, and the reason is said.
    let r = with_audio(ready(), state(2));
    let (ui, out) = update(UiState::default(), &r, Event::Select { id: "voice.output".into(), option: "out1".into() });
    let seq = match &out[0] {
        Intent::SetOutput { seq, .. } => *seq,
        o => panic!("{o:?}"),
    };
    let (ui, _) = update(ui, &r, Event::Reply { control: Control::Output, seq, outcome: Outcome::Refused, reason: Some("the device did not open".into()) });
    let t = tree(&r, &ui);
    assert_eq!(node(&t, "voice.output").value, Value::Text(String::new()), "still the one voice reports");
    assert!(node(&t, "notice.action").text.contains("Speakers unchanged: the device did not open"), "{:?}", node(&t, "notice.action").text);
}

#[test]
fn the_sliders_start_from_what_voice_kept() {
    let mut a = state(1);
    a.voice_cdb = percent_to_cdb(50);
    a.people.insert("a".into(), percent_to_cdb(10));
    let r = with_audio(ready(), a);
    let mut ui = UiState::default();
    adopt(&mut ui, &r);
    assert_eq!(ui.settings.voice, 50.0);
    assert_eq!(ui.settings.people["a"].vol, 10.0);
    // And a change made elsewhere (prim ctl) shows up later.
    let mut a2 = state(1);
    a2.voice_cdb = percent_to_cdb(150);
    let r2 = with_audio(at(ready(), T0 + 5000), a2);
    adopt(&mut ui, &r2);
    assert_eq!(ui.settings.voice, 150.0);
    assert_eq!(ui.settings.people["a"].vol, 100.0, "voice has Ana at unity now");
}

#[test]
fn rule_adopt_hold_an_old_report_does_not_drag_a_slider_back() {
    let r = with_audio(ready(), state(1));
    let mut ui = UiState::default();
    adopt(&mut ui, &r);
    ui.tab = Tab::Volumes;
    let (mut ui, out) = update(ui, &r, Event::SetValue { id: "volume.voice".into(), value: 60.0 });
    assert_eq!(out, vec![Intent::SetVoiceVolume { percent: 60.0, cdb: percent_to_cdb(60) }]);
    // A report that still has the old value (it trails the drag) arrives with a change elsewhere.
    let mut a = state(1);
    a.voice_cdb = percent_to_cdb(95);
    adopt(&mut ui, &with_audio(at(ready(), T0 + 500), a));
    assert_eq!(ui.settings.voice, 60.0, "the slider is where the hand left it");
    // Once voice has caught up the two agree.
    let mut a = state(1);
    a.voice_cdb = percent_to_cdb(60);
    adopt(&mut ui, &with_audio(at(ready(), T0 + 3500), a));
    assert_eq!(ui.settings.voice, 60.0);
}

#[test]
fn the_curve_is_silent_at_zero_unity_at_100_and_six_db_at_the_top() {
    assert_eq!(percent_to_cdb(0), -32768);
    assert_eq!(percent_to_cdb(100), 0);
    assert_eq!(percent_to_cdb(200), 600);
    assert_eq!(percent_to_cdb(50), -602);
    for p in 0..=200 {
        assert_eq!(cdb_to_percent(percent_to_cdb(p)), p);
    }
}

#[test]
fn the_volume_sliders_are_enabled_from_real_state() {
    let r = with_audio(ready(), state(1));
    let ui = UiState { tab: Tab::Volumes, ..Default::default() };
    let t = tree(&r, &ui);
    for id in ["volume.voice", "person.a.volume", "person.a.mute"] {
        let n = node(&t, id);
        assert!(n.enabled, "{id}: {:?}", n.disabled_reason);
    }
    assert_eq!(node(&t, "volume.voice").range.as_ref().unwrap().max, 200.0);
    // Without a voice process there is nothing to set them on.
    let mut r = ready();
    r.voice = Some(not_open(false, "off", "voice is not running"));
    let t = tree(&r, &ui);
    assert!(!node(&t, "volume.voice").enabled);
}

#[test]
fn the_mute_hint_row_turns_the_hint_and_its_lease_off_and_on() {
    let r = ready(); // muted, ready: the hint (and so its lease) is wanted
    let ui = UiState { tab: Tab::Volumes, ..Default::default() };
    let t = tree(&r, &ui);
    let n = node(&t, "volume.hint");
    assert!(n.enabled, "{:?}", n.disabled_reason);
    assert_eq!(n.value, Value::Bool(true));
    assert_eq!(n.text, "Mute hint: on");
    assert!(t.hud.monitor, "on by default: the hint holds the microphone open while muted");
    let base = t.slot_signature();
    // Off: the intent asks the host to keep it, the lease is released.
    let (ui, out) = update(ui, &r, Event::Activate { id: "volume.hint".into() });
    assert_eq!(out, vec![Intent::SetMuteHint { on: false }]);
    let t = tree(&r, &ui);
    assert_eq!(node(&t, "volume.hint").text, "Mute hint: off");
    assert!(!t.hud.monitor, "off: no lease, so voice can close the capture stream while muted");
    assert_eq!(t.slot_signature(), base, "the row does not move anything");
    // On again.
    let (ui, out) = update(ui, &r, Event::Activate { id: "volume.hint".into() });
    assert_eq!(out, vec![Intent::SetMuteHint { on: true }]);
    assert!(tree(&r, &ui).hud.monitor);
    // It is on the first page only; the people fill the rest of the page.
}
