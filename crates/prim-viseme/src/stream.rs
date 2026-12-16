// SPDX-License-Identifier: Apache-2.0
//! Streaming analysis of one speaker: raw PCM at any rate in, the 15 viseme weights (sigmoid of the
//! model's logits) out, one set per 10 ms hop. Owns the mel frontend and the model state; the
//! [`Model`] is shared by reference.
use crate::{frontend::Frontend, Model, State, VISEMES};

/// The weights compiled into the binary (feature `embedded`).
#[cfg(feature = "embedded")]
pub fn embedded_model() -> Result<Model, crate::LoadError> {
    Model::from_onnx(include_bytes!("../../../native/viseme-model/model.onnx"))
}

pub struct Analyzer {
    frontend: Option<Frontend>,
    rate: u32,
    state: State,
    hops: u64,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        Analyzer { frontend: None, rate: 0, state: State::new(), hops: 0 }
    }

    /// Forget the speaker's history (a mute, a device change): the next samples start a new stream.
    pub fn reset(&mut self) {
        if let Some(f) = self.frontend.as_mut() {
            f.reset();
        }
        self.state = State::new();
    }

    /// Hops evaluated since creation.
    pub fn hops(&self) -> u64 {
        self.hops
    }

    /// Feed `pcm` (mono, `rate` Hz, 8000..=192000). Every completed 10 ms hop is passed to
    /// `out`, oldest first. A change of rate starts a new stream.
    pub fn push(&mut self, model: &Model, pcm: &[f32], rate: u32, mut out: impl FnMut([f32; VISEMES])) {
        if !(8000..=192_000).contains(&rate) {
            return;
        }
        if self.rate != rate || self.frontend.is_none() {
            self.frontend = Some(Frontend::new(rate));
            self.rate = rate;
            self.state = State::new();
        }
        let f = self.frontend.as_mut().unwrap();
        f.push(pcm);
        while let Some(mel) = f.next_mel() {
            let logits = model.step(&mut self.state, &mel);
            self.hops += 1;
            if logits.iter().all(|v| v.is_finite()) {
                out(std::array::from_fn(|i| 1.0 / (1.0 + (-logits[i].clamp(-50.0, 50.0)).exp())));
            }
        }
    }
}
