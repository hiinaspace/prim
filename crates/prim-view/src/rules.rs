//! The rules that came out of VOICE.md "Known limits", each switchable off for the red check.
//!
//! `rule!(name)` is true unless the crate is built with feature `mutant-<name>`. Production
//! builds never enable those features.

/// An unconfirmed request is withdrawn after this long (the session's CONFIRM, 1.5 s).
pub const WITHDRAW_AFTER_MS: u64 = 1500;
/// A voice report older than this is no report at all.
pub const STALE_AFTER_MS: u64 = 2000;
/// A level older than this is not shown (levels arrive at about 20 Hz).
pub const LEVEL_FRESH_MS: u64 = 500;
/// How long a one-off notice (withdrawn, refused, explained) stays.
pub const NOTICE_MS: u64 = 4000;
/// After a volume is moved here, voice's report of it is not taken over the slider for this long
/// (the report trails the drag by about a second).
pub const GAIN_HOLD_MS: u64 = 2500;
/// The most characters of a device name the select shows; the full name stays in the options.
pub const NAME_MAX: usize = 26;

/// The mute hint: a muted microphone shows the hint once the level has stayed above `HUD_ON_DB` for
/// `HUD_ATTACK_MS` (a breath or a click does not), keeps showing while it stays above `HUD_OFF_DB`
/// (the 6 dB between the two is the hysteresis), holds `HUD_HOLD_MS` after the last loud frame,
/// then fades out over `HUD_FADE_MS`. A change of mute shows it for `HUD_PULSE_MS` the same way.
pub const HUD_ON_DB: f32 = -40.0;
pub const HUD_OFF_DB: f32 = -46.0;
pub const HUD_ATTACK_MS: u64 = 120;
pub const HUD_HOLD_MS: u64 = 800;
pub const HUD_FADE_MS: u64 = 600;
pub const HUD_PULSE_MS: u64 = 1500;

#[macro_export]
macro_rules! rule {
    (inflight) => { !cfg!(feature = "mutant-inflight") };
    (latest) => { !cfg!(feature = "mutant-latest") };
    (stale_reply) => { !cfg!(feature = "mutant-stale-reply") };
    (optimistic) => { !cfg!(feature = "mutant-optimistic") };
    (withdraw) => { !cfg!(feature = "mutant-withdraw") };
    (stale_snapshot) => { !cfg!(feature = "mutant-stale-snapshot") };
    (reason) => { !cfg!(feature = "mutant-reason") };
    (slots) => { !cfg!(feature = "mutant-slots") };
    (paging) => { !cfg!(feature = "mutant-paging") };
    (mute_unavailable) => { !cfg!(feature = "mutant-mute-unavailable") };
    (monitor) => { !cfg!(feature = "mutant-monitor") };
    (unwired) => { !cfg!(feature = "mutant-unwired") };
    (opaque) => { !cfg!(feature = "mutant-opaque") };
    (room_pages) => { !cfg!(feature = "mutant-room-pages") };
    (hud_hysteresis) => { !cfg!(feature = "mutant-hud-hysteresis") };
    (hud_attack) => { !cfg!(feature = "mutant-hud-attack") };
    (hud_muted_only) => { !cfg!(feature = "mutant-hud-muted-only") };
    (hud_fade) => { !cfg!(feature = "mutant-hud-fade") };
    (adopt_hold) => { !cfg!(feature = "mutant-adopt-hold") };
    (clip) => { !cfg!(feature = "mutant-clip") };
    (fit_height_waits) => { !cfg!(feature = "mutant-fit-height-live") };
    (finite) => { !cfg!(feature = "mutant-finite") };
    (phase_field) => { !cfg!(feature = "mutant-phase-field") };
}
