//! Regression and mutant checks against a small fixture made once by ONNX Runtime
//! (`tools/viseme-oracle.py golden`), so they run with no ORT installed.
use crate::common::safetensors;
use prim_viseme::{Model, State};

fn max_err() -> f32 {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden.safetensors"
    ))
    .unwrap();
    let t = safetensors::parse(&bytes).unwrap();
    let (_, mel) = t.any_f32("mel").unwrap();
    let (_, logits) = t.any_f32("logits").unwrap();
    let model = Model::load(&crate::common::model_path()).unwrap();
    let mut st = State::new();
    let mut worst = 0.0f32;
    for (m, want) in mel.chunks_exact(80).zip(logits.chunks_exact(15)) {
        let got = model.step(&mut st, m.try_into().unwrap());
        for (g, w) in got.iter().zip(want) {
            worst = worst.max((g - w).abs());
        }
    }
    println!("golden max abs logit error over 300 steps: {worst:e}");
    worst
}

#[cfg(not(any(
    feature = "mutant-wrong-dilation",
    feature = "mutant-wrong-cache-shift"
)))]
#[test]
fn matches_ort_golden() {
    assert!(max_err() < 1e-4);
}

#[cfg(feature = "mutant-wrong-dilation")]
#[test]
fn wrong_dilation_is_caught() {
    assert!(max_err() > 1e-2);
}

#[cfg(feature = "mutant-wrong-cache-shift")]
#[test]
fn wrong_cache_shift_is_caught() {
    assert!(max_err() > 1e-2);
}
