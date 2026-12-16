"""Shared helpers for the viseme evaluation tools: corpus loading, speech mask, Prim's mouth mixing."""
import json
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DEFAULT_CACHE = ROOT / ".local/viseme-eval"
CORPUS = DEFAULT_CACHE / "corpus"

VOWELS = [10, 12, 14, 11, 13]  # aa ih ou ee oh
MIX = {
    2: [0.0, 0.30, 0.0, 0.0, 0.0], 3: [0.25, 0.15, 0.0, 0.0, 0.0], 4: [0.15, 0.35, 0.0, 0.0, 0.0],
    5: [0.30, 0.15, 0.0, 0.0, 0.0], 6: [0.0, 0.55, 0.15, 0.0, 0.0], 7: [0.0, 0.45, 0.0, 0.0, 0.0],
    8: [0.0, 0.25, 0.0, 0.0, 0.0], 9: [0.0, 0.15, 0.25, 0.0, 0.0],
}
NAMES = ["sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou"]


def spec():
    return json.loads((HERE / "corpus.json").read_text())


def load_clip(clip_id, corpus=None):
    """float32 mono at 48 kHz (the microphone format) in -1..1."""
    x, rate = sf.read(str(Path(corpus or CORPUS) / f"{clip_id}.wav"), dtype="float32", always_2d=True)
    assert rate == 48000, rate
    return x[:, 0]


def frame_db(x, rate=48000, hop_ms=10, win_ms=25):
    """RMS dBFS per 10 ms hop over a 25 ms window ending at the hop's end (hop h covers samples up to (h+1)*hop)."""
    hop, win = rate * hop_ms // 1000, rate * win_ms // 1000
    n = len(x) // hop
    pad = np.concatenate([np.zeros(win - hop, dtype=np.float32), x[: n * hop]])
    c = np.concatenate([[0.0], np.cumsum(pad.astype(np.float64) ** 2)])
    s = (c[win + hop * np.arange(n)] - c[hop * np.arange(n)]) / win
    return 10 * np.log10(np.maximum(s, 1e-12))


def speech_mask(clean48):
    """Hops that hold speech in the CLEAN clip: within 30 dB of its p95 frame level and above -70 dBFS (pre-gain)."""
    db = frame_db(clean48)
    p95 = np.percentile(db, 95)
    return db > max(p95 - 30.0, -70.0)


def mouth_open(w, closure_from=(0, 1)):
    """Python twin of prim_viseme::mouth_open. `closure_from` names the visemes that close the mouth (default sil and PP,
    as expressions.gd does); () is no closure at all."""
    w = np.atleast_2d(w)
    closure = np.max(w[:, list(closure_from)], axis=1) if closure_from else np.zeros(len(w))
    v = np.stack([w[:, i] * (1 - closure) for i in VOWELS], axis=1)
    for i, m in MIX.items():
        v += (w[:, i] * (1 - closure))[:, None] * np.array(m)[None, :]
    return v.max(axis=1) / np.maximum(1.0, v.sum(axis=1))


def prim_smoothed_open(w, fps=90.0, closure_from=(0, 1), gain=1.0):
    """What client/avatar/expressions.gd does after the file: the latest hop's weights held, sampled every
    1/fps, one-pole per viseme (rise 45/s, fall 35/s), closure from sil/PP, then mouth_open on the result.
    Returns the opening per 10 ms hop (the render frame nearest the end of each hop)."""
    n = len(w)
    t_end = (np.arange(n) + 1) * 0.01
    frames = int(n * 0.01 * fps)
    dt = 1.0 / fps
    cur = np.zeros(15)
    out = np.zeros(frames)
    for f in range(frames):
        t = f * dt
        hop = min(n - 1, int(t / 0.01))
        target = np.clip(w[hop], 0, 1).copy()
        if gain != 1.0:
            target[1:] = np.minimum(1.0, target[1:] * gain)
        closure = max([target[i] for i in closure_from], default=0.0)
        target[2:] *= 1 - closure
        k = np.where(target > cur, 45.0, 35.0)
        cur = cur + (target - cur) * (1 - np.exp(-dt * k))
        out[f] = mouth_open_nonclosure(cur)
    idx = np.minimum(frames - 1, ((np.arange(n)) * 0.01 * fps).astype(int))
    return out[idx]


def mouth_open_nonclosure(cur):
    """mouth_open of weights whose closure is already applied (expressions.gd multiplies once)."""
    v = np.array([cur[i] for i in VOWELS])
    for i, m in MIX.items():
        v = v + cur[i] * np.array(m)
    return float(v.max() / max(1.0, v.sum()))


def summarize(opening, w, mask, visible=0.2):
    """Per-clip numbers over speech hops: share above `visible`, p50/p90 opening, viseme classes that win >=2%."""
    m = mask[: len(opening)]
    o = opening[: len(m)][m]
    if len(o) == 0:
        return dict(n=0, frac=0.0, p50=0.0, p90=0.0, classes=0)
    win = np.argmax(w[: len(m)][m], axis=1)
    share = np.bincount(win, minlength=15) / len(win)
    return dict(n=int(len(o)), frac=float((o > visible).mean()), p50=float(np.percentile(o, 50)),
                p90=float(np.percentile(o, 90)), classes=int((share >= 0.02).sum()),
                sil=float(share[0]))
