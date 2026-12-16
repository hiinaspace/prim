//! Level dependence of the evaluator chain (mel frontend -> TCN -> sigmoid): the same recorded speech at
//! several levels. Needs the speech fixture (`tools/fetch-viseme-fixture.py`, 16 kHz f32le) at
//! `PRIM_VISEME_SPEECH` or `.local/viseme/speech-16000.f32` under the repo, so they are `#[ignore]`d in a plain
//! `cargo test`: run them with `--ignored` (or `--include-ignored`). The diagnostic tables print with `--nocapture`.
use prim_viseme::{stream::Analyzer, Model, VISEMES};

fn speech() -> Option<Vec<f32>> {
    let p = std::env::var_os("PRIM_VISEME_SPEECH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local/viseme/speech-16000.f32"));
    let b = std::fs::read(&p).ok()?;
    Some(b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
}

fn rms_db(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-20).log10()
}

fn model() -> Model {
    Model::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/viseme-model/model.onnx").as_path()).unwrap()
}

fn run(m: &Model, pcm: &[f32]) -> Vec<[f32; VISEMES]> {
    let mut a = Analyzer::new();
        let mut out = vec![];
    for c in pcm.chunks(480) {
        a.push(m, c, 16000, |w| out.push(w));
    }
    out
}

/// The vowel mixtures of client/avatar/expressions.gd (aa ih ou ee oh) for each viseme.
const VOWELS: [usize; 5] = [10, 12, 14, 11, 13];
fn approx(i: usize) -> [f32; 5] {
    match i {
        2 => [0.0, 0.30, 0.0, 0.0, 0.0],
        3 => [0.25, 0.15, 0.0, 0.0, 0.0],
        4 => [0.15, 0.35, 0.0, 0.0, 0.0],
        5 => [0.30, 0.15, 0.0, 0.0, 0.0],
        6 => [0.0, 0.55, 0.15, 0.0, 0.0],
        7 => [0.0, 0.45, 0.0, 0.0, 0.0],
        8 => [0.0, 0.25, 0.0, 0.0, 0.0],
        9 => [0.0, 0.15, 0.25, 0.0, 0.0],
        _ => [0.0; 5],
    }
}

/// The mouth opening one hop of weights gives, as client/avatar/expressions.gd computes it before smoothing:
/// closure from sil/PP, vowel shapes mixed, summed deformation limited to 1; the largest shape value.
fn opening(w: &[f32; VISEMES]) -> f32 {
    let closure = w[0].max(w[1]);
    let mut v = [0f32; 5];
    for i in 2..VISEMES {
        let t = w[i] * (1.0 - closure);
        if let Some(k) = VOWELS.iter().position(|&x| x == i) {
            v[k] += t;
        } else {
            for (k, a) in approx(i).iter().enumerate() {
                v[k] += t * a;
            }
        }
    }
    let sum: f32 = v.iter().sum();
    let scale = 1.0 / sum.max(1.0);
    v.iter().cloned().fold(0.0, f32::max) * scale
}

fn pct(v: &mut Vec<f32>, p: f32) -> f32 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f32 * p) as usize]
}

#[test]
#[ignore = "prints the level table (diagnostic)"]
fn table() {
    let Some(s) = speech() else { return eprintln!("no fixture") };
    let m = model();
    let body = &s[..s.len() - 16000];
    let base = rms_db(body);
    eprintln!("fixture speech rms {base:.1} dBFS");
    for lvl in [-60.0f32, -55.0, -50.0, -45.0, -40.0, -35.0, -30.0, -25.0, -15.0, -6.0] {
        let g = 10f32.powf((lvl - base) / 20.0);
        let x: Vec<f32> = s.iter().map(|v| (v * g).clamp(-1.0, 1.0)).collect();
        let w = run(&m, &x);
        let n = w.len() - 100; // the padded second of silence is the last 100 hops
        let mut open: Vec<f32> = w[..n].iter().map(opening).collect();
        let tail: Vec<f32> = w[n..].iter().map(opening).collect();
        let mut sil: Vec<f32> = w[..n].iter().map(|h| h[0]).collect();
        eprintln!(
            "{lvl:6.1} dBFS: open p50 {:.3} p90 {:.3} max {:.3} | sil p10 {:.3} p50 {:.3} | pad open max {:.3}",
            pct(&mut open.clone(), 0.5), pct(&mut open, 0.9), tail.iter().cloned().fold(0.0, f32::max).max(0.0) * 0.0 + open_max(&w[..n]),
            pct(&mut sil.clone(), 0.1), pct(&mut sil, 0.5), tail.iter().cloned().fold(0.0, f32::max)
        );
    }
}
fn open_max(w: &[[f32; VISEMES]]) -> f32 {
    w.iter().map(opening).fold(0.0, f32::max)
}

/// Deterministic pink-ish noise (Voss-McCartney style sum of one-pole filtered white), unit RMS.
fn pink(n: usize, seed: u64) -> Vec<f32> {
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
#[ignore = "prints the noise table (diagnostic)"]
fn noise_table() {
    let Some(s) = speech() else { return eprintln!("no fixture") };
    let m = model();
    let base = rms_db(&s[..s.len() - 16000]);
    for floor in [-60.0f32, -50.0, -45.0, -40.0, -35.0] {
        eprintln!("-- pink noise floor {floor} dBFS");
        for lvl in [-50.0f32, -40.0, -30.0, -20.0, -10.0] {
            let g = 10f32.powf((lvl - base) / 20.0);
            let nz = pink(s.len(), 7);
            let ng = 10f32.powf(floor / 20.0);
            let x: Vec<f32> = s.iter().zip(&nz).map(|(v, n)| (v * g + n * ng).clamp(-1.0, 1.0)).collect();
            let w = run(&m, &x);
            let n = w.len() - 100;
            let mut open: Vec<f32> = w[..n].iter().map(opening).collect();
            let mut pad: Vec<f32> = w[n..].iter().map(opening).collect();
            eprintln!("  speech {lvl:6.1}: open p50 {:.3} p90 {:.3} | pad (noise only) open p50 {:.3} max {:.3}", pct(&mut open.clone(), 0.5), pct(&mut open, 0.9), pct(&mut pad.clone(), 0.5), pct(&mut pad, 1.0));
        }
    }
}

#[test]
#[ignore = "prints the 48 kHz table (diagnostic)"]
fn rate48_table() {
    let Some(b) = std::fs::read(std::env::var("PRIM_VISEME_SPEECH48").unwrap_or_default()).ok() else { return eprintln!("no 48k fixture") };
    let s: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
    let m = model();
    let base = rms_db(&s[..s.len() - 48000]);
    for lvl in [-60.0f32, -50.0, -40.0, -30.0, -20.0, -10.0] {
        let g = 10f32.powf((lvl - base) / 20.0);
        let x: Vec<f32> = s.iter().map(|v| (v * g).clamp(-1.0, 1.0)).collect();
        let mut a = Analyzer::new();
        let mut w = vec![];
        for c in x.chunks(96) {
            a.push(&m, c, 48000, |h| w.push(h));
        }
        let n = w.len() - 100;
        let mut open: Vec<f32> = w[..n].iter().map(opening).collect();
        eprintln!("48k {lvl:6.1}: open p50 {:.3} p90 {:.3} max {:.3}", pct(&mut open.clone(), 0.5), pct(&mut open, 0.9), open_max(&w[..n]));
    }
}

#[test]
#[ignore = "prints the microphone defects table (diagnostic)"]
fn mic_defects() {
    let Some(s) = speech() else { return eprintln!("no fixture") };
    let m = model();
    let base = rms_db(&s[..s.len() - 16000]);
    for lvl in [-40.0f32, -30.0, -20.0] {
        let g = 10f32.powf((lvl - base) / 20.0);
        let clean: Vec<f32> = s.iter().map(|v| v * g).collect();
        let mut cases: Vec<(&str, Vec<f32>)> = vec![("clean", clean.clone())];
        for (name, a) in [("lowpass ~3k", 0.5f32), ("lowpass ~1.2k", 0.3)] {
            let mut st = [0f32; 4];
            cases.push((name, clean.iter().map(|&x| { let mut y = x; for z in st.iter_mut() { *z += a * (y - *z); y = *z; } y }).collect()));
        }
        cases.push(("dc 0.02", clean.iter().map(|v| v + 0.02).collect()));
        cases.push(("hum 50Hz -35dBFS", clean.iter().enumerate().map(|(i, v)| v + 0.0178 * 1.414 * (i as f32 * 2.0 * std::f32::consts::PI * 50.0 / 16000.0).sin()).collect()));
        cases.push(("hum 120Hz -30dBFS", clean.iter().enumerate().map(|(i, v)| v + 0.0316 * 1.414 * (i as f32 * 2.0 * std::f32::consts::PI * 120.0 / 16000.0).sin()).collect()));
        for (name, x) in cases {
            let w = run(&m, &x);
            let n = w.len() - 100;
            let mut open: Vec<f32> = w[..n].iter().map(opening).collect();
            eprintln!("speech {lvl:6.1} {name:18}: open p50 {:.3} p90 {:.3}", pct(&mut open.clone(), 0.5), pct(&mut open, 0.9));
        }
    }
}

// ---- the oracles

fn peak_open(w: &[[f32; VISEMES]]) -> f32 {
    w.iter().map(opening).fold(0.0, f32::max)
}

/// The same speech at each of `levels` (dBFS RMS of the speech itself): p50 and p90 of the mouth opening over the
/// words, and the highest opening.
fn at_levels(levels: &[f32]) -> Vec<(f32, f32, f32, f32)> {
    let s = speech().expect("the speech fixture (tools/fetch-viseme-fixture.py)");
    let m = model();
    let base = rms_db(&s[..s.len() - 16000]);
    levels
        .iter()
        .map(|&lvl| {
            let g = 10f32.powf((lvl - base) / 20.0);
            let x: Vec<f32> = s.iter().map(|v| v * g).collect();
            let w = run(&m, &x);
            let n = w.len() - 100;
            let mut open: Vec<f32> = w[..n].iter().map(opening).collect();
            (lvl, pct(&mut open.clone(), 0.5), pct(&mut open, 0.9), peak_open(&w[..n]))
        })
        .collect()
}

/// Quiet, normal and loud speech give similar mouth movement: p50, p90 and the peak within 1.5x of each other, and
/// well open.
#[test]
#[ignore = "needs the speech fixture"]
fn mouth_movement_is_level_independent() {
    let r = at_levels(&[-40.0, -25.0, -10.0]);
    for (name, pick) in [("p50", 1usize), ("p90", 2), ("peak", 3)] {
        let v: Vec<f32> = r.iter().map(|t| [t.0, t.1, t.2, t.3][pick]).collect();
        let (lo, hi) = (v.iter().cloned().fold(f32::MAX, f32::min), v.iter().cloned().fold(0.0, f32::max));
        assert!(hi / lo <= 1.5, "{name} opening varies {:.2}x over -40/-25/-10 dBFS: {r:?}", hi / lo);
    }
    assert!(r.iter().all(|t| t.1 > 0.2 && t.2 > 0.5 && t.3 > 0.8), "the mouth is not open enough: {r:?}");
}

/// Silence, a mute (zeros) and a low noise floor keep the mouth closed.
#[test]
#[ignore = "needs the speech fixture"]
fn silence_and_low_noise_stay_closed() {
    let s = speech().expect("the speech fixture");
    let m = model();
    let n = s.len();
    let mut cases: Vec<(String, Vec<f32>)> = vec![("digital silence".into(), vec![0.0; n])];
    for (db, name) in [(-50.0f32, "pink -50 dBFS"), (-60.0, "pink -60 dBFS")] {
        cases.push((name.into(), pink(n, 3).iter().map(|v| v * 10f32.powf(db / 20.0)).collect()));
    }
    for (name, x) in cases {
        let w = run(&m, &x);
        let open = peak_open(&w[50..]);
        assert!(open < 0.05, "{name}: the mouth opened to {open}");
    }
}
