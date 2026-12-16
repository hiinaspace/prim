// SPDX-License-Identifier: Apache-2.0
// Model weights and architecture: Basis OpenLipSync (Apache-2.0), see native/viseme-model/NOTICE.md.
//! Streaming evaluator for the OpenLipSync viseme TCN, in plain Rust.
//!
//! One [`Model::step`] takes one raw-dB mel frame (80 bins, 10 ms hop; the graph applies its own
//! CMVN) and returns the 15 viseme logits (apply a sigmoid for weights). The state is the ten explicit
//! convolution caches of the ONNX model, so a speaker owns a [`State`] and shares the [`Model`].
//!
//! Layout differs from the ONNX file in one way: caches are time-major (`[2*dilation][256]`,
//! oldest row first) so the depthwise convolution and the shift are contiguous over channels.
//! [`State::cache_ncl`] converts one back to the ONNX `[256][2*dilation]` layout.
pub mod frontend;
pub mod onnx;
pub mod stream;

/// How open the mouth is for one hop of weights, as `client/avatar/expressions.gd` mixes it before smoothing:
/// closure from sil/PP, the vowel shapes (consonants as the table's vowel mixtures), summed deformation limited to 1,
/// the largest shape. 0 closed, about 1 wide open.
pub fn mouth_open(w: &[f32; VISEMES]) -> f32 {
    const VOWELS: [usize; 5] = [10, 12, 14, 11, 13]; // aa ih ou ee oh
    const MIX: [(usize, [f32; 5]); 8] = [
        (2, [0.0, 0.30, 0.0, 0.0, 0.0]),
        (3, [0.25, 0.15, 0.0, 0.0, 0.0]),
        (4, [0.15, 0.35, 0.0, 0.0, 0.0]),
        (5, [0.30, 0.15, 0.0, 0.0, 0.0]),
        (6, [0.0, 0.55, 0.15, 0.0, 0.0]),
        (7, [0.0, 0.45, 0.0, 0.0, 0.0]),
        (8, [0.0, 0.25, 0.0, 0.0, 0.0]),
        (9, [0.0, 0.15, 0.25, 0.0, 0.0]),
    ];
    let closure = w[0].max(w[1]);
    let mut v = [0f32; 5];
    for (k, &i) in VOWELS.iter().enumerate() {
        v[k] += w[i] * (1.0 - closure);
    }
    for (i, mix) in MIX {
        let t = w[i] * (1.0 - closure);
        for k in 0..5 {
            v[k] += t * mix[k];
        }
    }
    let sum: f32 = v.iter().sum();
    v.iter().cloned().fold(0.0, f32::max) / sum.max(1.0)
}

pub const CHANNELS: usize = 256;
pub const HIDDEN: usize = 512;
pub const MELS: usize = 80;
pub const VISEMES: usize = 15;
pub const BLOCKS: usize = 10;
/// Dilation of each block's kernel-3 depthwise convolution; the cache holds `2 * dilation` frames.
pub const DILATIONS: [usize; BLOCKS] = [1, 2, 4, 8, 16, 32, 1, 2, 4, 8];
pub const LAYER_NORM_EPS: f32 = 1e-5;
pub const NAMES: [&str; VISEMES] = [
    "sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou",
];

/// Intermediate values the oracle tests compare layer by layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    InputProj,
    /// Block `b`: LayerNorm output.
    Ln(usize),
    /// Block `b`: depthwise convolution output.
    Dw(usize),
    /// Block `b`: first pointwise convolution output (before GELU).
    Pw1(usize),
    /// Block `b`: second pointwise convolution output.
    Pw2(usize),
    /// Block `b`: residual stream after the block.
    Res(usize),
    /// Block `b`: cache after this step, time-major.
    Cache(usize),
    OutNorm,
}

struct Block {
    ln_w: Vec<f32>,
    ln_b: Vec<f32>,
    /// Depthwise taps: `dw[k][c]` multiplies the frame at cache position `k * dilation`.
    dw: [Vec<f32>; 3],
    dw_b: Vec<f32>,
    pw1_t: Vec<f32>, // [CHANNELS][HIDDEN]
    pw1_b: Vec<f32>,
    pw2_t: Vec<f32>, // [HIDDEN][CHANNELS]
    pw2_b: Vec<f32>,
}

/// Immutable weights; cheap to share across speakers by reference.
pub struct Model {
    cmvn_mean: Vec<f32>,
    cmvn_std: Vec<f32>,
    in_t: Vec<f32>, // [MELS][CHANNELS]
    in_b: Vec<f32>,
    blocks: Vec<Block>,
    out_w: Vec<f32>,
    out_b: Vec<f32>,
    head_w: Vec<f32>, // [CHANNELS][VISEMES]
    head_b: Vec<f32>,
}

/// One speaker's streaming state: the ten caches plus scratch (no allocation per step).
#[derive(Clone)]
pub struct State {
    caches: Vec<Vec<f32>>,
    x: Vec<f32>,
    n: Vec<f32>,
    dw: Vec<f32>,
    h: Vec<f32>,
}

impl State {
    pub fn new() -> Self {
        State {
            caches: DILATIONS
                .iter()
                .map(|d| vec![0.0; 2 * d * CHANNELS])
                .collect(),
            x: vec![0.0; CHANNELS],
            n: vec![0.0; CHANNELS],
            dw: vec![0.0; CHANNELS],
            h: vec![0.0; HIDDEN],
        }
    }
    /// Cache `i` as the ONNX `cache_i` tensor, `[256][2*dilation]` row-major.
    pub fn cache_ncl(&self, i: usize) -> Vec<f32> {
        let len = 2 * DILATIONS[i];
        let mut out = vec![0.0; CHANNELS * len];
        for t in 0..len {
            for c in 0..CHANNELS {
                out[c * len + t] = self.caches[i][t * CHANNELS + c];
            }
        }
        out
    }
}
impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub struct LoadError(pub String);
impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "viseme model: {}", self.0)
    }
}
impl std::error::Error for LoadError {}

fn transpose(w: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    let mut t = vec![0.0; w.len()];
    for r in 0..rows {
        for c in 0..cols {
            t[c * rows + r] = w[r * cols + c];
        }
    }
    t
}

impl Model {
    /// Read the weights from the model file the repo already ships (`native/viseme-model/model.onnx`).
    pub fn load(path: &std::path::Path) -> Result<Self, LoadError> {
        let len = std::fs::metadata(path)
            .map_err(|e| LoadError(format!("{}: {e}", path.display())))?
            .len();
        if len > onnx::MAX_FILE_BYTES as u64 {
            return Err(LoadError(format!(
                "{}: {len} bytes is over the {} byte limit",
                path.display(),
                onnx::MAX_FILE_BYTES
            )));
        }
        let bytes =
            std::fs::read(path).map_err(|e| LoadError(format!("{}: {e}", path.display())))?;
        Self::from_onnx(&bytes)
    }

    /// Take the float32 initializers out of an ONNX file's bytes (original names; the head matrix is
    /// the unnamed-by-the-exporter `onnx::MatMul_401`, shape `[256][15]`). The graph itself is not
    /// interpreted: the architecture is this crate's code, checked against ORT by the oracle tests.
    pub fn from_onnx(bytes: &[u8]) -> Result<Self, LoadError> {
        let t = onnx::parse(bytes).map_err(LoadError)?;
        let get = |name: &str, shape: &[usize]| t.f32(name, shape).map_err(LoadError);
        let mut blocks = Vec::new();
        for b in 0..BLOCKS {
            let p = format!("m.blocks.{b}.");
            let dw_w = get(&format!("{p}dw.weight"), &[CHANNELS, 1, 3])?; // [c][k]
            let tap = |k: usize| (0..CHANNELS).map(|c| dw_w[c * 3 + k]).collect::<Vec<_>>();
            blocks.push(Block {
                ln_w: get(&format!("{p}norm.weight"), &[CHANNELS])?,
                ln_b: get(&format!("{p}norm.bias"), &[CHANNELS])?,
                dw: [tap(0), tap(1), tap(2)],
                dw_b: get(&format!("{p}dw.bias"), &[CHANNELS])?,
                pw1_t: transpose(
                    &get(&format!("{p}pw1.weight"), &[HIDDEN, CHANNELS, 1])?,
                    HIDDEN,
                    CHANNELS,
                ),
                pw1_b: get(&format!("{p}pw1.bias"), &[HIDDEN])?,
                pw2_t: transpose(
                    &get(&format!("{p}pw2.weight"), &[CHANNELS, HIDDEN, 1])?,
                    CHANNELS,
                    HIDDEN,
                ),
                pw2_b: get(&format!("{p}pw2.bias"), &[CHANNELS])?,
            });
        }
        Ok(Model {
            cmvn_mean: get("m.cmvn.mean", &[MELS])?,
            cmvn_std: get("m.cmvn.std", &[MELS])?,
            in_t: transpose(
                &get("m.input_proj.weight", &[CHANNELS, MELS, 1])?,
                CHANNELS,
                MELS,
            ),
            in_b: get("m.input_proj.bias", &[CHANNELS])?,
            blocks,
            out_w: get("m.out_norm.weight", &[CHANNELS])?,
            out_b: get("m.out_norm.bias", &[CHANNELS])?,
            head_w: get("onnx::MatMul_401", &[CHANNELS, VISEMES])?,
            head_b: get("m.head.bias", &[VISEMES])?,
        })
    }

    /// One 10 ms step: raw-dB mel in, 15 logits out. Advances `state`.
    pub fn step(&self, state: &mut State, mel: &[f32; MELS]) -> [f32; VISEMES] {
        self.step_traced(state, mel, &mut |_, _| {})
    }

    /// As [`Model::step`], reporting each intermediate to `tap`.
    pub fn step_traced(
        &self,
        s: &mut State,
        mel: &[f32; MELS],
        tap: &mut impl FnMut(Tap, &[f32]),
    ) -> [f32; VISEMES] {
        let mut norm = [0.0f32; MELS];
        for i in 0..MELS {
            norm[i] = (mel[i] - self.cmvn_mean[i]) / self.cmvn_std[i];
        }
        matvec(&norm, &self.in_t, &self.in_b, &mut s.x);
        tap(Tap::InputProj, &s.x);
        for (b, blk) in self.blocks.iter().enumerate() {
            let d = DILATIONS[b];
            layer_norm(&s.x, &blk.ln_w, &blk.ln_b, &mut s.n);
            tap(Tap::Ln(b), &s.n);
            // Window = cache (2d rows) ++ new row; taps at window positions 0, d, 2d.
            #[cfg(not(feature = "mutant-wrong-dilation"))]
            let mid = d;
            #[cfg(feature = "mutant-wrong-dilation")]
            let mid = d - 1;
            let cache = &mut s.caches[b];
            for c in 0..CHANNELS {
                s.dw[c] = blk.dw_b[c]
                    + blk.dw[0][c] * cache[c]
                    + blk.dw[1][c] * cache[mid * CHANNELS + c]
                    + blk.dw[2][c] * s.n[c];
            }
            tap(Tap::Dw(b), &s.dw);
            // New cache = window[1..]: shift rows up by one, newest normed frame last.
            #[cfg(not(feature = "mutant-wrong-cache-shift"))]
            cache.copy_within(CHANNELS.., 0);
            let last = (2 * d - 1) * CHANNELS;
            cache[last..last + CHANNELS].copy_from_slice(&s.n);
            tap(Tap::Cache(b), cache);
            matvec(&s.dw, &blk.pw1_t, &blk.pw1_b, &mut s.h);
            tap(Tap::Pw1(b), &s.h);
            for v in s.h.iter_mut() {
                *v = gelu(*v);
            }
            matvec(&s.h, &blk.pw2_t, &blk.pw2_b, &mut s.n);
            tap(Tap::Pw2(b), &s.n);
            for c in 0..CHANNELS {
                s.x[c] += s.n[c];
            }
            tap(Tap::Res(b), &s.x);
        }
        layer_norm(&s.x, &self.out_w, &self.out_b, &mut s.n);
        tap(Tap::OutNorm, &s.n);
        let mut logits = [0.0; VISEMES];
        matvec(&s.n, &self.head_w, &self.head_b, &mut logits);
        logits
    }
}

/// `y = b + x * Wt`, `Wt` row-major `[x.len()][y.len()]`. Four input rows per pass over `y` so the
/// inner loop (contiguous over outputs, no reduction) autovectorises and `y` is touched a quarter as often.
fn matvec(x: &[f32], wt: &[f32], b: &[f32], y: &mut [f32]) {
    let n = y.len();
    debug_assert_eq!(wt.len(), x.len() * n);
    y.copy_from_slice(b);
    let mut quads = x.chunks_exact(4);
    let mut rows = wt.chunks_exact(4 * n);
    for (xs, ws) in (&mut quads).zip(&mut rows) {
        let (w0, rest) = ws.split_at(n);
        let (w1, rest) = rest.split_at(n);
        let (w2, w3) = rest.split_at(n);
        let (x0, x1, x2, x3) = (xs[0], xs[1], xs[2], xs[3]);
        for o in 0..n {
            y[o] += x0 * w0[o] + x1 * w1[o] + x2 * w2[o] + x3 * w3[o];
        }
    }
    for (xi, w) in quads
        .remainder()
        .iter()
        .zip(rows.remainder().chunks_exact(n))
    {
        for o in 0..n {
            y[o] += xi * w[o];
        }
    }
}

fn layer_norm(x: &[f32], w: &[f32], b: &[f32], out: &mut [f32]) {
    let n = x.len() as f32;
    let mean = x.iter().sum::<f32>() / n;
    let var = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
    let inv = 1.0 / (var + LAYER_NORM_EPS).sqrt();
    for i in 0..x.len() {
        out[i] = (x[i] - mean) * inv * w[i] + b[i];
    }
}

/// Exact GELU as the graph writes it: `x * (erf(x / sqrt 2) + 1) * 0.5`.
#[inline]
fn gelu(x: f32) -> f32 {
    x * (erf(x * std::f32::consts::FRAC_1_SQRT_2) + 1.0) * 0.5
}

/// erf, f32. Abramowitz and Stegun 7.1.26 (absolute error under 1.5e-7).
#[inline]
#[allow(clippy::excessive_precision)] // the published constants, kept as printed
pub fn erf(x: f32) -> f32 {
    let a = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t
        + 0.254829592)
        * t;
    let r = 1.0 - poly * (-a * a).exp();
    if x < 0.0 {
        -r
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// erf by its Kummer series in f64 (all terms positive, stable for |x| < 6).
    fn erf_ref(x: f64) -> f64 {
        let a = x.abs();
        if a > 6.0 {
            return x.signum();
        }
        let (mut term, mut sum, mut n) = (a, a, 0.0);
        while term > 1e-18 * sum {
            n += 1.0;
            term *= 2.0 * a * a / (2.0 * n + 1.0);
            sum += term;
        }
        x.signum() * 2.0 / std::f64::consts::PI.sqrt() * (-a * a).exp() * sum
    }

    #[test]
    fn erf_matches_series() {
        let mut worst = 0.0f64;
        for i in -800..=800 {
            let x = i as f32 * 0.01;
            worst = worst.max((erf(x) as f64 - erf_ref(x as f64)).abs());
        }
        assert!(worst < 4e-7, "erf worst abs error {worst}");
    }

    #[test]
    fn rejects_garbage_weights() {
        assert!(Model::from_onnx(&[0x3a, 0x02, 0x08]).is_err());
        assert!(Model::from_onnx(&[]).is_err());
    }
}
