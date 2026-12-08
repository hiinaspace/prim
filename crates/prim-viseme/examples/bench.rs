//! Step-time measurement: `cargo run --release --example bench [steps [model.onnx]]`.
use prim_viseme::{Model, State};
use std::time::Instant;
fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20000);
    let path = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "native/viseme-model/model.onnx".into());
    let model = Model::load(std::path::Path::new(&path)).expect("load model.onnx");
    let mut st = State::new();
    let mut mel = [0.0f32; 80];
    let mut x = 12345u32;
    let mut times = Vec::with_capacity(n);
    let mut sink = 0.0f32;
    for i in 0..n + 1000 {
        for m in mel.iter_mut() {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            *m = -10.0 + (x >> 16) as f32 / 65536.0 * 30.0 - 15.0;
        }
        let t = Instant::now();
        let l = model.step(&mut st, &mel);
        let dt = t.elapsed();
        sink += l[0];
        if i >= 1000 {
            times.push(dt.as_nanos() as u64);
        }
    }
    times.sort_unstable();
    let p = |q: f64| times[((times.len() - 1) as f64 * q) as usize] as f64 / 1000.0;
    println!(
        "{} steps: median {:.1} us, p99 {:.1} us, max {:.1} us (hop 10000 us; sink {sink})",
        n,
        p(0.5),
        p(0.99),
        p(1.0)
    );
}
