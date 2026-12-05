// SPDX-License-Identifier: Unlicense
//! What the voice menu shows of the audio devices and gains: the device lists, the
//! selection, the gains and a notice. Voice publishes it (`audio-state.json`, see
//! `prim_voice::devstate`); the session passes it on in its voice state.
//!
//! The slider curve lives here too ([`percent_to_cdb`]): one place decides what a slider
//! position means, so the menu, `prim ctl` and the tests agree.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A gain of "off" on the wire and in the files (`prim_voice::gains::SILENT`).
pub const SILENT: i32 = i16::MIN as i32;
/// The slider's top (+6 dB) and unity.
pub const MAX_PERCENT: u32 = 200;
pub const UNITY_PERCENT: u32 = 100;

/// Slider position (0..=200) to hundredths of a dB.
///
/// 0 is silent. 1..=100 is amplitude-linear (the position is the gain: 50 is -6.0 dB, 10 is
/// -20 dB, 1 is -40 dB), 100 is unity. 101..=200 adds 0.06 dB a step, up to +6 dB.
pub fn percent_to_cdb(p: u32) -> i32 {
    match p {
        0 => SILENT,
        1..=100 => (2000.0 * (p as f64 / 100.0).log10()).round() as i32,
        _ => (p.min(MAX_PERCENT) as i32 - 100) * 6,
    }
}

/// The slider position nearest a gain (the inverse of [`percent_to_cdb`]).
pub fn cdb_to_percent(c: i32) -> u32 {
    if c <= -4500 {
        0
    } else if c <= 0 {
        ((100.0 * 10f64.powf(c as f64 / 2000.0)).round() as u32).clamp(1, 100)
    } else {
        (100 + (c as f64 / 6.0).round() as u32).min(MAX_PERCENT)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AudioDevice {
    /// Stable across restarts (the backend's id).
    pub id: String,
    /// What a person reads.
    pub name: String,
    /// This is what "system default" means right now.
    #[serde(default)]
    pub default: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AudioChoice {
    /// The chosen device's id; `None`: the system default.
    #[serde(default)]
    pub selected: Option<String>,
    /// The device really in use (its display name); empty before it opens.
    #[serde(default)]
    pub active: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AudioState {
    #[serde(default)]
    pub inputs: Vec<AudioDevice>,
    #[serde(default)]
    pub outputs: Vec<AudioDevice>,
    #[serde(default)]
    pub input: AudioChoice,
    #[serde(default)]
    pub output: AudioChoice,
    /// Master gain on received voice, hundredths of a dB ([`SILENT`]: off).
    #[serde(default)]
    pub voice_cdb: i32,
    /// Gain per member (key in hex), hundredths of a dB; members at unity are absent.
    #[serde(default)]
    pub people: BTreeMap<String, i32>,
    /// Something the menu should say about the devices (a switch that failed, a saved
    /// device that is not connected); empty when there is nothing.
    #[serde(default)]
    pub notice: String,
    /// Bumped each time a device switch settles.
    #[serde(default)]
    pub seq: u32,
}

impl AudioState {
    /// Read voice's state file; `None` if it is missing, unreadable or older than `max_age`.
    pub fn read(path: &std::path::Path, max_age: std::time::Duration) -> Option<AudioState> {
        let age = std::fs::metadata(path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
        if age > max_age {
            return None;
        }
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_anchors() {
        assert_eq!(percent_to_cdb(0), SILENT);
        assert_eq!(percent_to_cdb(100), 0);
        assert_eq!(percent_to_cdb(50), -602);
        assert_eq!(percent_to_cdb(10), -2000);
        assert_eq!(percent_to_cdb(1), -4000);
        assert_eq!(percent_to_cdb(150), 300);
        assert_eq!(percent_to_cdb(200), 600);
        assert_eq!(percent_to_cdb(999), 600);
    }

    #[test]
    fn curve_round_trips_and_is_monotonic() {
        let mut last = i32::MIN;
        for p in 0..=MAX_PERCENT {
            let c = percent_to_cdb(p);
            assert!(c > last, "{p}");
            last = c;
            assert_eq!(cdb_to_percent(c), p, "{p} -> {c}");
        }
    }

    #[test]
    fn state_tolerates_missing_fields() {
        let s: AudioState = serde_json::from_str(r#"{"inputs":[{"id":"a","name":"A"}]}"#).unwrap();
        assert_eq!(s.inputs[0].id, "a");
        assert_eq!(s.voice_cdb, 0);
    }
}
