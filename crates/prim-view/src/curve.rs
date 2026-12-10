//! What a volume slider position means, in hundredths of a dB (the unit voice keeps).
//!
//! The same curve as `prim_client::audiostate` (a drift test keeps them equal); this crate has
//! no dependency on the owners.
//!
//! 0 is silent. 1..=100 is amplitude-linear (the position is the gain: 50 is -6.0 dB, 10 is
//! -20 dB), 100 is unity. 101..=200 adds 0.06 dB a step, up to +6 dB.

/// A gain of "off" (`i16::MIN`).
pub const SILENT: i32 = i16::MIN as i32;

pub fn percent_to_cdb(p: u32) -> i32 {
    match p {
        0 => SILENT,
        1..=100 => (2000.0 * (p as f64 / 100.0).log10()).round() as i32,
        _ => (p.min(200) as i32 - 100) * 6,
    }
}

pub fn cdb_to_percent(c: i32) -> u32 {
    if c <= -4500 {
        0
    } else if c <= 0 {
        ((100.0 * 10f64.powf(c as f64 / 2000.0)).round() as u32).clamp(1, 100)
    } else {
        (100 + (c as f64 / 6.0).round() as u32).min(200)
    }
}
