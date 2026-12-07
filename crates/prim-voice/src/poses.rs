//! Where every talker is (round V1): the heads in the room's `member/*/pose` records.
//!
//! The room window's Godot client publishes its head at about 20 Hz as a live record
//! (`prim_client::pose`, room frame, Godot convention). This process reads those records
//! over `room.sock` like any other room client and keeps a short history per member. The
//! mixer asks [`PoseBook::head_at`] for the head a talker's avatar is drawn at: 100 ms in
//! the past and interpolated between the two samples around that moment, the same rule the
//! avatars use, so what you hear comes from the sphere you see. A member with no fresh
//! record (no Godot, a crashed one, a stopped one) has no head here and the mixer uses their
//! fixed seat instead.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use prim_client::transport::LocalTransport;
use prim_client::wire::{unb64, Event, UpdateJson};
use prim_client::{pose, Client, ClientEvent};
use room_core::ids::Key;

use crate::clock::mono_us;
use crate::shared::Shared;

/// How far behind the newest sample a head is read: one and a half periods of the 20 Hz
/// record, as in `client/avatar/avatar.gd` (`BUFFER_S`).
pub const RENDER_DELAY_US: u64 = 100_000;
/// A record this old is not a live avatar any more (`avatar_manager.gd` `STALE_S`).
pub const STALE_US: u64 = 2_000_000;
const KEEP: usize = 16;

#[derive(Default)]
pub struct PoseBook {
    map: Mutex<HashMap<Key, VecDeque<(u64, [f32; 3])>>>,
    /// Test-only fault (`--test-keep-last-pose`): stale or removed records are not forgotten.
    keep_last: AtomicBool,
}

impl PoseBook {
    /// A head sample for `k`, received at `t_us` (`mono_us`).
    pub fn push(&self, k: Key, t_us: u64, head: [f32; 3]) {
        let mut m = self.map.lock().unwrap();
        let q = m.entry(k).or_default();
        // A sample not newer than the last (a duplicate delivery) adds nothing.
        if q.back().is_some_and(|(t, _)| *t >= t_us) {
            return;
        }
        q.push_back((t_us, head));
        while q.len() > KEEP {
            q.pop_front();
        }
    }

    pub fn set_keep_last(&self, on: bool) {
        self.keep_last.store(on, Ordering::Relaxed);
    }

    pub fn remove(&self, k: &Key) {
        if self.keep_last.load(Ordering::Relaxed) {
            return;
        }
        self.map.lock().unwrap().remove(k);
    }

    pub fn clear(&self) {
        self.map.lock().unwrap().clear();
    }

    /// The head `k`'s avatar is drawn at `now_us`, or None when `k` has no fresh record.
    pub fn head_at(&self, k: &Key, now_us: u64) -> Option<[f32; 3]> {
        let m = self.map.lock().unwrap();
        sample_with(m.get(k)?, now_us, self.keep_last.load(Ordering::Relaxed))
    }

    /// Like `head_at` for the audio thread: never waits. `None` means the writer holds the
    /// map this instant (the caller reuses what it last had); `Some(None)` means no fresh record.
    pub fn try_head_at(&self, k: &Key, now_us: u64) -> Option<Option<[f32; 3]>> {
        let m = self.map.try_lock().ok()?;
        Some(m.get(k).and_then(|q| sample_with(q, now_us, self.keep_last.load(Ordering::Relaxed))))
    }

    /// Members that currently have a fresh record.
    pub fn tracked(&self, now_us: u64) -> usize {
        let m = self.map.lock().unwrap();
        m.values().filter(|q| sample(q, now_us).is_some()).count()
    }
}

/// The interpolated head at `now - RENDER_DELAY_US`, clamped to the samples held (no
/// extrapolation); None when the newest sample is stale.
pub fn sample(q: &VecDeque<(u64, [f32; 3])>, now_us: u64) -> Option<[f32; 3]> {
    sample_with(q, now_us, false)
}

fn sample_with(q: &VecDeque<(u64, [f32; 3])>, now_us: u64, ignore_stale: bool) -> Option<[f32; 3]> {
    let (t_last, last) = *q.back()?;
    if !ignore_stale && now_us.saturating_sub(t_last) > STALE_US {
        return None;
    }
    let at = now_us.saturating_sub(RENDER_DELAY_US);
    let (t_first, first) = *q.front()?;
    if at <= t_first {
        return Some(first);
    }
    if at >= t_last {
        return Some(last);
    }
    let i = q.iter().position(|(t, _)| *t >= at)?;
    let (t1, p1) = q[i];
    let (t0, p0) = q[i - 1];
    let f = (at - t0) as f32 / (t1 - t0).max(1) as f32;
    Some([
        p0[0] + (p1[0] - p0[0]) * f,
        p0[1] + (p1[1] - p0[1]) * f,
        p0[2] + (p1[2] - p0[2]) * f,
    ])
}

fn path_member(path: &str) -> Option<&str> {
    let mut it = path.split('/');
    match (it.next(), it.next(), it.next(), it.next()) {
        (Some("member"), Some(id), Some("pose"), None) => Some(id),
        _ => None,
    }
}

/// Subscribe to `member/*/pose` on `room_socket` (reconnecting by itself) and feed the book.
pub fn spawn(sh: Arc<Shared>, room_socket: std::path::PathBuf) -> Result<std::thread::JoinHandle<()>> {
    Ok(std::thread::Builder::new()
        .name("voice-poses".into())
        .spawn(move || {
            let mut client = Client::start(LocalTransport::new(room_socket));
            let sub = client.subscribe("member/*/pose").ok();
            let me = sh.self_key.hex();
            while !sh.is_shutdown() {
                let Some(ev) = client.recv_timeout(Duration::from_millis(100)) else {
                    continue;
                };
                match ev {
                    // A fresh connection replays the snapshot: start from nothing.
                    ClientEvent::Connected | ClientEvent::Disconnected => {
                        sh.poses.clear();
                        sh.stats.bump("pose_resets");
                    }
                    ClientEvent::Event(Event::Updates { sub: s, updates }) if Some(s) == sub => {
                        for u in updates {
                            match u {
                                UpdateJson::Reset => {
                                    sh.poses.clear();
                                    sh.stats.bump("pose_resets");
                                }
                                UpdateJson::Value { path, writer, value, .. } => {
                                    if path_member(&path).is_none() || writer == me {
                                        continue;
                                    }
                                    let t = mono_us();
                                    let rec = unb64(&value).ok().and_then(|b| pose::decode(&b).ok());
                                    match (Key::from_hex(&writer), rec) {
                                        (Some(k), Some(c)) => {
                                            sh.poses.push(k, t, c.head.pos);
                                            sh.stats.bump("pose_records");
                                        }
                                        _ => sh.stats.bump("pose_records_bad"),
                                    }
                                }
                                UpdateJson::Removed { path } => {
                                    if let Some(k) = path_member(&path).and_then(Key::from_hex) {
                                        sh.poses.remove(&k);
                                    }
                                }
                                UpdateJson::SnapshotDone => {}
                            }
                        }
                    }
                    ClientEvent::Event(Event::Member { key, what })
                        if matches!(what.as_str(), "offline" | "removed") =>
                    {
                        if let Some(k) = Key::from_hex(&key) {
                            sh.poses.remove(&k);
                        }
                    }
                    _ => {}
                }
            }
            client.close();
        })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(v: &[(u64, f32)]) -> VecDeque<(u64, [f32; 3])> {
        v.iter().map(|(t, x)| (*t, [*x, 1.6, 0.0])).collect()
    }

    #[test]
    fn interpolates_one_period_behind() {
        // Samples every 50 ms moving 0.1 m each: at now = 1_000_000 the head is read at 900_000.
        let b = q(&[(850_000, 0.0), (900_000, 0.1), (950_000, 0.2), (1_000_000, 0.3)]);
        let h = sample(&b, 1_000_000).unwrap();
        assert!((h[0] - 0.1).abs() < 1e-6, "{h:?}");
        let h = sample(&b, 1_025_000).unwrap();
        assert!((h[0] - 0.15).abs() < 1e-6, "{h:?}");
    }

    #[test]
    fn clamps_instead_of_extrapolating_and_expires() {
        let b = q(&[(1_000_000, 0.0), (1_050_000, 0.1)]);
        // Before the first sample is old enough: the first sample.
        assert_eq!(sample(&b, 1_020_000).unwrap()[0], 0.0);
        // Past the newest by more than the delay: the newest, not beyond it.
        assert_eq!(sample(&b, 1_500_000).unwrap()[0], 0.1);
        // Stale after STALE_US.
        assert!(sample(&b, 1_050_000 + STALE_US + 1).is_none());
        assert!(sample(&VecDeque::new(), 1).is_none());
    }

    #[test]
    fn book_ignores_duplicates_and_forgets() {
        let book = PoseBook::default();
        let k = Key([7; 32]);
        book.push(k, 100, [1.0, 1.6, 0.0]);
        book.push(k, 100, [9.0, 1.6, 0.0]);
        assert_eq!(book.head_at(&k, 100).unwrap()[0], 1.0);
        book.remove(&k);
        assert!(book.head_at(&k, 100).is_none());
    }

    #[test]
    fn the_audio_side_never_waits_for_the_writer() {
        let book = PoseBook::default();
        let k = Key([7; 32]);
        book.push(k, 100, [1.0, 1.6, 0.0]);
        assert_eq!(book.try_head_at(&k, 100), Some(Some([1.0, 1.6, 0.0])));
        assert_eq!(book.try_head_at(&Key([8; 32]), 100), Some(None));
        let _held = book.map.lock().unwrap();
        assert_eq!(book.try_head_at(&k, 100), None);
    }

    #[test]
    fn keep_last_never_forgets() {
        let book = PoseBook::default();
        book.set_keep_last(true);
        let k = Key([7; 32]);
        book.push(k, 100, [1.0, 1.6, 0.0]);
        assert!(book.head_at(&k, 100 + STALE_US * 5).is_some());
        book.remove(&k);
        assert!(book.head_at(&k, 100).is_some());
    }

    #[test]
    fn path_parsing() {
        assert_eq!(path_member("member/ab12/pose"), Some("ab12"));
        assert_eq!(path_member("member/ab12/profile"), None);
        assert_eq!(path_member("member/ab12/pose/x"), None);
    }
}
