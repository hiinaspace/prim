#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "onnxruntime", "soundfile"]
# ///
"""Reference runner: the Basis OpenLipSync pipeline in Python, with ONNX Runtime on the model Prim embeds.

Written to mirror BasisVR/Basis `Basis/Packages/com.basis.openlipsync/Runtime/Ported/` (Apache-2.0,
read in a scratch clone, no code copied) and compared with Prim's `crates/prim-viseme` by `parity.py`:

  AudioResampler.cs   48-tap Blackman-windowed sinc, 1024 phases, cutoff 0.9 * min(1, out/in) / 2,
                      primed with halfTaps (24) zeros, time starts at 23, phase = round(frac*1024)
                      (AudioResampler.cs lines 56-88 table build, 124-197 Resample loop)
  MelSpectrogramProcessor.cs  hop 160, window 400 symmetric Hann, n_fft 1024 zero padded, power
                      spectrum, 80 triangular HTK mel filters 50..8000 Hz with bin edges
                      (n_fft+1)*hz/rate, 10*log10(max(power,1e-10)); raw dB, no pre-emphasis, no
                      normalisation (the graph applies CMVN) (ProcessHop lines 54-100, bank 154-215)
  StreamingSession.cs one frame per step through the cached TCN; multi_label=true -> sigmoid with
                      logits clamped to +-50 (Step lines 107-135; config.json "multi_label": true)
  VisemeSmoother.cs   double EMA, alpha 0.7 (BasisOpenLipSyncContext sends 70 = DefaultBackendSmoothing),
                      output 2*s1 - s2 clamped to 0..1, state starts at sil=1
  BasisOpenLipSyncContext.cs  untouched avatar: weight = clamp(smoothed*100, 0, 100) straight onto the
                      blend shape (lines 782-812); no gain, no threshold unless an avatar bakes a profile.
"""
import argparse
import math
import sys
from pathlib import Path

import numpy as np

HOP, WIN, NFFT, NMEL, FMIN, FMAX, OUT_RATE = 160, 400, 1024, 80, 50.0, 8000.0, 16000
NAMES = ["sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou"]


def resample_to_16k(x, rate, taps=48, phases=1024, cutoff_scale=0.9):
    """AudioResampler.Resample over a whole stream (chunk independent for the state we model)."""
    x = np.asarray(x, dtype=np.float32)
    if rate == OUT_RATE:
        return x
    half = taps // 2
    fc = 0.5 * min(1.0, OUT_RATE / rate) * cutoff_scale
    n = np.arange(taps)
    table = np.zeros((phases, taps), dtype=np.float32)
    for p in range(phases):
        frac = p / phases
        t = n - (half - 1) - frac
        arg = 2.0 * fc * t
        sinc = np.where(arg == 0, 1.0, np.sin(math.pi * arg) / np.where(arg == 0, 1, math.pi * arg))
        w = 0.42 - 0.5 * np.cos(2 * math.pi * n / (taps - 1)) + 0.08 * np.cos(4 * math.pi * n / (taps - 1))
        h = 2.0 * fc * sinc * w
        row = h.astype(np.float32)
        s = h.sum()
        if s != 0:
            row = row * np.float32(1.0 / s)
        table[p] = row
    buf = np.concatenate([np.zeros(half, dtype=np.float32), x])
    ratio = rate / OUT_RATE
    max_center = len(buf) - half - 1
    count = int(np.floor((max_center + 1 - (half - 1)) / ratio)) + 2
    times = (half - 1) + np.cumsum(np.r_[0.0, np.full(count - 1, ratio)])
    times = times[times < max_center + 1]
    centers = np.floor(times).astype(np.int64)
    ph = np.rint((times - centers) * phases).astype(np.int64)
    ph[ph == phases] = 0
    idx = (centers - (half - 1))[:, None] + n[None, :]
    return np.einsum("kt,kt->k", buf[idx].astype(np.float64), table[ph].astype(np.float64)).astype(np.float32)


def mel_bank():
    hz_to_mel = lambda f: 2595.0 * np.log10(1.0 + f / 700.0)
    mel_to_hz = lambda m: 700.0 * (10.0 ** (m / 2595.0) - 1.0)
    pts = hz_to_mel(FMIN) + (hz_to_mel(FMAX) - hz_to_mel(FMIN)) * np.arange(NMEL + 2) / (NMEL + 1)
    bins = (NFFT + 1) * mel_to_hz(pts) / OUT_RATE
    bank = np.zeros((NMEL, NFFT // 2 + 1), dtype=np.float32)
    k = np.arange(NFFT // 2 + 1)
    for m in range(NMEL):
        left, center, right = bins[m], bins[m + 1], bins[m + 2]
        up = (k >= left) & (k <= center)
        down = (k > center) & (k <= right)
        bank[m, up] = ((k[up] - left) / (center - left)).astype(np.float32)
        bank[m, down] = ((right - k[down]) / (right - center)).astype(np.float32)
    return bank


def mel_frames(x16):
    """MelSpectrogramProcessor.ProcessHop for every complete hop (window = 240 previous samples + 160 new)."""
    x16 = np.asarray(x16, dtype=np.float32)
    hops = len(x16) // HOP
    padded = np.concatenate([np.zeros(WIN - HOP, dtype=np.float32), x16[: hops * HOP]])
    window = (0.5 * (1 - np.cos(2 * np.pi * np.arange(WIN) / (WIN - 1)))).astype(np.float32)
    bank = mel_bank()
    out = np.zeros((hops, NMEL), dtype=np.float32)
    for h in range(hops):
        seg = padded[h * HOP : h * HOP + WIN] * window
        spec = np.fft.rfft(seg.astype(np.float64), n=NFFT)
        power = (spec.real ** 2 + spec.imag ** 2).astype(np.float32)
        out[h] = 10.0 * np.log10(np.maximum(bank @ power, np.float32(1e-10)))
    return out


class Streaming:
    def __init__(self, model_path):
        import onnxruntime as ort

        so = ort.SessionOptions()
        so.intra_op_num_threads = 1
        so.inter_op_num_threads = 1
        self.sess = ort.InferenceSession(str(model_path), so, providers=["CPUExecutionProvider"])
        self.caches = [i for i in self.sess.get_inputs() if i.name.startswith("cache_")]

    def run(self, mel):
        state = {c.name: np.zeros(c.shape, dtype=np.float32) for c in self.caches}
        logits = np.zeros((len(mel), 15), dtype=np.float32)
        for t, frame in enumerate(mel):
            feed = dict(state)
            feed["audio_features"] = frame.reshape(1, 1, NMEL)
            names = ["viseme_logits"] + [f"cache_out_{i}" for i in range(len(self.caches))]
            res = self.sess.run(names, feed)
            logits[t] = res[0].reshape(15)
            state = {f"cache_{i}": res[1 + i] for i in range(len(self.caches))}
        return logits


def sigmoid(l):
    return 1.0 / (1.0 + np.exp(-np.clip(l, -50, 50)))


def smoother(w, alpha=0.7):
    """VisemeSmoother.Step per mel frame (double EMA, lag-cancelling lead term, clamped)."""
    s1 = np.zeros(15)
    s2 = np.zeros(15)
    s1[0] = s2[0] = 1.0
    out = np.zeros_like(w)
    for t in range(len(w)):
        s1 = s1 * alpha + w[t] * (1 - alpha)
        s2 = s2 * alpha + s1 * (1 - alpha)
        out[t] = np.clip(s1 + s1 - s2, 0, 1)
    return out


def reference(x, rate, streaming):
    """audio (float32 mono at `rate`) -> dict(mel, logits, weights (sigmoid), smoothed (Basis final))."""
    mel = mel_frames(resample_to_16k(x, rate))
    logits = streaming.run(mel)
    w = sigmoid(logits)
    return dict(mel=mel, logits=logits, weights=w, smoothed=smoother(w))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("input", help="mono float32 raw (.f32)")
    ap.add_argument("rate", type=int)
    ap.add_argument("out", help="npz")
    ap.add_argument("--model", default=str(Path(__file__).resolve().parents[2] / "native/viseme-model/model.onnx"))
    a = ap.parse_args()
    r = reference(np.fromfile(a.input, dtype="<f4"), a.rate, Streaming(a.model))
    np.savez(a.out, **r)


if __name__ == "__main__":
    main()
