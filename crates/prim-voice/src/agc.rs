//! Automatic gain for the voice that is sent: a feed-forward, speech-gated level follower in front of
//! the encoder. Quiet and loud talkers come out at a similar level, and the same samples feed the
//! viseme analyzer.
//!
//! How it works, in 10 ms frames of the *input* (so there is no feedback loop to pump):
//!
//! - The frame's RMS is compared with the room's noise floor (the minimum frame level of the last five
//!   seconds). A frame is speech when it is 10 dB over that floor and over [`ABS_GATE_DB`]; anything
//!   else (hiss, hum, a quiet room, digital silence) is not, and never moves the level estimate.
//! - The speech level is a peak-following average of speech frames: up in about 30 ms, down in about a
//!   second. The wanted gain is [`TARGET_DB`] minus that level, clamped to [`MIN_GAIN_DB`]..[`MAX_GAIN_DB`].
//! - Between phrases the gate closes (after a 300 ms hang) and the gain is only ever held or lowered:
//!   it is held no higher than keeps the noise floor under [`NOISE_CEIL_DB`], so the background is not
//!   raised, and it comes back in a fraction of a second when speech returns. Without any speech
//!   yet, the gain is 0 dB.
//! - The gain moves by at most [`RISE_DB_PER_S`] up and [`FALL_DB_PER_S`] down, interpolated per
//!   sample (no steps).
//! - A soft limiter (identity to 0.8, tanh above, always under 1.0) catches what the gain control
//!   cannot see coming (the first loud frame after quiet).
//!
//! Real-time safe: no allocation after `new`.

/// Level of speech frames (peak following RMS, dBFS) the gain aims for.
pub const TARGET_DB: f32 = -16.0;
pub const MAX_GAIN_DB: f32 = 24.0;
pub const MIN_GAIN_DB: f32 = -18.0;
/// A frame under this level is never speech, whatever the floor says.
pub const ABS_GATE_DB: f32 = -50.0;
/// How far over the floor a frame has to be to count as speech.
pub const SPEECH_OVER_FLOOR_DB: f32 = 10.0;
/// While the gate is closed the gain is held no higher than puts the floor here.
pub const NOISE_CEIL_DB: f32 = -50.0;
pub const RISE_DB_PER_S: f32 = 30.0;
pub const FALL_DB_PER_S: f32 = 120.0;
const HANG_FRAMES: u32 = 30;
const FLOOR_FRAMES: usize = 500;
const FRAME_MS: f32 = 10.0;

/// Seeded faults for the oracle tests: each switches off one protection, and the matching oracle must
/// notice. Never set in product use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// Every frame counts as speech (no gate): the gain rises on noise.
    NoGate,
    /// No limiter: the gain's overshoot reaches the encoder.
    NoLimiter,
    /// The gain is not bounded above.
    NoMaxGain,
}

pub struct Agc {
    frame: usize,
    n: usize,
    sumsq: f64,
    floor: Vec<f32>,
    floor_pos: usize,
    level: Option<f32>,
    hang: u32,
    /// Gain at the end of the current frame (dB): where the per-sample ramp is going.
    gain_db: f32,
    lin: f32,
    mul: f32,
    fault: Fault,
    /// Whether the gain is applied to the samples (false: the analysis still runs, for the level log).
    apply: bool,
    /// Whether frames are counted into `win` (the microphone is live).
    counting: bool,
    win: crate::levellog::AgcWin,
}

fn lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Identity up to 0.8, then approaches 1.0 and never reaches it.
fn soft_limit(x: f32) -> f32 {
    // tanh saturates to exactly 1.0 in f32 for a large input: keep a hair under full scale.
    crate::gains::soft_limit(x).clamp(-0.999, 0.999)
}

impl Agc {
    pub fn new(rate: u32) -> Agc {
        let frame = ((rate as f32 * FRAME_MS / 1000.0) as usize).max(1);
        Agc {
            frame,
            n: 0,
            sumsq: 0.0,
            floor: Vec::with_capacity(FLOOR_FRAMES),
            floor_pos: 0,
            level: None,
            hang: 0,
            gain_db: 0.0,
            lin: 1.0,
            mul: 1.0,
            fault: Fault::None,
            apply: true,
            counting: false,
            win: Default::default(),
        }
    }

    /// Apply the gain to the samples (default) or only analyse them.
    pub fn set_apply(&mut self, on: bool) {
        self.apply = on;
    }

    /// Count frames into the log window from now on (the microphone is live) or stop.
    /// Label the log window: the samples reaching this AGC were denoised.
    pub fn set_denoised(&mut self, on: bool) {
        self.win.denoised = on;
    }

    pub fn set_counting(&mut self, on: bool) {
        self.counting = on;
    }

    /// The frames counted since the last call, for the level log.
    pub fn take_window(&mut self) -> crate::levellog::AgcWin {
        let denoised = self.win.denoised;
        let mut fresh = crate::levellog::AgcWin::default();
        fresh.denoised = denoised;
        std::mem::replace(&mut self.win, fresh)
    }

    pub fn with_fault(rate: u32, fault: Fault) -> Agc {
        let mut a = Agc::new(rate);
        a.fault = fault;
        a
    }

    /// The gain being applied now, dB.
    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// The noise floor estimate, dBFS (`None` before the first frame).
    pub fn floor_db(&self) -> Option<f32> {
        self.floor.iter().cloned().reduce(f32::min)
    }

    /// Gain the buffer in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            let x = *s;
            self.sumsq += (x as f64) * (x as f64);
            self.n += 1;
            let y = x * self.lin;
            self.lin *= self.mul;
            *s = if !self.apply {
                x
            } else if self.fault == Fault::NoLimiter { y } else { soft_limit(y) };
            if self.n == self.frame {
                self.end_frame();
            }
        }
    }

    fn end_frame(&mut self) {
        let f = (10.0 * ((self.sumsq / self.n as f64).max(1e-10) as f32).log10()).max(-100.0);
        self.sumsq = 0.0;
        self.n = 0;
        if self.floor.len() < FLOOR_FRAMES {
            self.floor.push(f);
        } else {
            self.floor[self.floor_pos] = f;
            self.floor_pos = (self.floor_pos + 1) % FLOOR_FRAMES;
        }
        let floor = self.floor_db().unwrap_or(f);
        let speech = self.fault == Fault::NoGate || (f > ABS_GATE_DB && f > floor + SPEECH_OVER_FLOOR_DB);
        if self.counting {
            self.win.add(f, speech, floor, self.gain_db, self.apply);
        }
        if speech {
            self.hang = HANG_FRAMES;
            self.level = Some(match self.level {
                None => f,
                // 10 ms frames: 0.3 is about 30 ms, 0.01 about a second.
                Some(l) => l + (f - l) * if f > l { 0.3 } else { 0.01 },
            });
        } else {
            self.hang = self.hang.saturating_sub(1);
        }
        let max = if self.fault == Fault::NoMaxGain { 80.0 } else { MAX_GAIN_DB };
        let mut want = match self.level {
            Some(l) => (TARGET_DB - l).clamp(MIN_GAIN_DB, max),
            None => 0.0,
        };
        if self.hang == 0 {
            // Between phrases: never raise it, and not so high that the background comes up.
            want = want.min((NOISE_CEIL_DB - floor).max(0.0)).min(self.gain_db);
        }
        let step_up = RISE_DB_PER_S * FRAME_MS / 1000.0;
        let step_down = FALL_DB_PER_S * FRAME_MS / 1000.0;
        let next = if want > self.gain_db {
            (self.gain_db + step_up).min(want)
        } else {
            (self.gain_db - step_down).max(want)
        };
        // Interpolate from where the gain is now to the new goal over the next frame.
        self.lin = lin(self.gain_db);
        self.mul = lin((next - self.gain_db) / self.frame as f32);
        self.gain_db = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// Deterministic white noise in -1..1.
    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            (self.0 >> 8) as f32 / 8_388_608.0 - 1.0
        }
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }
    fn db(x: f32) -> f32 {
        20.0 * x.max(1e-9).log10()
    }
    fn amp(db: f32) -> f32 {
        10f32.powf(db / 20.0)
    }

    /// Speech-like input: 4 syllables a second (150 ms of tone-and-noise bursts with a raised cosine envelope, 100 ms of
    /// room tone between), `burst_db` is the RMS of the burst's loud part, `floor_db` the room tone.
    fn speech(seconds: f32, burst_db: f32, floor_db: f32, seed: u32) -> Vec<f32> {
        let mut r = Rng(seed);
        let n = (seconds * RATE as f32) as usize;
        let syl = RATE as usize / 4;
        let burst = RATE as usize * 15 / 100;
        (0..n)
            .map(|i| {
                let k = i % syl;
                let noise = r.next() * amp(floor_db) * 1.732;
                if k < burst {
                    let env = (std::f32::consts::PI * k as f32 / burst as f32).sin().powi(2);
                    let t = i as f32 / RATE as f32;
                    // A few harmonics of a 140 Hz voice plus a little noise, scaled to the wanted RMS (rms of this mix is ~ 1/sqrt(2) of its amplitude sum).
                    let v = (2.0 * std::f32::consts::PI * 140.0 * t).sin() * 0.6
                        + (2.0 * std::f32::consts::PI * 420.0 * t).sin() * 0.3
                        + (2.0 * std::f32::consts::PI * 980.0 * t).sin() * 0.15
                        + r.next() * 0.1;
                    // The mix has an RMS of about 0.49: scale it so that the loud frames sit at burst_db.
                    noise + v * env * amp(burst_db) / 0.49
                } else {
                    noise
                }
            })
            .collect()
    }

    /// RMS (dB) of the loud parts of `x`: frames of 10 ms over the 75th percentile.
    fn loud_level(x: &[f32]) -> f32 {
        let f = RATE as usize / 100;
        let mut v: Vec<f32> = x.chunks_exact(f).map(|c| db(rms(c))).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let top = &v[v.len() * 3 / 4..];
        top.iter().sum::<f32>() / top.len() as f32
    }

    fn run(agc: &mut Agc, x: &[f32]) -> Vec<f32> {
        let mut y = x.to_vec();
        for c in y.chunks_mut(441) {
            agc.process(c);
        }
        y
    }

    // ---- the oracles, each a function so that a seeded fault can be shown to turn it red

    /// Across -45..-6 dBFS the settled output level of the loud parts lies in a 3 dB window around the target.
    fn oracle_level_window(fault: Fault) -> Result<(), String> {
        let mut lv = vec![];
        for burst in [-40.0f32, -30.0, -20.0, -10.0, -6.0] {
            let mut a = Agc::with_fault(RATE, fault);
            let x = speech(12.0, burst, -70.0, 3);
            let y = run(&mut a, &x);
            lv.push((burst, loud_level(&y[y.len() / 2..])));
        }
        let (lo, hi) = lv.iter().fold((f32::MAX, f32::MIN), |(l, h), (_, v)| (l.min(*v), h.max(*v)));
        if hi - lo > 3.0 {
            return Err(format!("output levels spread {:.1} dB: {lv:?}", hi - lo));
        }
        Ok(())
    }

    /// No output sample reaches full scale, even from a huge input and from silence into a loud burst.
    fn oracle_no_clipping(fault: Fault) -> Result<(), String> {
        for burst in [-20.0f32, -6.0, 0.0, 6.0] {
            let mut a = Agc::with_fault(RATE, fault);
            let mut x = vec![0.0f32; RATE as usize / 2];
            x.extend(speech(4.0, burst, -60.0, 5));
            // A hard transient straight out of silence.
            x.extend(std::iter::repeat(1.0).take(200));
            x.extend(std::iter::repeat(-1.0).take(200));
            let y = run(&mut a, &x);
            let m = y.iter().fold(0f32, |m, v| m.max(v.abs()));
            if m >= 1.0 {
                return Err(format!("input {burst} dB reached {m}"));
            }
        }
        Ok(())
    }

    /// Room noise alone (no speech) is never amplified, from a cold start; and after speech the held gain is not raised in the
    /// pauses and keeps the room tone under the ceiling.
    fn oracle_silence_not_raised(fault: Fault) -> Result<(), String> {
        let mut a = Agc::with_fault(RATE, fault);
        let mut r = Rng(9);
        let noise: Vec<f32> = (0..RATE as usize * 10).map(|_| r.next() * amp(-52.0) * 1.732).collect();
        let y = run(&mut a, &noise);
        if a.gain_db() > 0.01 {
            return Err(format!("gain {:.1} dB on noise alone", a.gain_db()));
        }
        let d = db(rms(&y)) - db(rms(&noise));
        if d > 0.1 {
            return Err(format!("noise raised {d:.1} dB"));
        }
        // Speech at -40 (gain climbs), then 8 s of room tone at -58: the gain may fall, never rise, and the tone ends under the ceiling.
        let mut a = Agc::with_fault(RATE, fault);
        run(&mut a, &speech(10.0, -40.0, -58.0, 4));
        let g0 = a.gain_db();
        if g0 < 10.0 {
            return Err(format!("speech at -40 dBFS only got {g0:.1} dB"));
        }
        let mut peak = g0;
        let tone: Vec<f32> = (0..RATE as usize * 8).map(|_| r.next() * amp(-58.0) * 1.732).collect();
        let mut y = tone.clone();
        for c in y.chunks_mut(441) {
            a.process(c);
            peak = peak.max(a.gain_db());
        }
        if peak > g0 + 0.01 {
            return Err(format!("gain rose in silence: {g0:.1} -> {peak:.1}"));
        }
        let tail = &y[y.len() - RATE as usize..];
        if db(rms(tail)) > NOISE_CEIL_DB + 2.0 {
            return Err(format!("room tone left at {:.1} dBFS", db(rms(tail))));
        }
        Ok(())
    }

    /// The gain never goes past its bounds.
    fn oracle_bounded(fault: Fault) -> Result<(), String> {
        let mut a = Agc::with_fault(RATE, fault);
        let x = speech(20.0, -48.0, -80.0, 6);
        let mut top = f32::MIN;
        let mut y = x.clone();
        for c in y.chunks_mut(441) {
            a.process(c);
            top = top.max(a.gain_db());
        }
        // A quiet source asks for more than the cap: it is held at the cap.
        if top > MAX_GAIN_DB + 0.01 {
            return Err(format!("gain {top:.1} dB over the {MAX_GAIN_DB} dB cap"));
        }
        Ok(())
    }

    #[test]
    fn the_output_level_is_steady_across_input_levels() {
        oracle_level_window(Fault::None).unwrap();
    }
    #[test]
    fn nothing_reaches_full_scale() {
        oracle_no_clipping(Fault::None).unwrap();
    }
    #[test]
    fn silence_and_room_tone_are_not_raised() {
        oracle_silence_not_raised(Fault::None).unwrap();
    }
    #[test]
    fn the_gain_is_bounded() {
        oracle_bounded(Fault::None).unwrap();
    }

    #[test]
    fn each_seeded_fault_turns_its_oracle_red() {
        assert!(oracle_silence_not_raised(Fault::NoGate).is_err(), "no gate: the room tone must be raised");
        assert!(oracle_no_clipping(Fault::NoLimiter).is_err(), "no limiter: a hot input must clip");
        assert!(oracle_bounded(Fault::NoMaxGain).is_err(), "no cap: the gain must pass the bound");
    }

    #[test]
    fn the_level_oracle_sees_a_gain_that_does_not_adapt() {
        // The same oracle on a plain unity-gain pass-through: the spread of input levels shows.
        let mut lv = vec![];
        for burst in [-45.0f32, -6.0] {
            let x = speech(6.0, burst, -70.0, 3);
            lv.push(loud_level(&x));
        }
        assert!(lv[1] - lv[0] > 20.0, "{lv:?}");
    }

    /// Seconds (to 0.5 s) after a step in the talker's level until the output's loud level is within 3 dB of where it settles.
    fn settle_time(first: f32, second: f32) -> f32 {
        let mut a = Agc::new(RATE);
        let mut x = speech(10.0, first, -70.0, 11);
        let t = x.len();
        x.extend(speech(12.0, second, -70.0, 12));
        let y = run(&mut a, &x);
        let w = RATE as usize / 2;
        let end = loud_level(&y[y.len() - 2 * RATE as usize..]);
        let mut k = 0;
        while t + k * w + w <= y.len() {
            if (loud_level(&y[t + k * w..t + k * w + w]) - end).abs() <= 3.0 {
                return (k * w) as f32 / RATE as f32;
            }
            k += 1;
        }
        f32::MAX
    }

    #[test]
    fn step_response() {
        // 20 dB louder: the gain comes down within a second (the limiter holds the first frames).
        let down = settle_time(-40.0, -20.0);
        assert!(down <= 1.0, "20 dB louder took {down} s");
        // 20 dB quieter: the level estimate lets go in about a second, then the gain climbs at 30 dB/s.
        let up = settle_time(-20.0, -40.0);
        assert!(up <= 4.0, "20 dB quieter took {up} s");
    }

    #[test]
    fn gain_does_not_pump_within_a_phrase() {
        // Over a steady talker the gain wanders by at most a couple of dB once it has settled.
        let mut a = Agc::new(RATE);
        let x = speech(20.0, -30.0, -65.0, 21);
        let mut y = x.clone();
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for (i, c) in y.chunks_mut(441).enumerate() {
            a.process(c);
            if i * 441 > RATE as usize * 8 {
                lo = lo.min(a.gain_db());
                hi = hi.max(a.gain_db());
            }
        }
        assert!(hi - lo < 4.0, "gain moved {lo:.1}..{hi:.1} dB over steady speech");
    }

    fn fixture() -> Option<Vec<f32>> {
        let p = std::env::var("PRIM_VISEME_SPEECH").ok()?;
        let b = std::fs::read(p).ok()?;
        Some(b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
    }

    /// Recorded speech (16 kHz fixture, played three times over) at -40..-6 dBFS comes out in a 3 dB window, never at full scale, and
    /// then the mouth the viseme analyzer reads off it moves alike at each level.
    #[test]
    #[ignore = "needs the speech fixture: PRIM_VISEME_SPEECH=.local/viseme/speech-16000.f32"]
    fn recorded_speech_is_levelled_and_the_mouth_follows() {
        use prim_viseme::{stream::{embedded_model, Analyzer}, VISEMES};
        let s = fixture().expect("PRIM_VISEME_SPEECH");
        let body = &s[..s.len() - 16000];
        let base = db(rms(body));
        let model = embedded_model().unwrap();
        let mut out_levels = vec![];
        let mut opens = vec![];
        for lvl in [-40.0f32, -30.0, -20.0, -10.0, -6.0] {
            let g = amp(lvl - base);
            let x: Vec<f32> = (0..3).flat_map(|_| s.iter().map(|v| (v * g).clamp(-1.0, 1.0))).collect();
            let mut a = Agc::new(16_000);
            let mut y = x.clone();
            for c in y.chunks_mut(160) {
                a.process(c);
            }
            assert!(y.iter().all(|v| v.abs() < 1.0));
            let tail = &y[y.len() / 2..];
            let f = 160;
            let mut v: Vec<f32> = tail.chunks_exact(f).map(|c| db(rms(c))).collect();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let top = &v[v.len() * 3 / 4..];
            out_levels.push(top.iter().sum::<f32>() / top.len() as f32);
            let mut an = Analyzer::new();
            let mut peak = 0f32;
            an.push(&model, &y[y.len() / 3..], 16_000, |w: [f32; VISEMES]| {
                let closure = w[0].max(w[1]);
                peak = peak.max(w[2..].iter().cloned().fold(0.0, f32::max) * (1.0 - closure));
            });
            opens.push(peak);
        }
        let (lo, hi) = out_levels.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(hi - lo <= 3.0, "levelled output spans {:.1} dB: {out_levels:?}", hi - lo);
        let (olo, ohi) = opens.iter().fold((f32::MAX, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(olo > 0.8 && ohi / olo <= 1.5, "mouth openings {opens:?}");
    }

    #[test]
    #[ignore = "prints the numbers behind the oracles"]
    fn numbers() {
        for burst in [-40.0f32, -30.0, -20.0, -10.0, -6.0] {
            let mut a = Agc::new(RATE);
            let x = speech(12.0, burst, -70.0, 3);
            let y = run(&mut a, &x);
            eprintln!("in {burst:6.1}: loud in {:.1} out {:.1} gain {:.1} peak {:.3}", loud_level(&x[x.len() / 2..]), loud_level(&y[y.len() / 2..]), a.gain_db(), y.iter().fold(0f32, |m, v| m.max(v.abs())));
        }
        eprintln!("settle louder {} quieter {}", settle_time(-40.0, -20.0), settle_time(-20.0, -40.0));
        let mut a = Agc::new(RATE);
        let x = speech(20.0, -30.0, -65.0, 21);
        let mut y = x.clone();
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for (i, c) in y.chunks_mut(441).enumerate() {
            a.process(c);
            if i * 441 > RATE as usize * 8 {
                lo = lo.min(a.gain_db());
                hi = hi.max(a.gain_db());
            }
        }
        eprintln!("steady gain {lo:.2}..{hi:.2}");
    }
}
