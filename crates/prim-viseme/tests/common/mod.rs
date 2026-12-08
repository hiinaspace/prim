#![allow(dead_code)]
//! Shared by the integration tests: the model path and a reader for the safetensors test fixtures.
pub mod safetensors;

pub fn model_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/viseme-model/model.onnx")
}
