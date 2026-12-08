# prim-viseme provenance

The architecture and weights are the OpenLipSync streaming TCN as shipped in Basis
(`com.basis.openlipsync` 0.2.0, BasisVR/Basis `a59efeb2ec20938702b97c42b0a08ffd860eba3b`, derived from
KyuubiYoru/OpenLipSync), Apache-2.0 (LICENSE here; the original notice, with the LibriSpeech CC BY 4.0
attribution, is `native/viseme-model/THIRD_PARTY_NOTICES.md` and `NOTICE.md`).

The crate reads the float32 initializers straight from `native/viseme-model/model.onnx` (SHA-256
`02f2dd6825652fd3d86f7777825cc0af7d8335f064984eeeceb42540fe7d9804`) with a small protobuf reader
(`src/onnx.rs`); no weights are stored in the crate. Nothing is retrained or quantised. The evaluator
code is written from the graph and is Apache-2.0. `tests/golden.safetensors` (114 KB) holds 300 random
mel frames and the logits ONNX Runtime 1.32.0 produced for them.
