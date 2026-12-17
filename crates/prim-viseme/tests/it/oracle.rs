//! Parity against ONNX Runtime, layer by layer and end to end. Needs the reference that
//! `tools/test-viseme-rust.py` builds (ORT is a test-only tool: this crate never links it).
//! Run: `tools/test-viseme-rust.py` (sets PRIM_VISEME_ORACLE_DIR and runs these with --ignored).
use crate::common::safetensors;
use prim_viseme::{Model, State, Tap, DILATIONS};
use std::{collections::BTreeMap, path::PathBuf};

const TOL: f32 = 1e-4;

fn dir() -> PathBuf {
    PathBuf::from(
        std::env::var("PRIM_VISEME_ORACLE_DIR")
            .expect("PRIM_VISEME_ORACLE_DIR: run tools/test-viseme-rust.py"),
    )
}
fn maxdiff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}
fn key(t: Tap) -> String {
    match t {
        Tap::InputProj => "input_proj".into(),
        Tap::Ln(b) => format!("b{b}/ln"),
        Tap::Dw(b) => format!("b{b}/dw"),
        Tap::Pw1(b) => format!("b{b}/pw1"),
        Tap::Pw2(b) => format!("b{b}/pw2"),
        Tap::Res(b) => format!("b{b}/res"),
        Tap::Cache(_) => String::new(),
        Tap::OutNorm => "out_norm".into(),
    }
}

#[test]
#[ignore = "needs the ORT oracle: tools/test-viseme-rust.py"]
fn per_layer_parity_first_steps() {
    let o = std::fs::read(dir().join("oracle.safetensors")).unwrap();
    let o = safetensors::parse(&o).unwrap();
    let tr = std::fs::read(dir().join("trace.safetensors")).unwrap();
    let tr = safetensors::parse(&tr).unwrap();
    let (_, mel) = o.any_f32("speech_mel").unwrap();
    let model = Model::load(&crate::common::model_path()).unwrap();
    let mut st = State::new();
    let mut worst: BTreeMap<String, f32> = BTreeMap::new();
    for n in 0..8 {
        let mut taps: Vec<(String, Vec<f32>)> = vec![];
        model.step_traced(
            &mut st,
            mel[n * 80..n * 80 + 80].try_into().unwrap(),
            &mut |t, v| {
                let k = key(t);
                if !k.is_empty() {
                    taps.push((k, v.to_vec()));
                }
            },
        );
        for (k, v) in taps {
            let (_, want) = tr.any_f32(&format!("step{n}/{k}")).unwrap();
            let e = maxdiff(&v, &want);
            let w = worst.entry(k).or_insert(0.0);
            *w = w.max(e);
        }
        for (i, d) in DILATIONS.iter().enumerate() {
            let (_, want) = tr.any_f32(&format!("step{n}/cache{i}")).unwrap();
            let e = maxdiff(&st.cache_ncl(i), &want);
            let w = worst
                .entry(format!("cache{i} (dilation {d})"))
                .or_insert(0.0);
            *w = w.max(e);
        }
    }
    println!("max abs error per layer, first 8 speech steps:");
    for (k, e) in &worst {
        println!("  {k:24} {e:.3e}");
    }
    let bad: Vec<_> = worst.iter().filter(|(_, e)| **e >= TOL).collect();
    assert!(bad.is_empty(), "layers over {TOL}: {bad:?}");
}

fn end_to_end(mel: &str, logits: &str) -> f32 {
    let o = std::fs::read(dir().join("oracle.safetensors")).unwrap();
    let o = safetensors::parse(&o).unwrap();
    let (_, mel) = o.any_f32(mel).unwrap();
    let (_, want) = o.any_f32(logits).unwrap();
    let model = Model::load(&crate::common::model_path()).unwrap();
    let mut st = State::new();
    let mut worst = 0.0f32;
    let mut at = 0;
    for (i, (m, w)) in mel.chunks_exact(80).zip(want.chunks_exact(15)).enumerate() {
        let e = maxdiff(&model.step(&mut st, m.try_into().unwrap()), w);
        if e > worst {
            worst = e;
            at = i;
        }
    }
    println!(
        "{logits}: {} steps, max abs logit error {worst:e} (at step {at})",
        mel.len() / 80
    );
    worst
}

#[test]
#[ignore = "needs the ORT oracle: tools/test-viseme-rust.py"]
fn speech_fixture_logits() {
    assert!(end_to_end("speech_mel", "speech_logits") < TOL);
}

#[test]
#[ignore = "needs the ORT oracle: tools/test-viseme-rust.py"]
fn long_random_run_has_no_cache_drift() {
    assert!(end_to_end("random_mel", "random_logits") < TOL);
}
