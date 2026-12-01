// SPDX-License-Identifier: Apache-2.0
// Adapted from Basis OpenLipSync; see native/viseme-model/NOTICE.md.
use anyhow::{ensure, Context, Result};
use tract_onnx::prelude::*;

pub const MODEL: &[u8] = include_bytes!("../../viseme-model/model.onnx");
pub const CONFIG: &str = include_str!("../../viseme-model/config.json");
pub const NAMES: [&str; 15] = [
    "sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou",
];
type Plan = std::sync::Arc<TypedSimplePlan>;
pub struct Model {
    plan: Plan,
    shapes: Vec<Vec<usize>>,
}
pub struct State {
    caches: TVec<TValue>,
}
impl Model {
    /// Parses and optimizes the embedded graph with tract (pure Rust, no ONNX Runtime).
    pub fn load() -> Result<Self> {
        let config: serde_json::Value = serde_json::from_str(CONFIG)?;
        let shapes: Vec<Vec<usize>> =
            serde_json::from_value(config["streaming"]["cache_shapes"].clone())?;
        let mut graph = tract_onnx::onnx().model_for_read(&mut &MODEL[..])?;
        ensure!(
            graph.inputs.len() == 11 && graph.outputs.len() == 11,
            "Unexpected streaming model I/O count"
        );
        let expected = std::iter::once(("audio_features".to_owned(), vec![1, 1, 80])).chain(
            shapes
                .iter()
                .enumerate()
                .map(|(i, s)| (format!("cache_{i}"), s.clone())),
        );
        for (slot, (name, shape)) in expected.enumerate() {
            let node = graph.input_outlets()?[slot].node;
            ensure!(
                graph.node(node).name == name,
                "Unexpected model input {slot}"
            );
            graph.set_input_fact(slot, f32::fact(&shape).into())?;
        }
        let outputs = graph.output_outlets()?.to_vec();
        let label = |i: usize| graph.outlet_label(outputs[i]).unwrap_or_default();
        ensure!(
            label(0) == "viseme_logits"
                && (0..shapes.len()).all(|i| label(i + 1) == format!("cache_out_{i}")),
            "Unexpected model output order"
        );
        let plan = graph
            .into_optimized()
            .context("Optimizing viseme model")?
            .into_runnable()?;
        Ok(Self { plan, shapes })
    }
    pub fn state(&self) -> Result<State> {
        Ok(State {
            caches: self
                .shapes
                .iter()
                .map(|shape| Ok(Tensor::zero::<f32>(shape)?.into_tvalue()))
                .collect::<Result<_>>()?,
        })
    }
    pub fn step(&mut self, state: &mut State, mel: [f32; 80]) -> Result<[f32; 15]> {
        let logits = self.logits(state, mel)?;
        Ok(logits.map(|v| 1.0 / (1.0 + (-v.clamp(-50.0, 50.0)).exp())))
    }
    fn logits(&mut self, state: &mut State, mel: [f32; 80]) -> Result<[f32; 15]> {
        let mut inputs: TVec<TValue> = tvec![tensor1(&mel).into_shape(&[1, 1, 80])?.into_tvalue()];
        inputs.extend(state.caches.drain(..));
        let mut out = self.plan.run(inputs)?;
        ensure!(out.len() == self.shapes.len() + 1, "Missing model cache");
        let logits = out[0].to_plain_array_view::<f32>()?;
        ensure!(
            logits.shape() == [1, 1, 15] && logits.iter().all(|v| v.is_finite()),
            "Invalid model output"
        );
        let logits = logits.as_slice().context("Non-contiguous model output")?;
        let logits = std::array::from_fn(|i| logits[i]);
        state.caches.extend(out.drain(1..));
        Ok(logits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic raw-dB mel frames; tools/make-viseme-parity-fixture.py mirrors this exactly.
    pub(crate) fn parity_mel() -> Vec<[f32; 80]> {
        let mut seed = 0x5eed_u32;
        (0..300)
            .map(|t| {
                std::array::from_fn(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let v = (seed >> 8) as f32 / 16_777_216.0;
                    if t < 20 {
                        -100.0
                    } else {
                        -90.0 + 80.0 * v
                    }
                })
            })
            .collect()
    }

    #[test]
    fn matches_onnxruntime_reference() {
        let reference: Vec<f32> = include_bytes!("../../viseme-model/parity-logits.f32")
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        let mel = parity_mel();
        assert_eq!(reference.len(), mel.len() * 15);
        let mut model = Model::load().unwrap();
        let mut state = model.state().unwrap();
        let mut worst = 0.0_f32;
        for (frame, expected) in mel.iter().zip(reference.chunks_exact(15)) {
            let logits = model.logits(&mut state, *frame).unwrap();
            for (a, b) in logits.iter().zip(expected) {
                worst = worst.max((a - b).abs());
            }
        }
        assert!(worst < 1e-4, "max |logit - ORT| = {worst:e}");
    }
}
