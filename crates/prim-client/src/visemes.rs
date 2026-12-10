//! The local mouth: the voice client's viseme weights for the microphone (`voice.visemes`, beside
//! `room.sock`), the way `levels` carries the meter.
//!
//! `prim voice` runs the viseme evaluator over the samples it is about to send (after the mute gate,
//! so a muted microphone has a closed mouth) and rewrites a 72-byte file about every 10 ms:
//! `b"VIS1"`, then little-endian `seq u32` (changes on every write), `flags u32` (bit 0: the
//! evaluator is analysing a live microphone; clear: the mouth is closed and the weights are zeros)
//! and 15 `f32` weights in `room_core::voice::VISEME_ORDER` (sil, PP, FF, TH, DD, kk, CH, SS, nn,
//! RR, aa, E, ih, oh, ou), each 0..=1. The window reads it every frame. A file nobody has written
//! to lately is a closed mouth, whatever it says (the writer died, or the microphone was muted).

use std::path::Path;
use std::time::Duration;

pub const MAGIC: &[u8; 4] = b"VIS1";
pub const LEN: usize = 72;
pub const COUNT: usize = 15;
/// Bit 0 of the flags word.
pub const LIVE: u32 = 1;
/// A reading older than this is a closed mouth. The writer rewrites at 100 Hz while it hears
/// the microphone, so this is a dozen missed writes; the game's own mouth smoothing is slower.
pub const FRESH_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub seq: u32,
    /// The evaluator is analysing a live microphone. False: closed mouth, `weights` are zeros.
    pub live: bool,
    pub weights: [f32; COUNT],
}

pub fn encode(seq: u32, live: bool, weights: &[f32; COUNT]) -> [u8; LEN] {
    let mut b = [0u8; LEN];
    b[0..4].copy_from_slice(MAGIC);
    b[4..8].copy_from_slice(&seq.to_le_bytes());
    b[8..12].copy_from_slice(&(if live { LIVE } else { 0 }).to_le_bytes());
    for (i, w) in weights.iter().enumerate() {
        b[12 + 4 * i..16 + 4 * i].copy_from_slice(&w.to_bits().to_le_bytes());
    }
    b
}

pub fn parse(b: &[u8; LEN]) -> Option<Reading> {
    if &b[0..4] != MAGIC {
        return None;
    }
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let live = u(8) & LIVE != 0;
    let mut weights = [0f32; COUNT];
    if live {
        for (i, w) in weights.iter_mut().enumerate() {
            let v = f32::from_bits(u(12 + 4 * i));
            *w = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        }
    }
    Some(Reading { seq: u(4), live, weights })
}

/// Is a file last written `age` ago fresh enough to believe?
pub fn is_fresh(age: Duration) -> bool {
    age.as_millis() as u64 <= FRESH_MS
}

/// The newest reading, or `None` when the file does not exist or is not a visemes file. A stale
/// one reads as a closed mouth.
pub fn read(path: &Path) -> Option<Reading> {
    let f = std::fs::File::open(path).ok()?;
    let mut b = [0u8; LEN];
    prim_sys::fs::read_exact_at(&f, &mut b, 0).ok()?;
    let mut r = parse(&b)?;
    let age = f
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .unwrap_or_default();
    if !is_fresh(age) {
        r.live = false;
        r.weights = [0.0; COUNT];
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_round_trips_and_a_closed_mouth_is_zeros() {
        let mut w = [0f32; COUNT];
        w[10] = 0.75;
        w[0] = 0.1;
        let r = parse(&encode(7, true, &w)).unwrap();
        assert!(r.live && r.seq == 7 && r.weights == w);
        let r = parse(&encode(8, false, &w)).unwrap();
        assert!(!r.live && r.weights == [0.0; COUNT], "not live: the weights mean nothing");
        assert!(parse(&[0u8; LEN]).is_none());
    }

    #[test]
    fn weights_outside_zero_to_one_or_not_finite_are_made_safe() {
        let mut w = [0f32; COUNT];
        w[1] = f32::NAN;
        w[2] = 7.0;
        w[3] = -3.0;
        let r = parse(&encode(1, true, &w)).unwrap();
        assert_eq!((r.weights[1], r.weights[2], r.weights[3]), (0.0, 1.0, 0.0));
    }

    #[test]
    fn a_file_nobody_wrote_lately_is_a_closed_mouth() {
        let dir = std::env::temp_dir().join(format!("prim-visemes-fresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("voice.visemes");
        let mut w = [0f32; COUNT];
        w[10] = 0.9;
        std::fs::write(&p, encode(9, true, &w)).unwrap();
        let r = read(&p).unwrap();
        assert!(r.live && r.weights[10] == 0.9, "just written: believed");
        let old = std::time::SystemTime::now() - Duration::from_secs(30);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
        let r = read(&p).unwrap();
        assert!(!r.live && r.weights == [0.0; COUNT], "a dead writer's last mouth is not a mouth");
        std::fs::remove_dir_all(&dir).ok();
    }
}
