// SPDX-License-Identifier: Unlicense
//! Receive-side voice gains: one master gain over everyone's voice and one gain per remote
//! member. Values are hundredths of a dB ("cdb"); [`SILENT`] is off. Unity is 0. The range
//! is -45 dB..+6 dB: below -45 dB a gain is silence, above +6 dB it is held at +6 dB.
//!
//! Boost is made safe by [`soft_limit`] on the summed voice mix (it only acts above 0.8
//! full scale, and the mixer skips it entirely while nothing is boosted). The gains touch
//! the voice mix only: the loopback test and media play outside them.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::RwLock;

pub const SILENT: i32 = i16::MIN as i32;
pub const MIN_CDB: i32 = -4500;
pub const MAX_CDB: i32 = 600;

/// Force a requested gain into the range: silence below the floor, +6 dB at most.
pub fn clamp_cdb(c: i32) -> i32 {
    if c <= MIN_CDB {
        SILENT
    } else {
        c.min(MAX_CDB)
    }
}

/// Linear amplitude of a gain.
pub fn linear(cdb: i32) -> f32 {
    if cdb <= MIN_CDB {
        0.0
    } else {
        10f32.powf(cdb as f32 / 2000.0)
    }
}

/// Knee-and-tanh limiter: identity up to 0.8, then approaches 1.0 smoothly (never above).
pub fn soft_limit(x: f32) -> f32 {
    const K: f32 = 0.8;
    let a = x.abs();
    if a <= K {
        x
    } else {
        x.signum() * (K + (1.0 - K) * ((a - K) / (1.0 - K)).tanh())
    }
}

pub struct Gains {
    voice: AtomicI32,
    people: RwLock<BTreeMap<String, i32>>,
    /// Bumped on every change, so the mixer can refresh its copy cheaply.
    version: AtomicU64,
}

impl Gains {
    pub fn new(voice_cdb: i32, people: &BTreeMap<String, i32>) -> Gains {
        Gains {
            voice: AtomicI32::new(clamp_cdb(voice_cdb)),
            people: RwLock::new(people.iter().map(|(k, v)| (k.clone(), clamp_cdb(*v))).filter(|(_, v)| *v != 0).collect()),
            version: AtomicU64::new(1),
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn voice_cdb(&self) -> i32 {
        self.voice.load(Ordering::Relaxed)
    }

    pub fn set_voice(&self, cdb: i32) {
        self.voice.store(clamp_cdb(cdb), Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    /// `key` is the member's key in hex. Unity removes the entry.
    pub fn set_person(&self, key: &str, cdb: i32) {
        let c = clamp_cdb(cdb);
        let mut g = self.people.write().unwrap_or_else(|e| e.into_inner());
        if c == 0 {
            g.remove(key);
        } else {
            g.insert(key.to_string(), c);
        }
        drop(g);
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    pub fn people_cdb(&self) -> BTreeMap<String, i32> {
        self.people.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn person_cdb(&self, key: &str) -> i32 {
        self.people.read().unwrap_or_else(|e| e.into_inner()).get(key).copied().unwrap_or(0)
    }

    /// Whether anything is boosted (the limiter is needed).
    pub fn boosting(&self) -> bool {
        self.voice_cdb() > 0 || self.people.read().unwrap_or_else(|e| e.into_inner()).values().any(|v| *v > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_and_linear() {
        assert_eq!(clamp_cdb(0), 0);
        assert_eq!(clamp_cdb(5000), MAX_CDB);
        assert_eq!(clamp_cdb(-4600), SILENT);
        assert_eq!(clamp_cdb(SILENT), SILENT);
        assert_eq!(linear(SILENT), 0.0);
        assert!((linear(0) - 1.0).abs() < 1e-6);
        assert!((linear(-600) - 0.5012).abs() < 1e-3);
        assert!((linear(600) - 1.9953).abs() < 1e-3);
    }

    #[test]
    fn limiter_is_identity_below_the_knee_and_bounded_above() {
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-0.8), -0.8);
        for x in [0.9f32, 1.0, 2.0, 8.0, -3.0] {
            let y = soft_limit(x);
            assert!(y.abs() <= 1.0 && y.abs() > 0.8, "{x} -> {y}");
            assert_eq!(y.signum(), x.signum());
        }
        assert!(soft_limit(1.0) > soft_limit(0.9));
    }

    #[test]
    fn people_keep_non_unity_only() {
        let g = Gains::new(0, &BTreeMap::new());
        let v0 = g.version();
        g.set_person("ab", -600);
        assert_eq!(g.person_cdb("ab"), -600);
        g.set_person("ab", 0);
        assert!(g.people_cdb().is_empty());
        assert!(g.version() > v0);
        g.set_voice(900);
        assert_eq!(g.voice_cdb(), MAX_CDB);
        assert!(g.boosting());
    }
}
