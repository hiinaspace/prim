//! One test per rule from VOICE.md "Known limits". Each is red when its mutant feature is on
//! (tools/ui-mockup/red-check.sh runs that and requires the failure).

mod common;
use common::*;
use prim_view::*;

fn mic_intents(v: &[Intent]) -> Vec<(u64, bool)> {
    v.iter().filter_map(|i| if let Intent::SetMic { seq, on } = i { Some((*seq, *on)) } else { None }).collect()
}

#[test]
fn rule_inflight_one_request_per_toggle() {
    let r = ready();
    let (ui, a) = click(UiState::default(), &r, "voice.mic");
    let (ui, b) = click(ui, &r, "voice.mic");
    let (_ui, c) = click(ui, &r, "voice.mic");
    assert_eq!(mic_intents(&a), vec![(1, true)]);
    assert!(b.is_empty() && c.is_empty(), "a click while one is out sends nothing: {b:?} {c:?}");
}

#[test]
fn rule_latest_wins_after_the_answer() {
    let r = ready();
    // on, then (while it is out) off, then on again: the last wish is on... of the three, two
    // clicks queue; the latest wish decides.
    let (ui, _) = click(UiState::default(), &r, "voice.mic"); // wants on
    let (ui, _) = click(ui, &r, "voice.mic"); // wants off (queued)
    let (ui, _) = click(ui, &r, "voice.mic"); // wants on (queued, replaces)
    assert_eq!(ui.slot(Control::Mic).queued, Some(Want::Bool(true)));
    // Voice confirms the first request; the owner now says live. The queued wish equals it: no more traffic.
    let mut r2 = r.clone();
    r2.voice = Some(voice(true, false));
    let (ui2, out) = update(ui.clone(), &r2, Event::Reply { control: Control::Mic, seq: 1, outcome: Outcome::Confirmed, reason: None });
    assert!(out.is_empty() && !ui2.slot(Control::Mic).pending(), "{out:?}");
    // Two clicks only: the wish (off) differs from the live owner and goes out when the first is answered.
    let (ui, _) = click(UiState::default(), &r, "voice.mic");
    let (ui, _) = click(ui, &r, "voice.mic");
    let (_ui, out) = update(ui, &r2, Event::Reply { control: Control::Mic, seq: 1, outcome: Outcome::Confirmed, reason: None });
    assert_eq!(mic_intents(&out), vec![(2, false)], "the second click's wish goes out once the first is answered");
}

#[test]
fn rule_stale_reply_is_dropped() {
    let r = ready();
    let (ui, _) = click(UiState::default(), &r, "voice.mic"); // seq 1: unmute
    let late = at(r.clone(), T0 + 1500);
    let (ui, out) = update(ui, &late, Event::Tick { now_ms: T0 + 1500 }); // withdrawn: mute, seq 2
    assert_eq!(mic_intents(&out), vec![(2, false)]);
    let (ui, out) = update(ui, &late, Event::Reply { control: Control::Mic, seq: 1, outcome: Outcome::Confirmed, reason: None });
    assert!(out.is_empty());
    let f = ui.slot(Control::Mic).in_flight.expect("seq 2 is still the one in flight");
    assert_eq!(f.seq, 2, "the late answer to seq 1 must not clear the request now in flight");
}

#[test]
fn rule_no_flicker_value_follows_the_owner_only() {
    let r = ready();
    let mut ui = UiState::default();
    let before = node(&tree(&r, &ui), "voice.mic").value.clone();
    for _ in 0..4 {
        ui = click(ui, &r, "voice.mic").0;
        let n = tree(&r, &ui);
        let m = node(&n, "voice.mic");
        assert_eq!(m.value, before, "a click must not move the shown value");
        assert!(m.pending);
    }
}

#[test]
fn rule_withdraw_unconfirmed_unmute_after_1_5_s() {
    let r = ready();
    let (ui, _) = click(UiState::default(), &r, "voice.mic");
    let (ui, out) = update(ui, &at(r.clone(), T0 + 1499), Event::Tick { now_ms: T0 + 1499 });
    assert!(out.is_empty(), "not yet");
    let late = at(r.clone(), T0 + 1500);
    let (ui, out) = update(ui, &late, Event::Tick { now_ms: T0 + 1500 });
    assert_eq!(mic_intents(&out), vec![(2, false)], "withdrawn as an explicit mute");
    let t = tree(&late, &ui);
    assert!(node(&t, "notice.action").text.contains("still muted"), "{:?}", node(&t, "notice.action").text);
    assert_eq!(node(&t, "voice.mic").value, Value::Bool(false));
}

#[test]
fn rule_withdraw_covers_undeafen_but_never_a_mute() {
    let mut r = ready();
    r.voice = Some(voice(true, true)); // live and deafened
    let (ui, _) = click(UiState::default(), &r, "voice.deaf"); // wants to hear again
    let (ui, _) = click(ui, &r, "voice.mic"); // wants to mute: the safe direction
    let late = at(r.clone(), T0 + 6000);
    let (ui, out) = update(ui, &late, Event::Tick { now_ms: T0 + 6000 });
    assert!(out.iter().any(|i| matches!(i, Intent::SetDeaf { on: true, .. })), "un-deafen is withdrawn: {out:?}");
    assert!(mic_intents(&out).is_empty(), "a mute that is still unconfirmed is never withdrawn");
    assert!(ui.slot(Control::Mic).in_flight.is_some());
}

#[test]
fn rule_stale_snapshot_means_voice_unavailable() {
    let mut live = ready();
    live.voice = Some(voice(true, false));
    let fresh = at(live.clone(), T0 + 2000);
    assert_eq!(tree(&fresh, &UiState::default()).phase, "ready", "2.0 s old is still an answer");
    let stale = at(live, T0 + 2001);
    let t = tree(&stale, &UiState::default());
    assert_eq!(t.phase, "unavailable");
    assert!(node(&t, "notice.voice").text.starts_with("Voice unavailable"));
    // Round 1 also turned the mute off here; S decided it stays usable (see rule_mute_stays_usable...).
    for id in ["voice.deaf", "voice.test", "voice.input", "voice.output"] {
        let n = node(&t, id);
        assert!(!n.enabled, "{id} must be disabled");
        assert!(n.disabled_reason.as_deref().is_some_and(|s| !s.is_empty()), "{id} needs a reason");
    }
    assert_eq!(node(&t, "voice.mic").value, Value::Unknown, "a stale answer is not drawn as live");
}

#[test]
fn rule_disabled_reason_every_disabled_node_has_one() {
    for r in all_states() {
      for ui in [UiState::default(), UiState { tab: Tab::Volumes, ..Default::default() }] {
        let t = tree(&r, &ui);
        for n in t.nodes() {
            assert_eq!(n.enabled, n.disabled_reason.is_none(), "{} in {}", n.id, t.phase);
            if let Some(why) = &n.disabled_reason {
                assert!(!why.is_empty(), "{}", n.id);
            }
        }
      }
    }
}

#[test]
fn rule_slots_layout_is_identical_in_every_state() {
    for tab in [Tab::Own, Tab::Volumes] {
        let ui = UiState { tab, ..Default::default() };
        let base = tree(&ready(), &ui).slot_signature();
        for r in all_states() {
            let t = tree(&r, &ui);
            assert_eq!(t.slot_signature(), base, "layout moved in phase {} on tab {:?}", t.phase, tab);
            assert_eq!((t.width, t.height), (tree(&ready(), &ui).width, tree(&ready(), &ui).height), "panel size moved");
        }
    }
    for id in ["notice.voice", "notice.action", "voice.test.note"] {
        let t = tree(&ready(), &UiState::default());
        assert!(node(&t, id).reserved_lines >= 1, "{id} reserves space");
    }
}

#[test]
fn pressing_a_disabled_control_explains_why() {
    let mut r = ready();
    r.voice = Some(not_open(false, "starting", "starting voice"));
    let (ui, out) = click(UiState::default(), &r, "voice.mic");
    assert!(out.is_empty());
    let t = tree(&r, &ui);
    assert!(node(&t, "notice.action").text.contains("audio devices"), "{:?}", node(&t, "notice.action").text);
    assert!(tree(&at(r, T0 + 4001), &ui).find("notice.action").unwrap().text.is_empty(), "it goes away by itself");
}

#[test]
fn no_device_keeps_mute_offered_but_not_unmute() {
    let mut r = ready();
    r.voice = Some(not_open(true, "device_error", "no input device"));
    let t = tree(&r, &UiState::default());
    assert!(node(&t, "voice.mic").enabled, "a live microphone can always be muted");
    assert!(!node(&t, "voice.deaf").enabled);
    r.voice = Some(not_open(false, "device_error", "no input device"));
    assert!(!node(&tree(&r, &UiState::default()), "voice.mic").enabled, "nothing to unmute onto");
    assert!(node(&tree(&r, &UiState::default()), "voice.input").enabled, "picking another device is the fix");
}

#[test]
fn person_volume_boosts_and_remembers_the_pre_mute_value() {
    let r = ready();
    let (ui, out) = update(vol_tab(), &r, Event::SetValue { id: "person.a.volume".into(), value: 170.0 });
    assert_eq!(out, vec![Intent::SetPersonVolume { id: "a".into(), percent: 170.0, cdb: 420 }]);
    let t = tree(&r, &ui);
    assert!(node(&t, "person.a.volume").text.contains("boosted"));
    let (ui, out) = click(ui, &r, "person.a.mute");
    assert_eq!(out, vec![Intent::SetPersonVolume { id: "a".into(), percent: 0.0, cdb: -32768 }]);
    assert_eq!(node(&tree(&r, &ui), "person.a.mute").value, Value::Bool(true));
    let (ui, out) = click(ui, &r, "person.a.mute");
    assert_eq!(out, vec![Intent::SetPersonVolume { id: "a".into(), percent: 170.0, cdb: 420 }], "back to 170, not 100");
    // Dragging while muted is a new choice.
    let (ui, _) = click(ui, &r, "person.a.mute");
    let (ui, _) = update(ui, &r, Event::SetValue { id: "person.a.volume".into(), value: 60.0 });
    let (_ui, out) = click(ui, &r, "person.a.mute");
    assert_eq!(out, vec![Intent::SetPersonVolume { id: "a".into(), percent: 0.0, cdb: -32768 }]);
    let (_, out) = update(vol_tab(), &r, Event::SetValue { id: "person.a.volume".into(), value: 999.0 });
    assert_eq!(out, vec![Intent::SetPersonVolume { id: "a".into(), percent: 200.0, cdb: 600 }], "capped at 200");
}

#[test]
fn level_is_shown_only_while_fresh() {
    let mut r = ready();
    r.voice = Some(voice(true, false));
    r.level = Some(MicLevel { rms_db: -20.0, peak_db: -6.0 });
    r.level_at_ms = Some(T0);
    let t = tree(&r, &UiState::default());
    assert!(node(&t, "voice.meter").enabled);
    assert_eq!(node(&t, "voice.meter").value, Value::Number(-20.0));
    let t = tree(&at(r, T0 + 501), &UiState::default());
    assert!(!node(&t, "voice.meter").enabled && node(&t, "voice.meter").value == Value::None);
}

#[test]
fn mic_test_starts_and_cancels() {
    let r = ready();
    let (_, out) = click(UiState::default(), &r, "voice.test");
    assert_eq!(out, vec![Intent::MicTest { action: TestAction::Start }]);
    let mut run = ready();
    let mut vv = voice(false, false);
    testing(&mut vv, "recording", 0.5, 3.0);
    run.voice = Some(vv);
    let t = tree(&run, &UiState::default());
    assert_eq!(node(&t, "voice.test").label, "Stop test");
    let (_, out) = click(UiState::default(), &run, "voice.test");
    assert_eq!(out, vec![Intent::MicTest { action: TestAction::Cancel }]);
}

fn vol_tab() -> UiState {
    UiState { tab: Tab::Volumes, ..Default::default() }
}

#[test]
fn rule_finite_a_non_number_from_a_slider_emits_nothing() {
    let mut r = ready();
    r.fit = Some(FitInfo { bound: true, ..Default::default() });
    let ui = UiState { tab: Tab::Fit, page: 1, ..Default::default() };
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for id in ["fit.roll", "fit.nudge.along", "fit.nudge.across", "fit.nudge.out"] {
            let (_ui, out) = update(ui.clone(), &r, Event::SetValue { id: id.into(), value: bad });
            assert!(out.is_empty(), "{id} {bad}: {out:?}");
        }
    }
    // a real value still goes out
    let (_ui, out) = update(ui, &r, Event::SetValue { id: "fit.roll".into(), value: 10.0 });
    assert_eq!(out, vec![Intent::FitRoll { deg: 10.0 }]);
}
