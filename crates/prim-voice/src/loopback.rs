//! The loopback test: record a few seconds from the microphone, then play them back through
//! the speakers, so a person can tell the real devices work.
//!
//! The voice client owns this state like it owns `mic_live` (see docs/room/VOICE.md,
//! "Microphone level and loopback test"). The machine is one small struct behind a mutex:
//!
//! - the encoder thread [`feed`](Loopback::feed)s it the samples it pops from the capture
//!   ring (after the input gain, so the test hears what peers would), while the test records;
//! - the mixer thread [`mix`](Loopback::mix)es the recording into each output block while it
//!   plays, after the deafen fade (a person who asked for the test hears it);
//! - the control thread [`tick`](Loopback::tick)s it to notice a microphone or speakers that
//!   never come up, and starts and cancels it on request.
//!
//! While a test records or plays, [`blocks_send`](Loopback::blocks_send) is true and the
//! encoder's mute gate stays closed whatever `mic_live` says: nothing reaches the room. The
//! test never changes `mic_live`, so the microphone is exactly as live afterwards as before.
//!
//! Memory is bounded: at most [`MAX_SECONDS`] of mono samples at the capture rate (at most
//! [`MAX_RATE`] Hz), then the same at 48 kHz for playback.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use room_core::rt::loopback as state;
pub use room_core::rt::loopback::{DEFAULT_SECONDS, MAX_SECONDS};

use crate::shared::{BLOCK, SAMPLE_RATE};

/// Capture rates above this are refused (they would make the recording buffer unbounded).
pub const MAX_RATE: u32 = 192_000;
/// A microphone that has not delivered its first samples this long after the test started
/// is not working.
pub const FIRST_SAMPLES_US: u64 = 2_500_000;
/// Samples stopped arriving mid-recording for this long: the microphone went away.
pub const STALL_US: u64 = 1_000_000;
/// Silent blocks played after the last sample, so the state is `playing` until it has left
/// the output ring (the mixer renders about two blocks ahead of the device).
const TAIL_BLOCKS: usize = 12;

#[derive(Debug, PartialEq)]
enum Phase {
    Idle,
    Recording {
        buf: Vec<f32>,
        secs: u8,
        rate: u32,
        want: usize,
        started_us: u64,
        last_us: u64,
    },
    Playing {
        buf: Vec<f32>,
        pos: usize,
        tail: usize,
    },
    Failed(String),
    /// The last test played to its end; the length in tenths of a second.
    Done(u16),
}

/// What a report says about the test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// `room_core::rt::loopback::*`.
    pub state: u8,
    /// Seconds into the phase and its length, in tenths.
    pub t_ds: u16,
    pub of_ds: u16,
    pub reason: String,
}

pub struct Loopback {
    phase: Mutex<Phase>,
    /// The encoder must not send while this is true (recording or playing).
    gating: AtomicBool,
    /// The microphone stream is needed even while muted.
    recording: AtomicBool,
    /// Test-only fault: leave the encoder's gate alone (`PRIM_VOICE_TEST_LEAK_LOOPBACK`), to
    /// show the harness notices a test that talks into the room.
    leak: bool,
}

impl Loopback {
    pub fn new(leak: bool) -> Loopback {
        Loopback {
            phase: Mutex::new(Phase::Idle),
            gating: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            leak,
        }
    }

    /// The encoder's mute gate stays shut for the test (nothing is sent to the room).
    pub fn blocks_send(&self) -> bool {
        !self.leak && self.gating.load(Ordering::SeqCst)
    }

    /// A test records or plays.
    pub fn active(&self) -> bool {
        self.gating.load(Ordering::SeqCst)
    }

    /// The test is recording: the microphone stream must be open even while muted.
    pub fn recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_flags(&self, p: &Phase) {
        self.recording.store(matches!(p, Phase::Recording { .. }), Ordering::SeqCst);
        self.gating
            .store(matches!(p, Phase::Recording { .. } | Phase::Playing { .. }), Ordering::SeqCst);
    }

    /// Start a test of `seconds` (0: the default). `Err(reason)` is a refusal: a test is
    /// already running, and that one goes on. A test that cannot even begin (no microphone
    /// is configured) is not a refusal: it ends `failed` with the reason.
    pub fn start(&self, seconds: u8, capture_configured: bool, rate: u32, now_us: u64) -> Result<(), String> {
        let mut p = self.lock();
        if matches!(*p, Phase::Recording { .. } | Phase::Playing { .. }) {
            return Err("a loopback test is already running (cancel it first)".into());
        }
        let secs = if seconds == 0 { DEFAULT_SECONDS } else { seconds.min(MAX_SECONDS) };
        *p = if !capture_configured {
            Phase::Failed("no microphone is configured".into())
        } else if rate > MAX_RATE || rate < 8_000 {
            Phase::Failed(format!("the microphone's sample rate ({rate} Hz) is not usable"))
        } else {
            let want = secs as usize * rate as usize;
            Phase::Recording {
                buf: Vec::with_capacity(want),
                secs,
                rate,
                want,
                started_us: now_us,
                last_us: 0,
            }
        };
        self.set_flags(&p);
        Ok(())
    }

    /// Stop whatever runs; a failure is cleared too. Idle afterwards.
    pub fn cancel(&self) {
        let mut p = self.lock();
        *p = Phase::Idle;
        self.set_flags(&p);
    }

    /// Samples from the capture path (mono, at `rate`). Cheap when no test records.
    pub fn feed(&self, rate: u32, samples: &[f32], now_us: u64) {
        if !self.recording() {
            return;
        }
        let mut p = self.lock();
        let Phase::Recording { buf, secs, rate: r, want, last_us, .. } = &mut *p else {
            return;
        };
        if rate != *r {
            if buf.is_empty() && (8_000..=MAX_RATE).contains(&rate) {
                // The request guessed the rate before the stream opened: the device's own wins.
                *r = rate;
                *want = *secs as usize * rate as usize;
                *buf = Vec::with_capacity(*want);
            } else {
                *p = Phase::Failed("the microphone changed its sample rate during the test".into());
                self.set_flags(&p);
                return;
            }
        }
        *last_us = now_us;
        let room = *want - buf.len();
        buf.extend_from_slice(&samples[..samples.len().min(room)]);
        if buf.len() >= *want {
            let play = to_output_rate(buf, *r);
            *p = Phase::Playing { buf: play, pos: 0, tail: 0 };
            self.set_flags(&p);
        }
    }

    /// Add the recording to one output block (10 ms, both channels) while it plays.
    pub fn mix(&self, left: &mut [f32], right: &mut [f32]) {
        if !self.gating.load(Ordering::SeqCst) {
            return;
        }
        let mut p = self.lock();
        let Phase::Playing { buf, pos, tail } = &mut *p else {
            return;
        };
        let n = BLOCK.min(left.len()).min(right.len());
        let take = buf.len().saturating_sub(*pos).min(n);
        for i in 0..take {
            let s = buf[*pos + i];
            left[i] += s;
            right[i] += s;
        }
        *pos += take;
        if *pos >= buf.len() {
            *tail += 1;
            if *tail > TAIL_BLOCKS {
                let of = ((buf.len() as u64 * 10) / SAMPLE_RATE as u64).min(u16::MAX as u64) as u16;
                *p = Phase::Done(of);
                self.set_flags(&p);
            }
        }
    }

    /// Notice a test that cannot go on: no microphone samples, a stalled microphone, or
    /// speakers that are not open. `input_failed` / `output_down` come from the device
    /// manager (`why` is its last error).
    pub fn tick(&self, now_us: u64, input_failed: bool, output_down: bool, requester_gone: bool, why: &str) {
        if !self.gating.load(Ordering::SeqCst) {
            return;
        }
        let mut p = self.lock();
        if requester_gone && matches!(*p, Phase::Recording { .. }) {
            // Whoever asked stopped renewing the microphone lease (its process died): the
            // microphone is not held open for a test nobody is waiting for.
            *p = Phase::Idle;
            self.set_flags(&p);
            return;
        }
        let reason = match &*p {
            Phase::Recording { started_us, last_us, .. } => {
                let detail = if why.is_empty() { String::new() } else { format!(": {why}") };
                if input_failed {
                    Some(format!("the microphone would not open{detail}"))
                } else if *last_us == 0 && now_us.saturating_sub(*started_us) > FIRST_SAMPLES_US {
                    Some(format!("the microphone delivered no audio{detail}"))
                } else if *last_us != 0 && now_us.saturating_sub(*last_us) > STALL_US {
                    Some(format!("the microphone stopped delivering audio{detail}"))
                } else {
                    None
                }
            }
            Phase::Playing { .. } if output_down => {
                let detail = if why.is_empty() { String::new() } else { format!(": {why}") };
                Some(format!("the speakers are not open{detail}"))
            }
            _ => None,
        };
        if let Some(r) = reason {
            *p = Phase::Failed(r);
            self.set_flags(&p);
        }
    }

    pub fn status(&self) -> Status {
        let p = self.lock();
        let ds = |samples: usize, rate: u32| ((samples as u64 * 10) / rate.max(1) as u64).min(u16::MAX as u64) as u16;
        match &*p {
            Phase::Idle => Status { state: state::IDLE, t_ds: 0, of_ds: 0, reason: String::new() },
            Phase::Recording { buf, rate, want, .. } => Status {
                state: state::RECORDING,
                t_ds: ds(buf.len(), *rate),
                of_ds: ds(*want, *rate),
                reason: String::new(),
            },
            Phase::Playing { buf, pos, .. } => Status {
                state: state::PLAYING,
                t_ds: ds((*pos).min(buf.len()), SAMPLE_RATE),
                of_ds: ds(buf.len(), SAMPLE_RATE),
                reason: String::new(),
            },
            Phase::Failed(r) => Status { state: state::FAILED, t_ds: 0, of_ds: 0, reason: r.clone() },
            Phase::Done(of) => Status { state: state::DONE, t_ds: *of, of_ds: *of, reason: String::new() },
        }
    }
}

/// The recording at 48 kHz, by linear interpolation (this is a check of the devices, not
/// a studio).
pub fn to_output_rate(buf: &[f32], rate: u32) -> Vec<f32> {
    if rate == SAMPLE_RATE || buf.is_empty() {
        return buf.to_vec();
    }
    let n = (buf.len() as u64 * SAMPLE_RATE as u64 / rate as u64) as usize;
    let step = rate as f64 / SAMPLE_RATE as f64;
    (0..n)
        .map(|i| {
            let x = i as f64 * step;
            let j = x as usize;
            let f = (x - j as f64) as f32;
            let a = buf[j.min(buf.len() - 1)];
            let b = buf[(j + 1).min(buf.len() - 1)];
            a + (b - a) * f
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_block(l: &Loopback) -> (Vec<f32>, Vec<f32>) {
        let (mut a, mut b) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
        l.mix(&mut a, &mut b);
        (a, b)
    }

    #[test]
    fn records_then_plays_then_is_done_and_gates_the_encoder_throughout() {
        let l = Loopback::new(false);
        assert!(!l.blocks_send() && !l.recording());
        l.start(1, true, 48_000, 1_000).unwrap();
        assert!(l.blocks_send() && l.recording(), "recording: gate shut, microphone needed");
        assert_eq!(l.status().state, state::RECORDING);
        let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.1).sin() * 0.25).collect();
        l.feed(48_000, &tone[..24_000], 2_000);
        let s = l.status();
        assert_eq!((s.state, s.t_ds, s.of_ds), (state::RECORDING, 5, 10));
        l.feed(48_000, &tone[24_000..], 3_000);
        assert_eq!(l.status().state, state::PLAYING);
        assert!(l.blocks_send() && !l.recording(), "playing: gate still shut, microphone not needed");
        // The recording comes out of the mixer unchanged, on both channels.
        let (a, b) = run_block(&l);
        assert_eq!(a, tone[..BLOCK].to_vec());
        assert_eq!(a, b);
        for _ in 0..(48_000 / BLOCK + TAIL_BLOCKS + 2) {
            run_block(&l);
        }
        let s = l.status();
        assert_eq!((s.state, s.t_ds, s.of_ds), (state::DONE, 10, 10), "played to its end is `done`, not `idle`");
        assert!(!l.blocks_send(), "done: the gate is back to mic_live alone");
        let (a, _) = run_block(&l);
        assert!(a.iter().all(|s| *s == 0.0), "nothing is mixed when idle");
    }

    #[test]
    fn a_second_request_is_refused_and_the_first_goes_on() {
        let l = Loopback::new(false);
        l.start(2, true, 48_000, 0).unwrap();
        let e = l.start(2, true, 48_000, 0).unwrap_err();
        assert!(e.contains("already running"), "{e}");
        assert_eq!(l.status().state, state::RECORDING);
        assert_eq!(l.status().of_ds, 20, "the first request's length stands");
    }

    #[test]
    fn cancel_ends_either_phase_and_clears_a_failure() {
        let l = Loopback::new(false);
        l.start(1, true, 48_000, 0).unwrap();
        l.cancel();
        assert_eq!(l.status().state, state::IDLE);
        assert!(!l.blocks_send() && !l.recording());
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &vec![0.1; 48_000], 5);
        assert_eq!(l.status().state, state::PLAYING);
        l.cancel();
        assert_eq!(l.status().state, state::IDLE);
        let (a, _) = run_block(&l);
        assert!(a.iter().all(|s| *s == 0.0), "a cancelled playback is not mixed");
        l.start(1, false, 48_000, 0).unwrap();
        assert_eq!(l.status().state, state::FAILED);
        l.cancel();
        assert_eq!(l.status(), Status { state: state::IDLE, t_ds: 0, of_ds: 0, reason: String::new() });
    }

    #[test]
    fn no_microphone_fails_with_a_reason_and_does_not_gate() {
        let l = Loopback::new(false);
        l.start(4, false, 48_000, 0).unwrap();
        let s = l.status();
        assert_eq!(s.state, state::FAILED);
        assert!(s.reason.contains("no microphone"), "{}", s.reason);
        assert!(!l.blocks_send() && !l.recording());
        // A failed test does not block the next one.
        l.start(4, true, 48_000, 0).unwrap();
        assert_eq!(l.status().state, state::RECORDING);
    }

    #[test]
    fn a_microphone_that_never_answers_or_stalls_fails_the_test() {
        let l = Loopback::new(false);
        l.start(1, true, 48_000, 1_000_000).unwrap();
        l.tick(1_000_000 + FIRST_SAMPLES_US - 1, false, false, false, "");
        assert_eq!(l.status().state, state::RECORDING, "still waiting for the first samples");
        l.tick(1_000_000 + FIRST_SAMPLES_US + 1, false, false, false, "the audio device stopped responding");
        let s = l.status();
        assert_eq!(s.state, state::FAILED);
        assert!(s.reason.contains("delivered no audio") && s.reason.contains("stopped responding"), "{}", s.reason);

        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &[0.1; 480], 10);
        l.tick(10 + STALL_US + 1, false, false, false, "");
        assert!(l.status().reason.contains("stopped delivering"), "{}", l.status().reason);

        l.start(1, true, 48_000, 0).unwrap();
        l.tick(5, true, false, false, "no usable input");
        assert!(l.status().reason.contains("would not open"), "{}", l.status().reason);

        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &vec![0.1; 48_000], 5);
        l.tick(6, false, true, false, "");
        assert!(l.status().reason.contains("speakers are not open"), "{}", l.status().reason);
    }

    #[test]
    fn memory_is_bounded_by_the_length_cap_and_the_rate_cap() {
        let l = Loopback::new(false);
        l.start(200, true, 48_000, 0).unwrap();
        assert_eq!(l.status().of_ds, MAX_SECONDS as u16 * 10, "a long request is clamped");
        l.cancel();
        l.start(4, true, 48_000 * 100, 0).unwrap();
        assert_eq!(l.status().state, state::FAILED, "a silly rate is refused outright");
        // Samples past the end are not kept.
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &vec![0.5; 480_000], 1);
        assert_eq!(l.status().of_ds, 10);
    }

    #[test]
    fn another_capture_rate_is_resampled_to_48k() {
        let l = Loopback::new(false);
        l.start(1, true, 16_000, 0).unwrap();
        l.feed(16_000, &vec![0.5; 16_000], 1);
        let s = l.status();
        assert_eq!((s.state, s.of_ds), (state::PLAYING, 10), "one second stays one second");
        let out = to_output_rate(&[0.0, 1.0], 24_000);
        assert_eq!(out.len(), 4);
        assert!((out[1] - 0.5).abs() < 1e-6, "interpolated: {out:?}");
    }

    #[test]
    fn the_device_rate_replaces_a_guessed_one_before_the_first_samples() {
        let l = Loopback::new(false);
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(44_100, &vec![0.5; 44_100], 1);
        let s = l.status();
        assert_eq!((s.state, s.of_ds), (state::PLAYING, 10), "{s:?}");
        l.cancel();
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &[0.1; 480], 1);
        l.feed(44_100, &[0.1; 480], 2);
        assert!(l.status().reason.contains("changed its sample rate"));
    }

    #[test]
    fn the_leak_fault_leaves_the_gate_open_to_the_room() {
        let l = Loopback::new(true);
        l.start(1, true, 48_000, 0).unwrap();
        assert!(!l.blocks_send());
    }

    #[test]
    fn only_a_full_playback_reads_done_a_cancel_or_a_lost_requester_reads_idle() {
        let l = Loopback::new(false);
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &vec![0.1; 48_000], 5);
        l.cancel();
        assert_eq!(l.status().state, state::IDLE, "cancel during playback is not done");
        l.start(1, true, 48_000, 0).unwrap();
        l.cancel();
        assert_eq!(l.status().state, state::IDLE);
        // A new request is welcome after a done.
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &vec![0.1; 48_000], 5);
        for _ in 0..(48_000 / BLOCK + TAIL_BLOCKS + 2) {
            run_block(&l);
        }
        assert_eq!(l.status().state, state::DONE);
        l.start(1, true, 48_000, 0).unwrap();
        assert_eq!(l.status().state, state::RECORDING);
        l.cancel();
        assert_eq!(l.status().state, state::IDLE, "cancel clears a done too");
    }

    #[test]
    fn a_recording_whose_requester_is_gone_stops_and_releases_the_microphone() {
        let l = Loopback::new(false);
        l.start(8, true, 48_000, 0).unwrap();
        l.feed(48_000, &[0.1; 480], 10);
        assert!(l.recording());
        l.tick(20, false, false, true, "");
        assert_eq!(l.status().state, state::IDLE);
        assert!(!l.recording() && !l.blocks_send(), "the microphone need is released");
        // Playing does not need the requester.
        l.start(1, true, 48_000, 0).unwrap();
        l.feed(48_000, &vec![0.1; 48_000], 5);
        l.tick(20, false, false, true, "");
        assert_eq!(l.status().state, state::PLAYING);
    }
}
