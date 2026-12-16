//! Noise suppression for the sent voice: RNNoise (Xiph's recurrent denoiser, BSD-3-Clause) through its pure Rust
//! port `nnnoiseless`, in front of the AGC and the viseme analyzer. No C, no build script, no runtime beyond
//! std (it builds for the Windows targets like the rest of the crate).
//!
//! RNNoise works on 10 ms frames (480 samples) at 48 kHz, in 16 bit sample units. The stream is cut into frames
//! here, so a call may carry any number of samples; the output is the processed stream one frame late (the first
//! 480 samples out are zeros), so the delay added is exactly one frame, 10 ms, at any chunking. Other capture
//! rates pass through untouched ([`Denoiser::supports`]).

use nnnoiseless::{DenoiseState, FRAME_SIZE};
use std::collections::VecDeque;

pub const RATE: u32 = 48_000;
/// Samples of delay the denoiser adds (10 ms at 48 kHz).
pub const DELAY: usize = FRAME_SIZE;

pub struct Denoiser {
    st: Box<DenoiseState<'static>>,
    inbuf: Vec<f32>,
    out: VecDeque<f32>,
    frame_out: [f32; FRAME_SIZE],
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new()
    }
}

impl Denoiser {
    pub fn new() -> Denoiser {
        Denoiser {
            st: DenoiseState::new(),
            inbuf: Vec::with_capacity(FRAME_SIZE),
            out: std::iter::repeat(0.0).take(FRAME_SIZE).collect(),
            frame_out: [0.0; FRAME_SIZE],
        }
    }

    /// Only 48 kHz mono is processed.
    pub fn supports(rate: u32) -> bool {
        rate == RATE
    }

    /// Denoise `buf` in place (mono, 48 kHz, -1..1). No allocation after `new`.
    pub fn process(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            self.inbuf.push(*s * 32768.0);
            if self.inbuf.len() == FRAME_SIZE {
                self.st.process_frame(&mut self.frame_out, &self.inbuf);
                self.inbuf.clear();
                self.out.extend(self.frame_out.iter().map(|v| (v / 32768.0).clamp(-1.0, 1.0)));
            }
            *s = self.out.pop_front().unwrap_or(0.0);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn pink(n: usize, seed: u64) -> Vec<f32> {
        let mut st = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut white = || {
            st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((st >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        };
        let (mut b0, mut b1, mut b2) = (0f32, 0f32, 0f32);
        let mut v: Vec<f32> = (0..n)
            .map(|_| {
                let w = white();
                b0 = 0.99765 * b0 + w * 0.0990460;
                b1 = 0.96300 * b1 + w * 0.2965164;
                b2 = 0.57000 * b2 + w * 1.0526913;
                b0 + b1 + b2 + w * 0.1848
            })
            .collect();
        let r = (v.iter().map(|x| x * x).sum::<f32>() / n as f32).sqrt();
        v.iter_mut().for_each(|x| *x /= r);
        v
    }

    #[test]
    fn the_delay_is_one_frame_at_any_chunking() {
        // A click comes out exactly DELAY samples later (its shape is the network's, the position is ours).
        let mut x = vec![0.0f32; 4800];
        x[2000] = 0.5;
        let peak_at = |chunk: usize| {
            let mut d = Denoiser::new();
            let mut y = x.clone();
            for c in y.chunks_mut(chunk) {
                d.process(c);
            }
            y.iter().enumerate().fold((0, 0f32), |b, (i, v)| if v.abs() > b.1 { (i, v.abs()) } else { b }).0
        };
        let a = peak_at(480);
        assert_eq!(a, peak_at(97), "chunking must not move the output");
        assert_eq!(a, peak_at(4800));
        let mut d = Denoiser::new();
        let mut noise = pink(2400, 5);
        noise.iter_mut().for_each(|v| *v *= 0.1);
        d.process(&mut noise);
        assert!(noise[..DELAY].iter().all(|v| *v == 0.0), "the first frame out is the priming silence");
    }

    #[test]
    fn only_48k_is_processed() {
        assert!(Denoiser::supports(48_000));
        assert!(!Denoiser::supports(44_100));
    }

    /// Release builds only: a frame must cost a small part of its 10 ms. Run with `--release -- --ignored`.
    #[test]
    #[ignore = "timing: run in a release build"]
    fn a_frame_costs_a_small_part_of_the_hop() {
        let mut d = Denoiser::new();
        let mut x = pink(48_000 * 10, 3);
        x.iter_mut().for_each(|v| *v *= 0.1);
        let t = std::time::Instant::now();
        for c in x.chunks_mut(480) {
            d.process(c);
        }
        let per = t.elapsed().as_secs_f64() * 1000.0 / (x.len() / 480) as f64;
        eprintln!("denoise: {per:.3} ms per 10 ms frame");
        assert!(per < 1.0, "{per} ms per frame");
    }

    // ---- the speech oracles (need the 48 kHz fixture: PRIM_VISEME_SPEECH48=.local/viseme/speech.f32)

    use prim_viseme::{mouth_open, stream::{embedded_model, Analyzer}};

    fn speech48() -> Vec<f32> {
        let p = std::env::var("PRIM_VISEME_SPEECH48").expect("PRIM_VISEME_SPEECH48 (tools/fetch-viseme-fixture.py makes .local/viseme/speech.f32)");
        std::fs::read(p).unwrap().chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
    }
    fn rms_db(x: &[f32]) -> f32 {
        10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-20).log10()
    }
    /// Speech at `speech_db` (RMS of the words) over pink noise at `floor_db` (None: no noise).
    fn mix(s: &[f32], speech_db: f32, floor_db: Option<f32>) -> Vec<f32> {
        let g = 10f32.powf((speech_db - rms_db(&s[..s.len() - 48_000])) / 20.0);
        let nz = pink(s.len(), 7);
        let ng = floor_db.map_or(0.0, |d| 10f32.powf(d / 20.0));
        s.iter().zip(&nz).map(|(v, n)| (v * g + n * ng).clamp(-1.0, 1.0)).collect()
    }
    fn denoised(x: &[f32], on: bool) -> Vec<f32> {
        let mut y = x.to_vec();
        if on {
            let mut d = Denoiser::new();
            for c in y.chunks_mut(480) {
                d.process(c);
            }
        }
        y
    }
    /// Mouth opening per 10 ms hop of the analyzer over `x` (48 kHz), skipping the first `skip` hops.
    fn opens(x: &[f32]) -> Vec<f32> {
        let m = embedded_model().unwrap();
        let mut a = Analyzer::new();
        let mut v = vec![];
        for c in x.chunks(480) {
            a.push(&m, c, 48_000, |w| v.push(mouth_open(&w)));
        }
        v
    }
    fn p50(mut v: Vec<f32>) -> f32 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    }
    fn p50_words(x: &[f32]) -> f32 {
        let v = opens(x);
        p50(v[..v.len() - 100].to_vec())
    }
    fn peak(x: &[f32]) -> f32 {
        opens(x).iter().cloned().fold(0.0, f32::max)
    }

    /// The oracle behind "denoise lifts the mouth over moderate noise": speech over a pink floor, p50 mouth opening.
    /// `(speech dBFS, floor dBFS, least opening wanted with the denoiser)`.
    const NOISY: [(f32, f32, f32); 2] = [(-50.0, -60.0, 0.33), (-40.0, -45.0, 0.32)];

    fn oracle_noisy(on: bool) -> Result<(), String> {
        let s = speech48();
        for (sp, floor, want) in NOISY {
            let got = p50_words(&denoised(&mix(&s, sp, Some(floor)), on));
            if got < want {
                return Err(format!("speech {sp} dBFS over pink {floor} dBFS: mouth p50 {got:.3} under {want} (denoise {on})"));
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "needs the 48 kHz speech fixture"]
    fn denoise_lifts_the_mouth_over_moderate_noise() {
        oracle_noisy(true).unwrap();
    }

    /// The same oracle without the denoiser is red (the state before this change).
    #[test]
    #[ignore = "needs the 48 kHz speech fixture"]
    fn without_the_denoiser_that_oracle_is_red() {
        assert!(oracle_noisy(false).is_err());
    }

    /// Clean speech at -40, -25 and -10 dBFS: the mouth opens about as much as without the denoiser, and the mel spectrum
    /// of the loud frames moves by a few dB at most.
    #[test]
    #[ignore = "needs the 48 kHz speech fixture"]
    fn clean_speech_is_not_made_worse() {
        use prim_viseme::frontend::Frontend;
        let s = speech48();
        for sp in [-40.0f32, -25.0, -10.0] {
            let x = mix(&s, sp, None);
            let y = denoised(&x, true);
            let (off, on) = (p50_words(&x), p50_words(&y));
            assert!(on >= 0.9 * off, "speech {sp}: opening {on:.3} against {off:.3} without");
            // Mel (80 bands, dB) of the input and of the output a frame later, over frames whose input is above -50 dBFS.
            let mels = |v: &[f32]| {
                let mut f = Frontend::new(48_000);
                let mut out = vec![];
                for c in v.chunks(480) {
                    f.push(c);
                    while let Some(m) = f.next_mel() {
                        out.push(m);
                    }
                }
                out
            };
            let (mi, mo) = (mels(&x), mels(&y[DELAY..]));
            let (mut sum, mut n) = (0f64, 0u32);
            for (i, (a, b)) in mi.iter().zip(&mo).enumerate() {
                let hop = &x[i * 480..(i * 480 + 480).min(x.len())];
                if hop.len() == 480 && rms_db(hop) > -50.0 {
                    sum += a.iter().zip(b).map(|(p, q)| (p - q).abs() as f64).sum::<f64>() / 80.0;
                    n += 1;
                }
            }
            let lsd = sum / n.max(1) as f64;
            eprintln!("speech {sp}: opening {on:.3} vs {off:.3}, mel distortion {lsd:.2} dB over {n} loud frames");
            // -10 dBFS RMS speech is clipped at the converter: RNNoise distorts it more (9.6 dB measured).
            let bound = if sp > -15.0 { 10.5 } else { 6.0 };
            assert!(lsd < bound, "speech {sp}: mel distortion {lsd:.2} dB");
        }
    }

    /// Silence and noise alone close the mouth with the denoiser on.
    #[test]
    #[ignore = "needs the 48 kHz speech fixture"]
    fn silence_and_noise_stay_closed_with_the_denoiser() {
        let s = speech48();
        let n = s.len();
        let cases: Vec<(&str, Vec<f32>)> = vec![
            ("digital silence", vec![0.0; n]),
            ("pink -50 dBFS", pink(n, 3).iter().map(|v| v * 10f32.powf(-50.0 / 20.0)).collect()),
            ("pink -45 dBFS", pink(n, 4).iter().map(|v| v * 10f32.powf(-45.0 / 20.0)).collect()),
        ];
        // Known weakness, reported not bounded: loud noise through RNNoise leaves speech-like artifacts.
        let loud: Vec<f32> = pink(n, 4).iter().map(|v| v * 10f32.powf(-35.0 / 20.0)).collect();
        eprintln!("pink -35 dBFS alone: mouth peak {:.3} with the denoiser, {:.3} without", peak(&denoised(&loud, true)[48_000..]), peak(&loud[48_000..]));
        for (name, x) in cases {
            let p = peak(&denoised(&x, true)[48_000..]);
            assert!(p < 0.05, "{name}: the mouth opened to {p}");
        }
    }

    /// Prints the table behind the bounds (speech over a pink floor, denoise off and on).
    #[test]
    #[ignore = "needs the 48 kHz speech fixture"]
    fn table() {
        let s = speech48();
        for floor in [-60.0f32, -45.0, -40.0, -35.0] {
            for sp in [-50.0f32, -40.0, -30.0, -20.0] {
                let x = mix(&s, sp, Some(floor));
                eprintln!("floor {floor:6.1} speech {sp:6.1}: off {:.3}  on {:.3}", p50_words(&x), p50_words(&denoised(&x, true)));
            }
        }
        // White hiss (a cheap microphone's own noise).
        for (floor, sp) in [(-45.0f32, -40.0f32), (-40.0, -40.0), (-40.0, -30.0), (-35.0, -35.0), (-35.0, -30.0)] {
            let g = 10f32.powf((sp - rms_db(&s[..s.len() - 48_000])) / 20.0);
            let mut st = 99u32;
            let x: Vec<f32> = s.iter().map(|v| {
                st = st.wrapping_mul(1664525).wrapping_add(1013904223);
                let w = ((st >> 8) as f32 / 8_388_608.0 - 1.0) * 1.732 * 10f32.powf(floor / 20.0);
                (v * g + w).clamp(-1.0, 1.0)
            }).collect();
            eprintln!("white floor {floor:6.1} speech {sp:6.1}: off {:.3}  on {:.3}", p50_words(&x), p50_words(&denoised(&x, true)));
        }
        for sp in [-40.0f32, -25.0, -10.0] {
            let x = mix(&s, sp, None);
            eprintln!("clean speech {sp:6.1}: off {:.3}  on {:.3}", p50_words(&x), p50_words(&denoised(&x, true)));
        }
    }
}
