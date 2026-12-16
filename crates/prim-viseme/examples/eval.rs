//! Evaluation dump for tools/viseme-eval: run the frontend and the model over raw f32 mono audio and
//! write, per 10 ms hop, the 80 mel values, the 15 logits and the 15 sigmoid weights (f32 little endian).
//!
//!     eval [--chunk N] [--model PATH] IN.f32:RATE:OUT.bin ...
//!
//! IN.f32 is mono float32 audio at RATE Hz, pushed to the frontend in chunks of N samples (default: 10 ms).
use prim_viseme::{frontend::Frontend, Model, State};
use std::io::Write;

fn main() {
    let mut chunk: Option<usize> = None;
    let mut model_path = "native/viseme-model/model.onnx".to_string();
    let mut jobs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--chunk" => chunk = args.next().and_then(|s| s.parse().ok()),
            "--model" => model_path = args.next().expect("--model PATH"),
            _ => jobs.push(a),
        }
    }
    let model = Model::load(std::path::Path::new(&model_path)).expect("load model");
    for job in jobs {
        let mut p = job.rsplitn(3, ':').collect::<Vec<_>>();
        p.reverse();
        let (input, rate, out) = (p[0], p[1].parse::<u32>().expect("rate"), p[2]);
        let bytes = std::fs::read(input).expect("read input");
        let pcm: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let mut f = Frontend::new(rate);
        let mut st = State::new();
        let mut w = std::io::BufWriter::new(std::fs::File::create(out).expect("create output"));
        let n = chunk.unwrap_or((rate / 100) as usize).max(1);
        for block in pcm.chunks(n) {
            f.push(block);
            while let Some(mel) = f.next_mel() {
                let logits = model.step(&mut st, &mel);
                for v in mel.iter().chain(logits.iter()) {
                    w.write_all(&v.to_le_bytes()).unwrap();
                }
                for v in logits {
                    let s = 1.0 / (1.0 + (-v.clamp(-50.0, 50.0)).exp());
                    w.write_all(&s.to_le_bytes()).unwrap();
                }
            }
        }
    }
}
