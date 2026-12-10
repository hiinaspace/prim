// SPDX-License-Identifier: Apache-2.0
// Adapted from Basis OpenLipSync; see native/viseme-model/NOTICE.md.
//! Viseme model: the `prim-viseme` evaluator over the weights in the embedded `model.onnx`.
//! No ONNX Runtime and no file besides the extension itself is needed at run time.
use anyhow::{ensure, Context, Result};

pub const MODEL: &[u8] = include_bytes!("../../viseme-model/model.onnx");
pub const CONFIG: &str = include_str!("../../viseme-model/config.json");
pub const NAMES: [&str; 15] = [
    "sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou",
];
pub struct Model {
    inner: prim_viseme::Model,
}
pub struct State {
    inner: prim_viseme::State,
}
impl Model {
    pub fn load() -> Result<Self> {
        // The evaluator hard-codes the graph; the shipped config must still describe the same caches.
        let config: serde_json::Value = serde_json::from_str(CONFIG)?;
        let shapes: Vec<Vec<i64>> =
            serde_json::from_value(config["streaming"]["cache_shapes"].clone())?;
        ensure!(
            shapes.len() == prim_viseme::BLOCKS
                && shapes.iter().zip(prim_viseme::DILATIONS).all(|(s, d)| s
                    .as_slice()
                    == [1, prim_viseme::CHANNELS as i64, 2 * d as i64]),
            "Unexpected streaming cache layout in config.json"
        );
        let inner = prim_viseme::Model::from_onnx(MODEL).context("Loading viseme weights")?;
        Ok(Self { inner })
    }
    pub fn state(&self) -> Result<State> {
        Ok(State {
            inner: prim_viseme::State::new(),
        })
    }
    pub fn step(&mut self, state: &mut State, mel: [f32; 80]) -> Result<[f32; 15]> {
        let logits = self.inner.step(&mut state.inner, &mel);
        ensure!(logits.iter().all(|v| v.is_finite()), "Invalid model output");
        Ok(std::array::from_fn(|i| {
            1.0 / (1.0 + (-logits[i].clamp(-50.0, 50.0)).exp())
        }))
    }
}
