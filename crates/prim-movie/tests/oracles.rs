//! Oracles for the film's sound from the theater speakers (round M1). Each is a function that
//! returns Err on a bad render; the green test expects Ok and the fault tests expect Err, so every
//! oracle is seen red on its fault.

use prim_hrtf::{Hrtf, Renderer, RendererConfig, SourceParams};
use prim_movie::*;
use realfft::RealFftPlanner;

const RATE: f32 = SAMPLE_RATE as f32;

/// The theater: speakers 2 m either side of the screen, which is 2 m in front of the origin and
/// 1.1458 m up (`client/room/theater.glb`, docs/PRIM_WORLD.md).
const SPEAKERS: [[f32; 3]; 2] = [[-2.0, 1.1458, -2.0], [2.0, 1.1458, -2.0]];
/// Standing at the spawn point, eyes at 1.6 m.
const SEAT: [f32; 3] = [0.0, 1.6, 0.0];

fn scene(yaw_deg: f32) -> Scene {
    Scene::new(SPEAKERS, Listener::at_yaw(SEAT, yaw_deg))
}

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
    fn fill(&mut self, v: &mut [f32], amp: f32) {
        for x in v {
            *x = self.next() * amp;
        }
    }
}

fn rms(v: &[f32]) -> f32 {
    (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-12).log10()
}

/// Render `seconds` of the film through a [`Pump`] in calls of `call` frames; the channels come
/// from `film(l, r)`. Returns both ears.
fn render(pump: &mut Pump, sc: &Scene, seconds: f32, call: usize, mut film: impl FnMut(&mut [f32], &mut [f32])) -> [Vec<f32>; 2] {
    let n = (seconds * RATE) as usize / call * call;
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    for k in 0..n / call {
        pump.process(sc, &mut film, &mut l[k * call..(k + 1) * call], &mut r[k * call..(k + 1) * call]);
    }
    [l, r]
}

fn left_only(amp: f32, seed: u32) -> impl FnMut(&mut [f32], &mut [f32]) {
    let mut n = Noise(seed);
    move |l, r| {
        n.fill(l, amp);
        r.fill(0.0);
    }
}

fn with_fault(f: Fault) -> Pump {
    let mut p = Pump::new();
    p.spatializer().set_fault(f);
    p
}

#[derive(Debug)]
struct HeadTurn {
    facing_db: f32,
    turned_db: f32,
}

/// A signal on the film's left channel alone: left ear louder facing the screen, and the ears swap
/// after a 180 degree turn. Needs `margin_db` of difference each way.
fn head_turn(fault: Fault, margin_db: f32) -> Result<HeadTurn, String> {
    let mut p = with_fault(fault);
    let mut film = left_only(0.1, 7);
    // One second facing the screen, then the head turns through 180 degrees in one frame and a
    // second second is rendered; the first 0.2 s after the turn are skipped (the crossfade).
    let a = render(&mut p, &scene(0.0), 1.0, 256, &mut film);
    let _ = render(&mut p, &scene(180.0), 0.2, 256, &mut film);
    let b = render(&mut p, &scene(180.0), 1.0, 256, &mut film);
    let facing = db(rms(&a[0][4800..])) - db(rms(&a[1][4800..]));
    let turned = db(rms(&b[0])) - db(rms(&b[1]));
    eprintln!("head turn [{fault:?}]: facing the screen left minus right ear {facing:+.1} dB; after 180 degrees {turned:+.1} dB");
    let r = HeadTurn { facing_db: facing, turned_db: turned };
    if facing < margin_db {
        return Err(format!("facing the screen the left ear is only {facing:+.1} dB over the right (need {margin_db})"));
    }
    if turned > -margin_db {
        return Err(format!("after a 180 degree turn the left ear is {turned:+.1} dB over the right (need {} or less)", -margin_db));
    }
    Ok(r)
}

#[test]
fn left_signal_is_in_the_left_ear_and_the_ears_swap_after_a_turn() {
    let r = head_turn(Fault::None, 3.0).expect("green");
    assert!(r.facing_db > 3.0 && r.turned_db < -3.0);
}

#[test]
fn red_swapped_channels_fail_the_head_turn() {
    let e = head_turn(Fault::SwapChannels, 3.0).expect_err("a swapped pair must fail");
    assert!(e.contains("facing"), "{e}");
}

#[test]
fn red_a_frozen_listener_fails_the_head_turn() {
    let e = head_turn(Fault::FreezeListener, 3.0).expect_err("a frozen listener must fail");
    assert!(e.contains("180"), "{e}");
}

// ---- the dull check ------------------------------------------------------------------------

/// Quarter turns: with the head turned 90 degrees to the left both speakers are on its right and
/// the left speaker is the one ahead, so the left-only signal is louder in the right ear; turned 90
/// to the right the left speaker is behind-left, so the left ear is louder.
fn quarter_turns(fault: Fault, margin_db: f32) -> Result<(f32, f32), String> {
    let mut diffs = [0.0f32; 2];
    for (k, yaw) in [90.0f32, -90.0].into_iter().enumerate() {
        let mut p = with_fault(fault);
        let mut film = left_only(0.1, 9);
        let _ = render(&mut p, &scene(yaw), 0.3, 256, &mut film);
        let b = render(&mut p, &scene(yaw), 1.0, 256, &mut film);
        diffs[k] = db(rms(&b[0])) - db(rms(&b[1]));
    }
    eprintln!("quarter turns [{fault:?}]: left minus right ear {:+.1} dB after +90 (left), {:+.1} dB after -90 (right)", diffs[0], diffs[1]);
    if diffs[0] > -margin_db {
        return Err(format!("after a 90 degree turn to the left the left ear is {:+.1} dB over the right (need {} or less)", diffs[0], -margin_db));
    }
    if diffs[1] < margin_db {
        return Err(format!("after a 90 degree turn to the right the left ear is only {:+.1} dB over the right (need {margin_db})", diffs[1]));
    }
    Ok((diffs[0], diffs[1]))
}

#[test]
fn a_quarter_turn_moves_the_sound_to_the_expected_ear() {
    quarter_turns(Fault::None, 3.0).expect("green");
}

#[test]
fn red_an_inverted_yaw_fails_the_quarter_turns() {
    let e = quarter_turns(Fault::InvertYaw, 3.0).expect_err("an inverted turn must fail");
    assert!(e.contains("90 degree"), "{e}");
    // and it is invisible to the 0 / 180 degree check, which is why the quarter turns exist
    head_turn(Fault::InvertYaw, 3.0).expect("0 and 180 degrees cannot tell yaw from inverse yaw");
}

/// Third-octave centres from 100 Hz to 12.5 kHz.
fn bands() -> Vec<(f32, f32, f32)> {
    (-10..=11)
        .map(|k| {
            let fc = 1000.0 * 2f32.powf(k as f32 / 3.0);
            (fc, fc / 2f32.powf(1.0 / 6.0), fc * 2f32.powf(1.0 / 6.0))
        })
        .collect()
}

/// Welch power spectrum (4096-point Hann, half overlap) summed over third-octave bands.
fn band_power(x: &[f32]) -> Vec<f32> {
    let n = 4096;
    let mut plan = RealFftPlanner::<f32>::new();
    let fft = plan.plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()).collect();
    let mut acc = vec![0.0f64; n / 2 + 1];
    let mut count = 0;
    let mut i = 0;
    while i + n <= x.len() {
        let mut t: Vec<f32> = x[i..i + n].iter().zip(&win).map(|(a, w)| a * w).collect();
        let mut s = fft.make_output_vec();
        fft.process(&mut t, &mut s).unwrap();
        for (a, c) in acc.iter_mut().zip(&s) {
            *a += (c.re * c.re + c.im * c.im) as f64;
        }
        count += 1;
        i += n / 2;
    }
    let hz = RATE / n as f32;
    bands()
        .iter()
        .map(|&(_, lo, hi)| {
            let (a, b) = ((lo / hz).ceil() as usize, (hi / hz).floor() as usize);
            (acc[a..=b].iter().sum::<f64>() / count as f64) as f32
        })
        .collect()
}

fn median(v: &[f32]) -> f32 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[s.len() / 2]
}

#[derive(Debug)]
struct Spectrum {
    /// Per third-octave band, dB of the spatial path (both ears' power) minus the direct path's,
    /// after removing the overall level difference.
    dev_db: Vec<f32>,
    level_db: f32,
    worst_db: f32,
    tilt_db: f32,
}

/// White noise on the left channel only, through the spatial path and through plain stereo (the
/// left channel straight to the left ear). One source, so two speakers cannot interfere. The
/// spatial path's two ears are summed in power: what the head receives, not one ear's shadow.
fn spectrum(fault: Fault, limit_db: f32, tilt_limit_db: f32) -> Result<Spectrum, String> {
    let mut p = with_fault(fault);
    let secs = 6.0;
    let sp = render(&mut p, &scene(0.0), secs, 256, left_only(0.1, 11));
    let mut direct = vec![0.0; sp[0].len()];
    left_only(0.1, 11)(&mut direct, &mut vec![0.0; sp[0].len()]);
    let skip = 9600; // the filter's start-up
    let (ps_l, ps_r) = (band_power(&sp[0][skip..]), band_power(&sp[1][skip..]));
    let pd = band_power(&direct[skip..]);
    let rel: Vec<f32> = (0..pd.len()).map(|i| 10.0 * ((ps_l[i] + ps_r[i]) / pd[i]).log10()).collect();
    let level = median(&rel);
    let dev: Vec<f32> = rel.iter().map(|r| r - level).collect();
    let cs: Vec<f32> = bands().iter().map(|b| b.0).collect();
    let mean = |lo: f32, hi: f32| {
        let v: Vec<f32> = dev.iter().zip(&cs).filter(|(_, &c)| c >= lo && c <= hi).map(|(d, _)| *d).collect();
        v.iter().sum::<f32>() / v.len() as f32
    };
    let tilt = mean(3000.0, 12600.0) - mean(100.0, 1000.0);
    let worst = dev.iter().cloned().fold(0.0f32, |a, d| if d.abs() > a.abs() { d } else { a });
    eprintln!("spectrum [{fault:?}]: overall level {level:+.1} dB vs plain stereo; worst band {worst:+.1} dB; 3-12 kHz minus 0.1-1 kHz {tilt:+.1} dB");
    for (c, d) in cs.iter().zip(&dev) {
        eprintln!("    {c:7.0} Hz {d:+6.1} dB");
    }
    let r = Spectrum { dev_db: dev, level_db: level, worst_db: worst, tilt_db: tilt };
    if worst.abs() > limit_db {
        return Err(format!("a band is {worst:+.1} dB from plain stereo (limit +-{limit_db})"));
    }
    if tilt.abs() > tilt_limit_db {
        return Err(format!("the top is {tilt:+.1} dB from the bottom (limit +-{tilt_limit_db})"));
    }
    Ok(r)
}

/// The stated band, set from the measured numbers: green worst band -8.9 dB (the HRTF's own 8-10 kHz
/// dip at this seat), the 2 kHz low-pass red -19.9 dB. No third-octave band from 100 Hz to 12.7 kHz may be
/// more than 12 dB from the plain stereo spectrum, and the 3-12 kHz mean must be within 3 dB of the
/// 0.1-1 kHz mean (green -1.7, red -10.8).
const BAND_LIMIT_DB: f32 = 12.0;
const TILT_LIMIT_DB: f32 = 3.0;

#[test]
fn the_spatial_spectrum_stays_in_the_band_of_plain_stereo() {
    let s = spectrum(Fault::None, BAND_LIMIT_DB, TILT_LIMIT_DB).expect("green");
    assert_eq!(s.dev_db.len(), 22);
    let _ = (s.level_db, s.worst_db, s.tilt_db);
}

#[test]
fn red_a_low_pass_fails_the_spectrum_band() {
    let e = spectrum(Fault::Lowpass, BAND_LIMIT_DB, TILT_LIMIT_DB).expect_err("a dull render must fail");
    eprintln!("lowpass fault: {e}");
}

// ---- distance, level, streaming ------------------------------------------------------------

#[test]
fn distance_follows_what_0_3_9_did_by_default() {
    let lv = level_match();
    assert!((speaker_gain(0.5, NEAR_M, FAR_M) - lv).abs() < 1e-6);
    assert!((speaker_gain(6.0, NEAR_M, FAR_M) - lv).abs() < 1e-6);
    assert!((speaker_gain(12.0, NEAR_M, FAR_M) - 0.5 * lv).abs() < 1e-6, "smoothstep midpoint");
    assert_eq!(speaker_gain(18.0, NEAR_M, FAR_M), 0.0);
    assert_eq!(speaker_gain(40.0, NEAR_M, FAR_M), 0.0);
}

#[test]
fn the_level_match_is_the_voice_clients() {
    assert_eq!(LEVEL_MATCH_DB, prim_voice::mixer::LEVEL_MATCH_DB);
    assert_eq!(HRTF_BYTES, prim_voice::mixer::HRTF_BYTES);
}

#[test]
fn the_stage_buffers_only_what_a_call_leaves_over() {
    let sc = scene(35.0);
    let silence = |l: &mut [f32], r: &mut [f32]| {
        l.fill(0.0);
        r.fill(0.0);
    };
    let mut p = Pump::new();
    let _ = render(&mut p, &sc, 0.25, 256, silence);
    assert_eq!(p.buffered(), 0, "calls of 256 leave nothing buffered, so the stage adds no latency");
    let mut q = Pump::new();
    let (mut a, mut b) = (vec![0.0; 100], vec![0.0; 100]);
    q.process(&sc, silence, &mut a, &mut b);
    assert_eq!(q.buffered(), 28, "a call of 100 leaves the rest of its block");
}

#[test]
fn streaming_in_odd_calls_equals_one_long_render() {
    // The same film, drawn from one generator in either case.
    let sc = scene(-20.0);
    let total = 256 * 8;
    let make = || {
        let mut n = Noise(5);
        let mut buf: Vec<(f32, f32)> = Vec::new();
        for _ in 0..total + 1024 {
            buf.push((n.next() * 0.3, n.next() * 0.3));
        }
        buf
    };
    let src = make();
    let play = |calls: &[usize]| {
        let mut pos = 0;
        let mut p = Pump::new();
        let (mut ol, mut orr) = (Vec::new(), Vec::new());
        let mut done = 0;
        for c in calls.iter().cycle() {
            let c = (*c).min(total - done);
            if c == 0 {
                break;
            }
            let (mut l, mut r) = (vec![0.0; c], vec![0.0; c]);
            p.process(
                &sc,
                |a, b| {
                    for i in 0..a.len() {
                        a[i] = src[pos + i].0;
                        b[i] = src[pos + i].1;
                    }
                    pos += a.len();
                },
                &mut l,
                &mut r,
            );
            ol.extend(l);
            orr.extend(r);
            done += c;
        }
        (ol, orr)
    };
    let a = play(&[256]);
    let b = play(&[100, 1, 255, 300, 7, 128, 129]);
    assert_eq!(a.0.len(), b.0.len());
    for i in 0..a.0.len() {
        assert_eq!(a.0[i], b.0[i], "left ear differs at {i}");
        assert_eq!(a.1[i], b.1[i], "right ear differs at {i}");
    }
}

/// Where the film's first sound arrives: an impulse on the left channel, the first output sample
/// above 10 % of the peak, in frames. This is the delay the renderer itself adds (the HRIR's own
/// onset and interaural delay), which the picture must be told about; there is no buffering on top
/// (see `any_call_size_gives_the_same_stream`).
#[test]
fn report_the_renderer_delay() {
    let mut p = Pump::new();
    let sc = scene(0.0);
    let mut first = true;
    let out = render(&mut p, &sc, 0.2, 256, |l, r| {
        l.fill(0.0);
        r.fill(0.0);
        if first {
            l[0] = 1.0;
            first = false;
        }
    });
    for (ear, name) in ["left", "right"].iter().enumerate() {
        let peak = out[ear].iter().fold(0.0f32, |a, x| a.max(x.abs()));
        let onset = out[ear].iter().position(|x| x.abs() > 0.1 * peak).unwrap();
        eprintln!("renderer delay, {name} ear: first sample over 10% of peak at frame {onset} ({:.2} ms)", onset as f32 * 1000.0 / RATE);
        assert!(onset < 96, "the renderer's own delay stays under 2 ms");
    }
}

/// The film against a voice talker 1.5 m in front, same input level, same renderer: dB of the film
/// over the talker, per ear power mean. Dialogue: the same signal on both channels.
fn movie_over_voice_db(fault: Fault) -> (f32, f32, f32) {
    let amp = 0.1;
    let mut p = with_fault(fault);
    let mut n = Noise(21);
    let mut film = vec![0.0f32; 48000];
    n.fill(&mut film, amp);
    let mut pos = 0;
    let out = render(&mut p, &scene(0.0), 1.0, 256, |l, r| {
        l.copy_from_slice(&film[pos..pos + l.len()]);
        r.copy_from_slice(&film[pos..pos + r.len()]);
        pos += l.len();
    });
    // Voice: the same noise as one talker 1.5 m ahead, prim-voice's gain law, block 480 like its mixer.
    let hrtf = Hrtf::from_bytes(prim_voice::mixer::HRTF_BYTES).unwrap();
    let mut r = Renderer::new(hrtf, RendererConfig::default()).unwrap();
    let (mut vl, mut vr) = (vec![0.0; 48000 / 480 * 480], vec![0.0; 48000 / 480 * 480]);
    let g = prim_voice::mixer::source_gain(1.5);
    for k in 0..vl.len() / 480 {
        let s = k * 480..(k + 1) * 480;
        r.render_source(0, &film[s.clone()], SourceParams { direction: [0.0, 0.0, -1.5], gain: g }, &mut vl[s.clone()], &mut vr[s]);
    }
    let both = |a: &[f32], b: &[f32]| ((rms(a).powi(2) + rms(b).powi(2)) / 2.0).sqrt();
    let movie = both(&out[0][4800..], &out[1][4800..]);
    let voice = both(&vl[4800..], &vr[4800..]);
    (db(movie), db(voice), db(movie) - db(voice))
}

/// Gate: at the default seat the film is within +-3 dB of a talker at 1.5 m.
const LEVEL_GATE_DB: f32 = 3.0;

fn level_gate(fault: Fault) -> Result<f32, String> {
    let (m, v, d) = movie_over_voice_db(fault);
    eprintln!("level [{fault:?}]: film {m:.1} dBFS rms per ear; a talker at 1.5 m {v:.1} dBFS; film is {d:+.1} dB against the talker (same input level)");
    if !(m.is_finite() && v.is_finite() && v > -80.0) {
        return Err("a level is not finite or the talker is silent".into());
    }
    if d.abs() > LEVEL_GATE_DB {
        return Err(format!("the film is {d:+.1} dB against a talker at 1.5 m (gate +-{LEVEL_GATE_DB})"));
    }
    Ok(d)
}

#[test]
fn the_film_is_within_3_db_of_a_talker_at_1_5_m() {
    level_gate(Fault::None).expect("green");
}

#[test]
fn red_a_film_6_db_too_hot_fails_the_level_gate() {
    let e = level_gate(Fault::Hot).expect_err("a +6 dB film must fail");
    assert!(e.contains("against a talker"), "{e}");
}

/// Two correlated channels (centre dialogue) add before Master: the peak of a full-scale signal in
/// both channels, at the seat and 0.5 m from a speaker, whatever the frequency.
fn peak_full_scale(listener: Listener, fault: Fault) -> f32 {
    let mut worst = 0.0f32;
    let sc = Scene::new(SPEAKERS, listener);
    let mut inputs: Vec<Vec<f32>> = Vec::new();
    for f in [60.0f32, 200.0, 500.0, 1000.0, 2000.0, 3500.0, 5000.0, 8000.0, 12000.0] {
        inputs.push((0..24000).map(|i| (2.0 * std::f32::consts::PI * f * i as f32 / RATE).sin()).collect());
    }
    // full-scale square and uniform noise (worst crest).
    inputs.push((0..24000).map(|i| if (i / 48) % 2 == 0 { 1.0 } else { -1.0 }).collect());
    let mut n = Noise(5);
    let mut nz = vec![0.0; 24000];
    n.fill(&mut nz, 1.0);
    inputs.push(nz);
    for x in &inputs {
        let mut p = with_fault(fault);
        let mut pos = 0;
        let out = render(&mut p, &sc, 0.5, 256, |l, r| {
            l.copy_from_slice(&x[pos..pos + l.len()]);
            r.copy_from_slice(&x[pos..pos + r.len()]);
            pos += l.len();
        });
        for e in &out {
            worst = worst.max(e.iter().fold(0.0f32, |a, v| a.max(v.abs())));
        }
    }
    worst
}

fn headroom(fault: Fault) -> Result<(f32, f32), String> {
    let seat = peak_full_scale(Listener::at_yaw(SEAT, 0.0), fault);
    // 0.5 m from the left speaker, facing it and facing the screen, ear height.
    let near_l = peak_full_scale(Listener::at_yaw([-2.0, 1.1458, -1.5], 0.0), fault);
    let near_r = peak_full_scale(Listener::at_yaw([2.0, 1.1458, -1.5], 0.0), fault);
    let near = near_l.max(near_r);
    eprintln!("headroom [{fault:?}]: peak of a full-scale signal in both channels: {seat:.3} at the seat, {near:.3} 0.5 m from a speaker (1.0 = 0 dBFS)");
    if seat > 1.0 || near > 1.0 {
        return Err(format!("peak {:.3} exceeds 0 dBFS", seat.max(near)));
    }
    Ok((seat, near))
}

#[test]
fn full_scale_dialogue_cannot_clip_master() {
    headroom(Fault::None).expect("the stage bounds its output");
}

#[test]
fn red_without_the_bound_full_scale_dialogue_clips() {
    let e = headroom(Fault::Unbounded).expect_err("unbounded output must exceed 0 dBFS");
    assert!(e.contains("exceeds 0 dBFS"), "{e}");
}


#[test]
fn the_soft_limit_is_transparent_below_the_knee_and_bounded_above() {
    for i in -800..=800 {
        let x = i as f32 / 1000.0;
        assert_eq!(soft_limit(x), x);
    }
    let mut prev = 0.0;
    for i in 0..=2000 {
        let y = soft_limit(i as f32 / 100.0);
        assert!(y <= 1.0 && y >= prev, "monotone and not over 1.0: {y}");
        prev = y;
    }
    assert!(soft_limit(f32::MAX) <= 1.0);
}
