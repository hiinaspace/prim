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
    (phase_field) => { !cfg!(feature = "mutant-phase-field") };
}
