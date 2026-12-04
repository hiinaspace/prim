//! Reading the voice client's live microphone level (`voice.levels`, beside `room.sock`).
//!
//! The voice process rewrites a 32-byte file 20 times a second, one reading per ~50 ms window
//! and measured before the mute gate (so it moves while muted whenever a stream is open).
//! Reading it costs the voice process nothing and the room daemon nothing: it is the smooth
//! stream; the session's status carries the same reading coarsely at the 0.5 s poll. The
//! file is `b"LVL1"`, then little-endian: `seq u32` (changes on every write), `peak f32`,
//! `rms f32` (linear, 1.0 = full scale), `clips u32`, `out_peak f32`, `flags u32` (bit 0: a
//! microphone stream is delivering samples; when clear `peak` and `rms` are zeros that mean
//! nothing), and 4 unused bytes.

use std::os::unix::fs::FileExt;
use std::path::Path;

/// The floor of the dBFS scale: what digital silence reads.
pub const DB_FLOOR: f32 = -100.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// Increments on every write; unchanged for a while means the writer is gone.
    pub seq: u32,
    /// A microphone stream is delivering samples. False: no meter (absent, not silent).
    pub present: bool,
    pub peak: f32,
    pub rms: f32,
}

impl Reading {
    pub fn rms_db(&self) -> f32 {
        to_dbfs(self.rms)
    }

    pub fn peak_db(&self) -> f32 {
        to_dbfs(self.peak)
    }
}

pub fn to_dbfs(lin: f32) -> f32 {
    if lin <= 1e-5 {
        DB_FLOOR
    } else {
        (20.0 * lin.log10()).max(DB_FLOOR)
    }
}

/// The newest reading, or `None` when the file does not exist or is not a levels file.
pub fn read(path: &Path) -> Option<Reading> {
    let f = std::fs::File::open(path).ok()?;
    let mut b = [0u8; 32];
    f.read_exact_at(&mut b, 0).ok()?;
    parse(&b)
}

pub fn parse(b: &[u8; 32]) -> Option<Reading> {
    if &b[0..4] != b"LVL1" {
        return None;
    }
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    Some(Reading {
        seq: u(4),
        peak: f32::from_bits(u(8)),
        rms: f32::from_bits(u(12)),
        present: u(24) & 1 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(seq: u32, peak: f32, rms: f32, flags: u32) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0..4].copy_from_slice(b"LVL1");
        b[4..8].copy_from_slice(&seq.to_le_bytes());
        b[8..12].copy_from_slice(&peak.to_bits().to_le_bytes());
        b[12..16].copy_from_slice(&rms.to_bits().to_le_bytes());
        b[24..28].copy_from_slice(&flags.to_le_bytes());
        b
    }

    #[test]
    fn the_flag_decides_between_a_level_and_no_meter() {
        let r = parse(&file(3, 0.5, 0.25, 1)).unwrap();
        assert!(r.present && r.seq == 3);
        assert!((r.peak_db() - -6.02).abs() < 0.01 && (r.rms_db() - -12.04).abs() < 0.01);
        let r = parse(&file(4, 0.0, 0.0, 0)).unwrap();
        assert!(!r.present, "zeros with the flag clear are an absent meter, not a quiet one");
        assert_eq!(r.rms_db(), DB_FLOOR);
        assert!(parse(&[0u8; 32]).is_none());
    }
}
