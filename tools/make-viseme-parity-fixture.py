#!/usr/bin/env python3
"""Regenerate native/viseme-model/parity-logits.f32 from ONNX Runtime (CPU).

The Rust test `viseme::model::tests::matches_onnxruntime_reference` feeds the
same deterministic mel frames through tract and compares logits. Requires numpy
and onnxruntime; run only when model.onnx changes.
"""
from pathlib import Path
import numpy as np
import onnxruntime as ort

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / 'native/viseme-model'

def parity_mel(frames=300):
    seed, out = 0x5eed, np.empty((frames, 80), np.float32)
    for t in range(frames):
        for f in range(80):
            seed = (seed * 1664525 + 1013904223) & 0xFFFFFFFF
            v = np.float32(seed >> 8) / np.float32(16777216)
            out[t, f] = np.float32(-100) if t < 20 else np.float32(-90) + np.float32(80) * v
    return out

options = ort.SessionOptions(); options.intra_op_num_threads = 1; options.inter_op_num_threads = 1
session = ort.InferenceSession(str(MODEL / 'model.onnx'), options, providers=['CPUExecutionProvider'])
caches = {i.name: np.zeros(i.shape, np.float32) for i in session.get_inputs() if i.name.startswith('cache_')}
names = [o.name for o in session.get_outputs()]
logits = []
for frame in parity_mel():
    out = dict(zip(names, session.run(names, {'audio_features': frame.reshape(1, 1, 80), **caches})))
    logits.append(out['viseme_logits'].reshape(15))
    caches = {f'cache_{i}': out[f'cache_out_{i}'] for i in range(len(caches))}
np.asarray(logits, np.float32).astype('<f4').tofile(MODEL / 'parity-logits.f32')
print(f'wrote {len(logits)} frames with onnxruntime {ort.__version__}')
