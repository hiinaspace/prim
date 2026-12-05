//! Movie sound from the theater speakers.
//!
//! A stereo film is two mono channels. Each is a point source at the position of its speaker (the
//! `PRIM_world` speaker nodes), heard from the listener's head, rendered with prim-hrtf into two
//! ears. No Godot types: the Godot side (`native/src/movie.rs`) pulls the film's channels, hands
//! them to [`Pump::process`] with the listener's pose, and plays what comes back.
//!
//! Coordinates are Godot's: the listener looks down its local -z, +x is its right, +y up.

use std::collections::VecDeque;

use prim_hrtf::{voice_falloff, Hrtf, Renderer, RendererConfig, SourceParams};

/// The HRTF is baked at this rate; the Godot side pulls the film at it.
pub const SAMPLE_RATE: u32 = 48_000;
/// Samples per HRTF render call (2.7 ms). A multiple of nothing Godot asks for in ones, but
/// Godot's resampler asks in 256s, so the usual call has no leftover.
pub const BLOCK: usize = 128;

/// What 0.3.9 did by default (`project/main.gd` `movie_near_radius`, `movie_far_radius`): full
/// level to 6 m, a smoothstep to silence at 18 m.
pub const NEAR_M: f32 = 6.0;
pub const FAR_M: f32 = 18.0;

/// prim-hrtf renders this much louder than the Steam Audio path 0.3.9 used (round R2a). Scaling
/// by it keeps the film as loud as it was and level with voice (`prim_voice::mixer::LEVEL_MATCH_DB`,
/// kept equal by a test).
pub const LEVEL_MATCH_DB: f32 = -4.7;

pub fn level_match() -> f32 {
    10f32.powf(LEVEL_MATCH_DB / 20.0)
}

/// The baked CIPIC subject 124 the voice client uses (attribution in `crates/prim-voice/README.md`).
pub static HRTF_BYTES: &[u8] = include_bytes!("../../prim-voice/data/cipic_124.phrtf");

/// A listener: where the head is and which way it faces. `axes` are the head's local x (right),
/// y (up) and z (back) as world vectors, i.e. the columns of a Godot `Basis`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    pub pos: [f32; 3],
    pub axes: [[f32; 3]; 3],
}

impl Listener {
    /// At `pos`, turned `yaw_deg` counter-clockwise seen from above (0 faces world -z).
    pub fn at_yaw(pos: [f32; 3], yaw_deg: f32) -> Listener {
        let (s, c) = yaw_deg.to_radians().sin_cos();
        Listener { pos, axes: [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c]] }
    }

    /// `world` vector in the listener's own frame.
    pub fn local(&self, v: [f32; 3]) -> [f32; 3] {
        let d = |a: [f32; 3]| a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
        [d(self.axes[0]), d(self.axes[1]), d(self.axes[2])]
    }
}

/// Where everything is for one render call.
#[derive(Clone, Copy, Debug)]
pub struct Scene {
    /// World positions of the left and right speakers.
    pub speakers: [[f32; 3]; 2],
    pub listener: Listener,
    pub near: f32,
    pub far: f32,
}

impl Scene {
    pub fn new(speakers: [[f32; 3]; 2], listener: Listener) -> Scene {
        Scene { speakers, listener, near: NEAR_M, far: FAR_M }
    }
}

/// Deliberate faults, for the oracles to be seen red on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fault {
    #[default]
    None,
    /// Each channel plays from the other speaker.
    SwapChannels,
    /// The listener stays where it was in the first block rendered.
    FreezeListener,
    /// A one-pole low-pass at 2 kHz on both ears: the dull sound.
    Lowpass,
    /// The head's turn is applied backwards (inverse rotation): right at 0 and 180 degrees,
    /// wrong at 90.
    InvertYaw,
    /// The film is 6 dB hotter than the level match says.
    Hot,
    /// The output bound is off.
    Unbounded,
}

impl Fault {
    pub fn parse(s: &str) -> Fault {
        match s {
            "swap" => Fault::SwapChannels,
            "freeze" => Fault::FreezeListener,
            "lowpass" => Fault::Lowpass,
            "invert" => Fault::InvertYaw,
            "hot" => Fault::Hot,
            "unbounded" => Fault::Unbounded,
            _ => Fault::None,
        }
    }
}

/// Gain of a speaker `distance` metres from the listener: 0.3.9's law, level matched.
pub fn speaker_gain(distance: f32, near: f32, far: f32) -> f32 {
    voice_falloff(distance, near, far) * level_match()
}

pub struct Spatializer {
    renderer: Renderer,
    fault: Fault,
    frozen: Option<Listener>,
    lp: [f32; 2],
}

impl Default for Spatializer {
    fn default() -> Self {
        Self::new()
    }
}

impl Spatializer {
    pub fn new() -> Spatializer {
        let hrtf = Hrtf::from_bytes(HRTF_BYTES).expect("bundled HRTF");
        let cfg = RendererConfig { sample_rate: SAMPLE_RATE, block: BLOCK, max_sources: 2, ..RendererConfig::default() };
        Spatializer { renderer: Renderer::new(hrtf, cfg).expect("renderer"), fault: Fault::None, frozen: None, lp: [0.0; 2] }
    }

    pub fn set_fault(&mut self, fault: Fault) {
        self.fault = fault;
        self.frozen = None;
    }

    pub fn fault(&self) -> Fault {
        self.fault
    }

    /// Forget filter history (a new file, a seek): the next block starts clean.
    pub fn reset(&mut self) {
        for slot in 0..2 {
            self.renderer.reset_source(slot);
        }
        self.lp = [0.0; 2];
    }

    /// The listener the next block is rendered for (the frozen one under that fault).
    fn effective_listener(&mut self, scene: &Scene) -> Listener {
        if self.fault == Fault::FreezeListener {
            *self.frozen.get_or_insert(scene.listener)
        } else if self.fault == Fault::InvertYaw {
            let a = scene.listener.axes;
            Listener { pos: scene.listener.pos, axes: [[a[0][0], a[1][0], a[2][0]], [a[0][1], a[1][1], a[2][1]], [a[0][2], a[1][2], a[2][2]]] }
        } else {
            scene.listener
        }
    }

    /// Direction (listener-local) and gain each channel is rendered with, for diagnostics.
    pub fn placements(&mut self, scene: &Scene) -> [([f32; 3], f32, f32); 2] {
        let l = self.effective_listener(scene);
        let map = if self.fault == Fault::SwapChannels { [1, 0] } else { [0, 1] };
        std::array::from_fn(|i| {
            let d = sub(scene.speakers[map[i]], l.pos);
            let dist = norm(d);
            let hot = if self.fault == Fault::Hot { 2.0 } else { 1.0 };
            (l.local(d), dist, speaker_gain(dist, scene.near, scene.far) * hot)
        })
    }

    /// One block: `input[0]` is the film's left channel, `input[1]` its right. `out_*` are
    /// overwritten. All slices are [`BLOCK`] long.
    pub fn render_block(&mut self, input: [&[f32]; 2], scene: &Scene, out_l: &mut [f32], out_r: &mut [f32]) {
        out_l.fill(0.0);
        out_r.fill(0.0);
        let placed = self.placements(scene);
        for (i, (dir, _dist, gain)) in placed.iter().enumerate() {
            self.renderer.render_source(i, input[i], SourceParams { direction: *dir, gain: *gain }, out_l, out_r);
        }
        if self.fault == Fault::Lowpass {
            let a = (-2.0 * std::f32::consts::PI * 2000.0 / SAMPLE_RATE as f32).exp();
            for (ear, buf) in [&mut *out_l, &mut *out_r].into_iter().enumerate() {
                for x in buf.iter_mut() {
                    self.lp[ear] = (1.0 - a) * *x + a * self.lp[ear];
                    *x = self.lp[ear];
                }
            }
        }
        if self.fault != Fault::Unbounded {
            for x in out_l.iter_mut().chain(out_r.iter_mut()) {
                *x = soft_limit(*x);
            }
        }
    }
}

/// Level above which the output is rounded off.
pub const CLIP_KNEE: f32 = 0.8;

/// Memoryless bound on one sample: unchanged up to [`CLIP_KNEE`], then a tanh shoulder that stays
/// below 1.0 for any input. Two correlated channels (centre dialogue) at full scale sum to about
/// 2.6 at the ear before this; the voice mixer has no such bound because talkers are not
/// correlated. No lookahead, so no latency.
pub fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= CLIP_KNEE {
        x
    } else {
        let room = 1.0 - CLIP_KNEE;
        x.signum() * (CLIP_KNEE + room * ((a - CLIP_KNEE) / room).tanh())
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn norm(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// Arbitrary-length streaming on top of [`Spatializer`]: pulls the film in whole blocks and keeps
/// the part of the last block that was not asked for yet.
pub struct Pump {
    sp: Spatializer,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    blk_l: Vec<f32>,
    blk_r: Vec<f32>,
    fifo: [VecDeque<f32>; 2],
}

impl Default for Pump {
    fn default() -> Self {
        Self::new()
    }
}

impl Pump {
    pub fn new() -> Pump {
        Pump {
            sp: Spatializer::new(),
            in_l: vec![0.0; 4 * BLOCK],
            in_r: vec![0.0; 4 * BLOCK],
            blk_l: vec![0.0; BLOCK],
            blk_r: vec![0.0; BLOCK],
            fifo: [VecDeque::with_capacity(8 * BLOCK), VecDeque::with_capacity(8 * BLOCK)],
        }
    }

    pub fn spatializer(&mut self) -> &mut Spatializer {
        &mut self.sp
    }

    /// Frames rendered but not yet delivered: the latency this stage adds beyond the block
    /// itself. Zero whenever callers ask in multiples of [`BLOCK`].
    pub fn buffered(&self) -> usize {
        self.fifo[0].len()
    }

    pub fn reset(&mut self) {
        self.sp.reset();
        self.fifo[0].clear();
        self.fifo[1].clear();
    }

    /// Fill `out_l`/`out_r` (same length). `pull(l, r)` must fill both slices with the film's next
    /// left and right frames; it is called with a multiple of [`BLOCK`] frames, as often as needed.
    pub fn process(&mut self, scene: &Scene, mut pull: impl FnMut(&mut [f32], &mut [f32]), out_l: &mut [f32], out_r: &mut [f32]) {
        let want = out_l.len().min(out_r.len());
        while self.fifo[0].len() < want {
            let need = (want - self.fifo[0].len()).div_ceil(BLOCK) * BLOCK;
            if self.in_l.len() < need {
                self.in_l.resize(need, 0.0);
                self.in_r.resize(need, 0.0);
            }
            pull(&mut self.in_l[..need], &mut self.in_r[..need]);
            for b in 0..need / BLOCK {
                let r = b * BLOCK..(b + 1) * BLOCK;
                self.sp.render_block([&self.in_l[r.clone()], &self.in_r[r]], scene, &mut self.blk_l, &mut self.blk_r);
                self.fifo[0].extend(self.blk_l.iter());
                self.fifo[1].extend(self.blk_r.iter());
            }
        }
        for i in 0..want {
            out_l[i] = self.fifo[0].pop_front().unwrap_or(0.0);
            out_r[i] = self.fifo[1].pop_front().unwrap_or(0.0);
        }
    }
}
