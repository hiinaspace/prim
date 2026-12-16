//! `PrimMouth`: the local avatar's mouth. Reads the viseme weights `prim voice` publishes for the
//! microphone (`voice.visemes` beside the room socket, `prim_client::visemes`); GDScript maps them
//! onto the avatar's blend shapes (client/avatar/expressions.gd). Nothing is analysed in this
//! process: the window has no microphone, the voice client does.
//!
//! The `test_*` functions exist only in a debug-assertions build (the same gate as
//! `PrimRt.is_debug_build`) and are for the lip sync oracle: they run the evaluator over a
//! recorded speech file and publish through the very encoder the voice client uses.
use godot::prelude::*;
use prim_client::visemes::{self, COUNT};
use std::path::PathBuf;

#[derive(GodotClass)]
#[class(base=RefCounted, init)]
pub struct PrimMouth {
    base: Base<RefCounted>,
    path: Option<PathBuf>,
}

#[godot_api]
impl PrimMouth {
    /// The room socket the session listens on; the visemes file sits beside it ("" = the default socket).
    #[func]
    fn set_socket(&mut self, path: GString) {
        let p = if path.is_empty() {
            prim_client::paths::room_socket()
        } else {
            PathBuf::from(path.to_string())
        };
        self.path = Some(prim_client::paths::voice_visemes(&p));
    }

    /// Read this file instead (the oracle).
    #[func]
    fn set_file(&mut self, path: GString) {
        self.path = Some(PathBuf::from(path.to_string()));
    }

    /// The 15 weights now (sil, PP, FF, TH, DD, kk, CH, SS, nn, RR, aa, E, ih, oh, ou), all zeros for a
    /// closed mouth: no microphone, muted, no voice client, or a file nobody has written lately.
    #[func]
    fn weights(&self) -> PackedFloat32Array {
        let r = self.path.as_ref().and_then(|p| visemes::read(p));
        PackedFloat32Array::from(r.map(|r| r.weights).unwrap_or([0.0; COUNT]).as_slice())
    }

    /// The evaluator is analysing a live microphone.
    #[func]
    fn live(&self) -> bool {
        self.path.as_ref().and_then(|p| visemes::read(p)).is_some_and(|r| r.live)
    }

    /// Debug builds: the evaluator over `pcm` (mono, `rate` Hz), the weights of every 10 ms hop, flattened
    /// (hops x 15). Empty in a release build.
    #[func]
    fn test_evaluate(&self, pcm: PackedFloat32Array, rate: i64) -> PackedFloat32Array {
        let mut out = PackedFloat32Array::new();
        if !cfg!(debug_assertions) || !(8000..=192_000).contains(&rate) {
            return out;
        }
        let Ok(model) = prim_viseme::Model::from_onnx(super::model::MODEL) else {
            return out;
        };
        let mut a = prim_viseme::stream::Analyzer::new();
        let mut flat = Vec::new();
        a.push(&model, pcm.as_slice(), rate as u32, |w| flat.extend_from_slice(&w));
        out.extend(flat.iter().copied());
        out
    }

    /// Debug builds: write one reading to `path`, as the voice client would. True when written.
    #[func]
    fn test_publish(&self, path: GString, weights: PackedFloat32Array, live: bool, seq: i64) -> bool {
        if !cfg!(debug_assertions) || weights.len() != COUNT {
            return false;
        }
        let w: [f32; COUNT] = std::array::from_fn(|i| weights[i]);
        std::fs::write(path.to_string(), visemes::encode(seq as u32, live, &w)).is_ok()
    }
}
