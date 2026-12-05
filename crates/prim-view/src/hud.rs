//! The mute hint: a small non-interactive indicator that stays on screen with the menu closed.
//!
//! It appears when the microphone is muted and picks up speech-level input ("you are muted,
//! nobody hears you"), and for a moment when mute changes. The numbers are in `rules.rs`.
//! State lives in `UiState::hud` and moves only on `Event::Tick`; the tree reads it back as a
//! pure function of the time in the reports, so what is shown at any moment is testable
//! without a clock. `kind` is "mute" today; a knock or an invite would be another kind with
//! its own text and the same fields.

use crate::model::*;
use crate::rule;
use crate::rules::*;
use crate::tree::Hud;
use crate::view::{phase, Phase};

/// Can the hint be about the microphone right now: voice answers, its devices are ready.
fn eligible(r: &Reports, ui: &UiState) -> Option<bool> {
    if !ui.settings.mute_hint || !matches!(phase(r), Phase::Ready) {
        return None;
    }
    r.voice.as_ref().map(|v| v.mic)
}

fn fresh_rms(r: &Reports) -> Option<f32> {
    match (&r.level, r.level_at_ms) {
        (Some(l), Some(at)) if r.now_ms.saturating_sub(at) <= LEVEL_FRESH_MS => Some(l.rms_db),
        _ => None,
    }
}

/// Time passes (a tick, about every 100 ms, with the level the host last read).
pub fn tick(ui: &mut UiState, r: &Reports, now: u64) {
    let mic = eligible(r, ui);
    let h = &mut ui.hud;
    // A change of mute shows the hint for a moment (not the first time the state is seen).
    if let Some(m) = mic {
        if let Some(prev) = h.last_mic {
            if prev != m {
                h.pulse = if m { "unmuted" } else { "muted" }.into();
                h.pulse_until_ms = now + HUD_PULSE_MS;
            }
        }
        h.last_mic = Some(m);
    }
    let muted = mic == Some(false) || (!rule!(hud_muted_only) && mic == Some(true));
    let rms = if muted { fresh_rms(r) } else { None };
    let Some(rms) = rms else {
        // Not muted, or no level: no speech to report. The latch drops; the hold and fade finish
        // what was showing only if the microphone is still muted.
        h.above_since = None;
        h.active = false;
        if !muted {
            h.last_loud_ms = None;
        }
        return;
    };
    let threshold = if h.active && rule!(hud_hysteresis) { HUD_OFF_DB } else { HUD_ON_DB };
    if rms > threshold {
        let since = *h.above_since.get_or_insert(now);
        if h.active || now.saturating_sub(since) >= HUD_ATTACK_MS || !rule!(hud_attack) {
            h.active = true;
            h.last_loud_ms = Some(now);
        }
    } else {
        h.above_since = None;
        h.active = false;
    }
}

/// What the hint shows at `r.now_ms`.
pub fn view(r: &Reports, ui: &UiState) -> Hud {
    let mic = eligible(r, ui);
    let h = &ui.hud;
    let speak_end = h.last_loud_ms.map(|t| t + HUD_HOLD_MS);
    let pulse_end = (h.pulse_until_ms > 0).then_some(h.pulse_until_ms);
    // Whichever reason lasts longer owns the hint.
    let (end, reason) = match (speak_end, pulse_end) {
        (Some(s), Some(p)) if p > s => (p, h.pulse.as_str()),
        (Some(s), _) => (s, "speaking_muted"),
        (None, Some(p)) => (p, h.pulse.as_str()),
        (None, None) => (0, ""),
    };
    let now = r.now_ms;
    let opacity = if reason.is_empty() || mic.is_none() {
        0.0
    } else if now <= end {
        1.0
    } else if !rule!(hud_fade) {
        0.0
    } else {
        (1.0 - (now - end) as f64 / HUD_FADE_MS as f64).clamp(0.0, 1.0)
    };
    let text = match reason {
        "speaking_muted" => "You are muted",
        "muted" => "Muted",
        "unmuted" => "Mic on",
        _ => "",
    };
    Hud {
        kind: "mute".into(),
        visible: opacity > 0.0,
        opacity,
        reason: if opacity > 0.0 { reason.into() } else { String::new() },
        text: if opacity > 0.0 { text.into() } else { String::new() },
        // The meter's level is needed while muted, with the menu closed, for this and only this.
        monitor: mic == Some(false),
    }
}
