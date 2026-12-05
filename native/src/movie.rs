//! The film's sound from the theater speakers, as a Godot audio target.
//!
//! `PrimMovieSpeakers` is a node that quacks like the `AudioStreamPlayer` libmpv-zero's `MPVPlayer`
//! drives as its stereo target: the player hands it the film's paired stereo stream with
//! `set_stream` and starts and stops it with `play` and `stop`, inside the same audio-server
//! transaction that keeps both channels aligned. Inside it plays [`PrimMovieStream`] on Master.
//! That stream's playback pulls the film's left and right from the player's stream
//! (`AudioStreamPlayback.mix_audio`, at 48 kHz whatever the mix rate), renders both as point
//! sources with `prim-movie` (prim-hrtf) for the listener pose GDScript last gave `set_scene`, and
//! hands the two ears to Godot, which resamples 48 kHz to the mix rate.
//!
//! Ask in multiples of 128 frames and nothing is buffered here, so the renderer adds no latency
//! beyond the HRIR's own delay (see `crates/prim-movie`).

use godot::builtin::{GString, PackedVector2Array, Transform3D, Vector3, VarDictionary};
use godot::classes::native::AudioFrame;
use godot::classes::{
    AudioServer, AudioStream, AudioStreamPlayback, AudioStreamPlaybackResampled, AudioStreamPlayer, IAudioStream,
    IAudioStreamPlaybackResampled, INode, Node,
};
use godot::meta::conv::RawPtr;
use godot::prelude::*;
use prim_movie::{Fault, Listener, Pump, Scene, SAMPLE_RATE};
use std::slice;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy)]
struct SceneState {
    scene: Scene,
    set: bool,
}

struct Shared {
    /// Written by the main thread each frame, read by the audio thread once per call.
    scene: Mutex<SceneState>,
    fault: AtomicU8,
    frames: AtomicU64,
    calls: AtomicU64,
    short_pulls: AtomicU64,
    scene_updates: AtomicU64,
    peak: [AtomicU32; 2],
}

impl Shared {
    fn new() -> Shared {
        let l = Listener::at_yaw([0.0; 3], 0.0);
        Shared {
            scene: Mutex::new(SceneState { scene: Scene::new([[0.0; 3]; 2], l), set: false }),
            fault: AtomicU8::new(0),
            frames: AtomicU64::new(0),
            calls: AtomicU64::new(0),
            short_pulls: AtomicU64::new(0),
            scene_updates: AtomicU64::new(0),
            peak: [AtomicU32::new(0), AtomicU32::new(0)],
        }
    }

    fn fault(&self) -> Fault {
        match self.fault.load(Ordering::Relaxed) {
            1 => Fault::SwapChannels,
            2 => Fault::FreezeListener,
            3 => Fault::Lowpass,
            4 => Fault::InvertYaw,
            5 => Fault::Hot,
            6 => Fault::Unbounded,
            _ => Fault::None,
        }
    }
}

fn v3(v: Vector3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

#[derive(GodotClass)]
#[class(base=AudioStream)]
pub struct PrimMovieStream {
    base: Base<AudioStream>,
    shared: Arc<Shared>,
    upstream: Option<Gd<AudioStream>>,
}

#[derive(GodotClass)]
#[class(base=AudioStreamPlaybackResampled)]
struct PrimMoviePlayback {
    base: Base<AudioStreamPlaybackResampled>,
    shared: Arc<Shared>,
    upstream: Option<Gd<AudioStreamPlayback>>,
    pump: Pump,
    /// `AudioStreamPlayback.mix_audio` rate scale that yields 48 kHz frames from a stream the
    /// mixer runs at `mix_rate`.
    rate_scale: f32,
    playing: bool,
    position_frames: u64,
    last: SceneState,
    tmp_l: Vec<f32>,
    tmp_r: Vec<f32>,
    applied_fault: Fault,
}

#[godot_api]
impl IAudioStream for PrimMovieStream {
    fn init(base: Base<AudioStream>) -> Self {
        Self { base, shared: Arc::new(Shared::new()), upstream: None }
    }

    fn instantiate_playback(&self) -> Option<Gd<AudioStreamPlayback>> {
        let shared = Arc::clone(&self.shared);
        let upstream = self.upstream.clone().and_then(|mut u| u.instantiate_playback());
        let mix_rate = AudioServer::singleton().get_mix_rate();
        let last = *shared.scene.lock().unwrap();
        let playback = Gd::from_init_fn(move |base| PrimMoviePlayback {
            base,
            shared,
            upstream,
            pump: Pump::new(),
            rate_scale: mix_rate / SAMPLE_RATE as f32,
            playing: false,
            position_frames: 0,
            last,
            tmp_l: vec![0.0; 2048],
            tmp_r: vec![0.0; 2048],
            applied_fault: Fault::None,
        });
        Some(playback.upcast())
    }

    fn get_stream_name(&self) -> GString {
        "PrimMovieSpeakers".into()
    }

    fn get_length(&self) -> f64 {
        0.0
    }

    fn is_monophonic(&self) -> bool {
        true
    }
}

#[godot_api]
impl IAudioStreamPlaybackResampled for PrimMoviePlayback {
    fn init(base: Base<AudioStreamPlaybackResampled>) -> Self {
        // Only reached if something instantiates the class directly; a silent, detached playback.
        Self {
            base,
            shared: Arc::new(Shared::new()),
            upstream: None,
            pump: Pump::new(),
            rate_scale: 1.0,
            playing: false,
            position_frames: 0,
            last: *Shared::new().scene.lock().unwrap(),
            tmp_l: vec![0.0; 2048],
            tmp_r: vec![0.0; 2048],
            applied_fault: Fault::None,
        }
    }

    fn start(&mut self, _from_pos: f64) {
        self.position_frames = 0;
        self.pump.reset();
        if let Some(up) = self.upstream.as_mut() {
            // Joins the film's timeline inside the player's audio transaction (see the module doc).
            up.start();
        }
        self.playing = true;
        self.base_mut().begin_resample();
    }

    fn stop(&mut self) {
        self.playing = false;
        if let Some(up) = self.upstream.as_mut() {
            up.stop();
        }
    }

    fn is_playing(&self) -> bool {
        self.playing
    }

    fn get_playback_position(&self) -> f64 {
        self.position_frames as f64 / SAMPLE_RATE as f64
    }

    unsafe fn mix_resampled_rawptr(&mut self, buffer: RawPtr<*mut AudioFrame>, frames: i32) -> i32 {
        let ptr = buffer.ptr();
        if ptr.is_null() || frames <= 0 {
            return 0;
        }
        let n = frames as usize;
        let out = unsafe { slice::from_raw_parts_mut(ptr, n) };
        for f in out.iter_mut() {
            f.left = 0.0;
            f.right = 0.0;
        }
        if !self.playing {
            return frames;
        }
        if let Ok(s) = self.shared.scene.try_lock() {
            self.last = *s;
        }
        let fault = self.shared.fault();
        if fault != self.applied_fault {
            self.pump.spatializer().set_fault(fault);
            self.applied_fault = fault;
        }
        if !self.last.set {
            // No speakers or listener known yet: nothing to place the film at. Keep the film
            // moving (drain it) and play silence rather than a guess.
            if let Some(up) = self.upstream.as_mut() {
                let _ = up.mix_audio(self.rate_scale, frames);
            }
            return frames;
        }
        if self.tmp_l.len() < n {
            self.tmp_l.resize(n, 0.0);
            self.tmp_r.resize(n, 0.0);
        }
        let Self { pump, upstream, tmp_l, tmp_r, shared, rate_scale, last, .. } = self;
        let mut short = false;
        pump.process(
            &last.scene,
            |l, r| {
                let want = l.len();
                let got: PackedVector2Array = match upstream.as_mut() {
                    Some(up) => up.mix_audio(*rate_scale, want as i32),
                    None => PackedVector2Array::new(),
                };
                let g = got.as_slice();
                for i in 0..want {
                    let v = g.get(i).copied().unwrap_or(Vector2::ZERO);
                    l[i] = v.x;
                    r[i] = v.y;
                }
                short |= g.len() < want;
            },
            &mut tmp_l[..n],
            &mut tmp_r[..n],
        );
        let mut pk = [0.0f32; 2];
        for i in 0..n {
            out[i].left = tmp_l[i];
            out[i].right = tmp_r[i];
            pk[0] = pk[0].max(tmp_l[i].abs());
            pk[1] = pk[1].max(tmp_r[i].abs());
        }
        for (a, p) in shared.peak.iter().zip(pk) {
            if p > f32::from_bits(a.load(Ordering::Relaxed)) {
                a.store(p.to_bits(), Ordering::Relaxed);
            }
        }
        shared.frames.fetch_add(n as u64, Ordering::Relaxed);
        shared.calls.fetch_add(1, Ordering::Relaxed);
        if short {
            shared.short_pulls.fetch_add(1, Ordering::Relaxed);
        }
        self.position_frames += n as u64;
        frames
    }

    fn get_stream_sampling_rate(&self) -> f32 {
        SAMPLE_RATE as f32
    }
}

/// The node MPVPlayer drives as its stereo audio target, and the one GDScript tells where the
/// speakers and the listener are.
#[derive(GodotClass)]
#[class(base=Node)]
pub struct PrimMovieSpeakers {
    base: Base<Node>,
    stream: Gd<PrimMovieStream>,
    shared: Arc<Shared>,
    player: Option<Gd<AudioStreamPlayer>>,
    upstream: Option<Gd<AudioStream>>,
    near: f32,
    far: f32,
}

#[godot_api]
impl INode for PrimMovieSpeakers {
    fn init(base: Base<Node>) -> Self {
        let stream = PrimMovieStream::new_gd();
        let shared = stream.bind().shared.clone();
        Self { base, stream, shared, player: None, upstream: None, near: prim_movie::NEAR_M, far: prim_movie::FAR_M }
    }
}

impl PrimMovieSpeakers {
    fn player(&mut self) -> Gd<AudioStreamPlayer> {
        if let Some(p) = &self.player {
            return p.clone();
        }
        let mut p = AudioStreamPlayer::new_alloc();
        p.set_name("Out");
        p.set_bus("Media"); // a bus room_video.gd adds; Godot falls back to Master without it
        p.set_stream(&self.stream.clone().upcast::<AudioStream>());
        self.base_mut().add_child(&p);
        self.player = Some(p.clone());
        p
    }
}

#[godot_api]
impl PrimMovieSpeakers {
    // ---- the AudioStreamPlayer protocol MPVPlayer speaks ----------------------------------

    #[func]
    fn set_stream(&mut self, stream: Option<Gd<AudioStream>>) {
        if let Some(p) = self.player.as_mut() {
            p.stop();
        }
        self.upstream = stream.clone();
        self.stream.bind_mut().upstream = stream;
    }

    #[func]
    fn get_stream(&self) -> Option<Gd<AudioStream>> {
        self.upstream.clone()
    }

    #[func]
    fn play(&mut self) {
        if self.upstream.is_none() {
            return;
        }
        let mut p = self.player();
        p.play();
    }

    #[func]
    fn stop(&mut self) {
        if let Some(p) = self.player.as_mut() {
            p.stop();
        }
    }

    #[func]
    fn is_playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.is_playing())
    }

    // ---- the room ----------------------------------------------------------------------

    /// Where the left and right speakers are and where the listener's head is, world space. Called
    /// every frame; the audio thread reads the latest at each call.
    #[func]
    fn set_scene(&mut self, left: Vector3, right: Vector3, head: Transform3D) {
        let b = head.basis;
        let listener = Listener {
            pos: v3(head.origin),
            axes: [v3(b.col_a()), v3(b.col_b()), v3(b.col_c())],
        };
        let mut scene = Scene::new([v3(left), v3(right)], listener);
        scene.near = self.near;
        scene.far = self.far;
        if let Ok(mut s) = self.shared.scene.lock() {
            *s = SceneState { scene, set: true };
        }
        self.shared.scene_updates.fetch_add(1, Ordering::Relaxed);
    }

    /// Full level out to `near` metres, silent from `far` (0.3.9's defaults are 6 and 18).
    #[func]
    fn set_range(&mut self, near: f32, far: f32) {
        self.near = near.max(0.5);
        self.far = far.max(self.near + 0.5);
    }

    /// "", "swap", "freeze" or "lowpass": the oracles' deliberate faults.
    #[func]
    fn set_fault(&mut self, name: GString) {
        let code = match name.to_string().as_str() {
            "swap" => 1,
            "freeze" => 2,
            "lowpass" => 3,
            "invert" => 4,
            "hot" => 5,
            "unbounded" => 6,
            _ => 0,
        };
        self.shared.fault.store(code, Ordering::Relaxed);
    }

    /// What the audio thread has done and where it believes everything is.
    #[func]
    fn get_stats(&self) -> VarDictionary {
        let mut d = VarDictionary::new();
        d.set("frames", self.shared.frames.load(Ordering::Relaxed) as i64);
        d.set("calls", self.shared.calls.load(Ordering::Relaxed) as i64);
        d.set("short_pulls", self.shared.short_pulls.load(Ordering::Relaxed) as i64);
        d.set("scene_updates", self.shared.scene_updates.load(Ordering::Relaxed) as i64);
        d.set("peak_left", f32::from_bits(self.shared.peak[0].load(Ordering::Relaxed)) as f64);
        d.set("peak_right", f32::from_bits(self.shared.peak[1].load(Ordering::Relaxed)) as f64);
        d.set("playing", self.is_playing());
        let s = *self.shared.scene.lock().unwrap();
        d.set("scene_set", s.set);
        let names = ["left", "right"];
        for i in 0..2 {
            let dv = [
                s.scene.speakers[i][0] - s.scene.listener.pos[0],
                s.scene.speakers[i][1] - s.scene.listener.pos[1],
                s.scene.speakers[i][2] - s.scene.listener.pos[2],
            ];
            let local = s.scene.listener.local(dv);
            let dist = (dv[0] * dv[0] + dv[1] * dv[1] + dv[2] * dv[2]).sqrt();
            // Azimuth: 0 ahead, positive to the listener's right, degrees.
            let az = local[0].atan2(-local[2]).to_degrees();
            d.set(&GString::from(format!("{}_azimuth_deg", names[i]).as_str()).to_variant(), &(az as f64).to_variant());
            d.set(&GString::from(format!("{}_distance_m", names[i]).as_str()).to_variant(), &(dist as f64).to_variant());
            d.set(&GString::from(format!("{}_gain", names[i]).as_str()).to_variant(), &(prim_movie::speaker_gain(dist, s.scene.near, s.scene.far) as f64).to_variant());
        }
        d
    }
}
