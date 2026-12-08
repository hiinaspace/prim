#!/usr/bin/env python3
"""ONNX Runtime oracle for crates/prim-viseme (the hand-written Rust evaluator).

  golden   small ORT-made fixture committed beside the tests (no ORT needed to run them)
  oracle   full reference for tools/test-viseme-rust.py: per-layer taps for the first steps,
           the LibriSpeech fixture and a long random run (ORT stays a test-only tool)

Requires numpy, onnx, onnxruntime, safetensors (use `uv run --with ...`).
"""
import argparse, sys
from pathlib import Path
import numpy as np
import onnx
from onnx import numpy_helper as nh
import onnxruntime as ort
from safetensors.numpy import save_file

ROOT = Path(__file__).resolve().parents[1]
ONNX = ROOT / 'native/viseme-model/model.onnx'
CRATE = ROOT / 'crates/prim-viseme'
DILATIONS = [1, 2, 4, 8, 16, 32, 1, 2, 4, 8]
TRACE_STEPS = 8


def session(trace=False):
    """ORT with optimisations off; with trace, every tap we compare is a graph output."""
    m = onnx.load(str(ONNX))
    taps = {}
    if trace:
        by_out = {o: n for n in m.graph.node for o in n.output}
        def find(name):
            return by_out[name].output[0]
        # Walk nodes in order and name the tap tensors by structure.
        conv = [n for n in m.graph.node if n.op_type == 'Conv']
        taps['input_proj'] = conv[0].output[0]
        for b in range(10):
            dw, pw1, pw2 = conv[1 + 3 * b: 4 + 3 * b]
            ln = [n for n in m.graph.node if n.op_type == 'LayerNormalization'][b]
            taps[f'b{b}/ln'] = ln.output[0]
            taps[f'b{b}/dw'] = dw.output[0]
            taps[f'b{b}/pw1'] = pw1.output[0]
            taps[f'b{b}/pw2'] = pw2.output[0]
            # residual add that consumes pw2
            add = [n for n in m.graph.node if n.op_type == 'Add' and pw2.output[0] in n.input][0]
            taps[f'b{b}/res'] = add.output[0]
        taps['out_norm'] = [n for n in m.graph.node if n.op_type == 'LayerNormalization'][10].output[0]
        for v in taps.values():
            m.graph.output.append(onnx.ValueInfoProto(name=v))
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = 1; opts.inter_op_num_threads = 1
    opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_DISABLE_ALL
    s = ort.InferenceSession(m.SerializeToString(), opts, providers=['CPUExecutionProvider'])
    return s, taps


def run(mels, trace_steps=0):
    s, taps = session(trace=trace_steps > 0)
    caches = {f'cache_{i}': np.zeros((1, 256, 2 * d), np.float32) for i, d in enumerate(DILATIONS)}
    logits, tr = [], {}
    names = [o.name for o in s.get_outputs()]
    for n, mel in enumerate(mels):
        o = dict(zip(names, s.run(None, dict(caches, audio_features=mel.reshape(1, 1, 80).astype(np.float32)))))
        logits.append(o['viseme_logits'].reshape(15))
        if n < trace_steps:
            for k, v in taps.items():
                tr[f'step{n}/{k}'] = np.ascontiguousarray(o[v].reshape(-1).astype('<f4'))
            for i in range(10):
                tr[f'step{n}/cache{i}'] = np.ascontiguousarray(o[f'cache_out_{i}'].reshape(-1).astype('<f4'))  # NCL layout
        caches = {f'cache_{i}': o[f'cache_out_{i}'] for i in range(10)}
    return np.array(logits, np.float32), tr


def random_mels(n, seed):
    """Speech-like dB mel: slowly varying spectral envelope plus noise, in the model's input range."""
    r = np.random.default_rng(seed)
    base = r.normal(-10, 8, size=(n // 20 + 2, 80))
    env = np.repeat(base, 20, axis=0)[:n]
    k = np.ones(5) / 5
    env = np.apply_along_axis(lambda c: np.convolve(c, k, 'same'), 1, env)
    return (env + r.normal(0, 3, size=(n, 80)) - np.linspace(0, 25, 80)).astype(np.float32)


def speech_mel(pcm_path):
    """Independent NumPy frontend, as tools/test-viseme-reference.py (16 kHz input)."""
    x = np.fromfile(pcm_path, dtype='<f4')
    count = len(x) // 160
    windows = np.lib.stride_tricks.sliding_window_view(np.r_[np.zeros(240, dtype=np.float32), x], 400)[::160][:count]
    power = abs(np.fft.rfft(windows * np.hanning(400).astype(np.float32), n=1024)) ** 2
    lo = 2595 * np.log10(1 + 50 / 700); hi = 2595 * np.log10(1 + 8000 / 700)
    edges = 1025 * 700 * (10 ** (np.linspace(lo, hi, 82) / 2595) - 1) / 16000
    bins = np.arange(513)
    f = np.array([np.maximum(0, np.minimum((bins - l) / (c - l), (r - bins) / (r - c))) for l, c, r in zip(edges, edges[1:], edges[2:])])
    return (10 * np.log10(np.maximum(power @ f.T, 1e-10))).astype(np.float32)


def golden():
    mels = random_mels(300, 7)
    logits, _ = run(mels)
    save_file({'mel': mels, 'logits': logits}, str(CRATE / 'tests/golden.safetensors'))
    print('golden', mels.shape, logits.shape)


def oracle(a):
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    speech = speech_mel(a.pcm)
    sm, tr = run(speech, trace_steps=TRACE_STEPS)
    rnd = random_mels(a.random_steps, 12345)
    rl, _ = run(rnd)
    save_file({'speech_mel': speech, 'speech_logits': sm, 'random_mel': rnd, 'random_logits': rl}, str(out / 'oracle.safetensors'))
    save_file(tr, str(out / 'trace.safetensors'))
    # first-steps trace inputs are the first TRACE_STEPS speech mels
    print('oracle', speech.shape, rnd.shape, len(tr), 'taps; ort', ort.__version__)


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('golden')
    o = sub.add_parser('oracle'); o.add_argument('--pcm', required=True, type=Path); o.add_argument('--out', required=True)
    o.add_argument('--random-steps', type=int, default=6000)
    a = p.parse_args()
    {'golden': golden, 'oracle': lambda: oracle(a)}[a.cmd]()
