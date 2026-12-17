//! The mute hint: shown when muted and the microphone hears speech-level input, faded out after,
//! never when unmuted (except for the moment after a change of mute), and not by a breath.
//! Time here is the host's tick clock at 100 ms, the level a fresh reading each tick (20 Hz in life).

mod common;
use common::*;
use prim_view::dump::hud_line;
use prim_view::rules::*;
use prim_view::*;

/// Run ticks of 100 ms from `from` for `ms`, the level held at `db` (None: no level), the
/// microphone `mic`. Returns the state and the tree at the end.
fn run(mut ui: UiState, from: u64, ms: u64, mic: bool, db: Option<f32>) -> (UiState, Reports) {
    let mut r = ready();
    r.voice = Some(voice(mic, false));
    let mut t = from;
    while t < from + ms {
        t += 100;
        r.now_ms = t;
        r.voice_at_ms = Some(t);
        r.level = db.map(|d| MicLevel { rms_db: d, peak_db: d + 6.0 });
        r.level_at_ms = db.map(|_| t);
        ui = update(ui, &r, Event::Tick { now_ms: t }).0;
    }
    (ui, r)
}

fn hud(r: &Reports, ui: &UiState) -> Hud {
    view(r, ui).hud
}

const T: u64 = T0;

#[test]
fn rule_hud_speech_while_muted_shows_it() {
    let (ui, r) = run(UiState::default(), T, 1000, false, Some(-25.0));
    let h = hud(&r, &ui);
    assert!(h.visible && h.opacity == 1.0 && h.reason == "speaking_muted" && h.text == "You are muted", "{h:?}");
    assert_eq!(hud_line(&h), "hud|mute|1|1.00|speaking_muted|You are muted");
}

#[test]
fn rule_hud_fades_out_after_the_speech_stops() {
    let (ui, r) = run(UiState::default(), T, 1000, false, Some(-25.0));
    let (ui, r) = run(ui, r.now_ms, HUD_HOLD_MS, false, None);
    assert_eq!(hud(&r, &ui).opacity, 1.0, "held through the hold time");
    let (ui2, r2) = run(ui.clone(), r.now_ms, HUD_FADE_MS / 2, false, None);
    let mid = hud(&r2, &ui2).opacity;
    assert!(mid > 0.0 && mid < 1.0, "fading: {mid}");
    let (ui3, r3) = run(ui, r.now_ms, HUD_FADE_MS + 100, false, None);
    let h = hud(&r3, &ui3);
    assert!(!h.visible && h.opacity == 0.0 && h.text.is_empty() && h.reason.is_empty(), "{h:?}");
}

#[test]
fn rule_hud_never_for_speech_while_unmuted() {
    let (ui, r) = run(UiState::default(), T, 2000, true, Some(-20.0));
    assert!(!hud(&r, &ui).visible);
    let mut ui = ui;
    // and a muted microphone's hint ends when it is unmuted: the pulse says so, not the speech
    let (ui2, r2) = run(std::mem::take(&mut ui), r.now_ms, 100, false, Some(-20.0));
    let _ = (ui2, r2);
}

#[test]
fn rule_hud_a_breath_or_a_click_does_not_show_it() {
    // below the on-threshold, however long
    let (ui, r) = run(UiState::default(), T, 5000, false, Some(HUD_ON_DB - 3.0));
    assert!(!hud(&r, &ui).visible, "a quiet room");
    // a loud blip shorter than the attack time
    let (ui, r) = run(UiState::default(), T, 100, false, Some(-20.0));
    let (ui, r) = run(ui, r.now_ms, 300, false, Some(-70.0));
    assert!(!hud(&r, &ui).visible, "a single loud frame: {:?}", hud(&r, &ui));
}

#[test]
fn rule_hud_attack_needs_the_level_to_stay_up() {
    let (ui, r) = run(UiState::default(), T, 100, false, Some(-20.0));
    assert!(!hud(&r, &ui).visible, "not yet");
    let (ui, r) = run(ui, r.now_ms, HUD_ATTACK_MS + 100, false, Some(-20.0));
    assert!(hud(&r, &ui).visible, "after the attack time");
}

#[test]
fn rule_hud_hysteresis_a_dip_between_the_thresholds_does_not_flicker() {
    let (ui, r) = run(UiState::default(), T, 1000, false, Some(-25.0));
    // Speech dips to between the off and on thresholds: it stays held on, no hold timer running.
    let mid = (HUD_ON_DB + HUD_OFF_DB) / 2.0;
    let (ui, r) = run(ui, r.now_ms, 3000, false, Some(mid));
    assert_eq!(hud(&r, &ui).opacity, 1.0, "still on after 3 s in the dip");
    // Below the off threshold it lets go.
    let (ui, r) = run(ui, r.now_ms, HUD_HOLD_MS + HUD_FADE_MS + 200, false, Some(HUD_OFF_DB - 3.0));
    assert!(!hud(&r, &ui).visible);
}

#[test]
fn rule_hud_a_change_of_mute_shows_it_for_a_moment() {
    let (ui, r) = run(UiState::default(), T, 500, false, None);
    assert!(!hud(&r, &ui).visible, "the first state seen is not a change");
    let (ui, r) = run(ui, r.now_ms, 100, true, None);
    let h = hud(&r, &ui);
    assert!(h.visible && h.reason == "unmuted" && h.text == "Mic on", "{h:?}");
    let (ui, r) = run(ui, r.now_ms, HUD_PULSE_MS + HUD_FADE_MS + 100, true, None);
    assert!(!hud(&r, &ui).visible, "gone again");
    let (ui, r) = run(ui, r.now_ms, 100, false, None);
    let h = hud(&r, &ui);
    assert!(h.visible && h.reason == "muted" && h.text == "Muted", "{h:?}");
}

#[test]
fn rule_hud_unmuting_drops_the_speech_hint_at_once() {
    let (ui, r) = run(UiState::default(), T, 1000, false, Some(-25.0));
    let (ui, r) = run(ui, r.now_ms, 100, true, Some(-25.0));
    let h = hud(&r, &ui);
    assert_eq!(h.reason, "unmuted", "{h:?}");
}

#[test]
fn the_hint_wants_the_level_only_while_muted_and_ready_and_enabled() {
    let (ui, r) = run(UiState::default(), T, 200, false, None);
    assert!(hud(&r, &ui).monitor);
    let (ui2, r2) = run(UiState::default(), T, 200, true, None);
    assert!(!hud(&r2, &ui2).monitor, "live: the microphone is open already");
    let mut off = ui.clone();
    off.settings.mute_hint = false;
    assert!(!hud(&r, &off).monitor && !hud(&r, &off).visible, "the setting is off");
    let mut gone = r.clone();
    gone.voice = None;
    assert!(!hud(&gone, &ui).monitor, "voice is not answering");
    let mut dev = r.clone();
    dev.voice = Some(not_open(false, "device_error", "no device"));
    assert!(!hud(&dev, &ui).monitor);
}

#[test]
fn the_hint_sends_no_intent_and_leaves_the_layout_alone() {
    let (ui0, r0) = run(UiState::default(), T, 100, false, None);
    let mut ui = ui0.clone();
    let mut r = r0.clone();
    for i in 0..30 {
        r.now_ms += 100;
        r.voice_at_ms = Some(r.now_ms);
        r.level = Some(MicLevel { rms_db: -20.0, peak_db: -12.0 });
        r.level_at_ms = Some(r.now_ms);
        let (u, out) = update(ui, &r, Event::Tick { now_ms: r.now_ms });
        ui = u;
        assert!(out.is_empty(), "tick {i} sent {out:?}");
    }
    assert!(hud(&r, &ui).visible);
    assert_eq!(view(&r0, &ui0).slot_signature(), view(&r, &ui).slot_signature(), "the panel does not move");
}
