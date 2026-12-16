#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "soundfile"]
# ///
"""How much of a vowel-only avatar's small mouth comes from the consonant mixtures (expressions.gd APPROX)?

At -25 dBFS speech over the corpus: which group of classes holds the largest weight per speech hop, the mean summed weight per group,
and the mouth opening (expressions.gd's smoothing, then mouth_open) four ways:
  current      the APPROX rows now in client/avatar/expressions.gd
  vowels only  consonant classes contribute nothing but the sil/PP closure (a pure-vowel mapping)
  reference    the consonant rows of the CATS Blender plugin (MIT, tools/viseme.py; the same numbers in VRMConverterForVRChat,
               MPL-2.0, BlendShapeReplacer.cs) re-expressed on our vowels: CATS "ch" = VRM I = ih, "o" = oh
  authored     proxy for an avatar with all 15 shapes authored: each class opens its own shape at its weight, the intended opening of a
               consonant being the largest coefficient of its reference row (vowels 1.0)
    consonant_study.py --eval EVAL [--clips substr,...]"""
import argparse, subprocess, sys, tempfile
from pathlib import Path
import numpy as np
sys.path.insert(0, str(Path(__file__).resolve().parent))
import common, conditions  # noqa: E402

# columns: aa ih ou ee oh  (common.VOWELS order)
REF = {2: [0.2, 0.4, 0, 0, 0], 3: [0.4, 0, 0, 0, 0.15], 4: [0.3, 0.7, 0, 0, 0], 5: [0.7, 0.4, 0, 0, 0],
       6: [0, 1.0, 0, 0, 0], 7: [0, 0.8, 0, 0, 0], 8: [0.2, 0.7, 0, 0, 0], 9: [0, 0.5, 0, 0, 0.3]}
NONE = {k: [0] * 5 for k in common.MIX}
GROUPS = {"sil/PP": [0, 1], "consonants FF..RR": list(range(2, 10)), "vowels": [10, 11, 12, 13, 14]}


def opening(w, mode, fps=90.0):
    """expressions.gd's one-pole smoothing then the opening; `mode` picks the consonant treatment."""
    mix = {"current": common.MIX, "vowels only": NONE, "reference": REF}.get(mode)
    n = len(w)
    frames = int(n * 0.01 * fps)
    dt = 1 / fps
    cur = np.zeros(15)
    out = np.zeros(frames)
    intent = np.ones(15)
    for i, r in REF.items():
        intent[i] = max(r)
    intent[:2] = 0
    for f in range(frames):
        t = f * dt
        target = np.clip(w[min(n - 1, int(t / 0.01))], 0, 1).copy()
        closure = max(target[0], target[1])
        target[2:] *= 1 - closure
        k = np.where(target > cur, 45.0, 35.0)
        cur = cur + (target - cur) * (1 - np.exp(-dt * k))
        if mode == "authored":
            out[f] = (cur[2:] * intent[2:]).max()
        else:
            v = np.array([cur[i] for i in common.VOWELS])
            for i, m in mix.items():
                v = v + cur[i] * np.array(m)
            out[f] = v.max() / max(1.0, v.sum())
    return out[np.minimum(frames - 1, (np.arange(n) * 0.01 * fps).astype(int))]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--eval", required=True)
    ap.add_argument("--clips", default="")
    a = ap.parse_args()
    share, mean_sum, res = [], [], {m: [] for m in ("current", "vowels only", "reference", "authored")}
    with tempfile.TemporaryDirectory() as tmp:
        for c in common.spec()["clips"]:
            if a.clips and not any(t in c["id"] for t in a.clips.split(",")):
                continue
            x = common.load_clip(c["id"])
            mask = common.speech_mask(x)
            y = conditions.q16(conditions.at_level(x, mask, -25.0))
            f = Path(tmp) / "x.f32"
            y.astype("<f4").tofile(f)
            subprocess.run([a.eval, f"{f}:48000:{f}.bin"], check=True, cwd=common.ROOT)
            w = np.fromfile(f"{f}.bin", dtype="<f4").reshape(-1, 110)[:, 95:]
            m = mask[: len(w)]
            sp = w[m]
            gmax = np.stack([sp[:, ix].max(axis=1) for ix in GROUPS.values()], axis=1)
            share.append(np.bincount(gmax.argmax(axis=1), minlength=3) / len(sp))
            mean_sum.append([sp[:, ix].sum(axis=1).mean() for ix in GROUPS.values()])
            for k in res:
                o = opening(w, k)[m]
                res[k].append([np.percentile(o, 50), np.percentile(o, 90), (o > 0.6).mean()])
    print(f"{'group':20}{'hops where it holds the largest weight':>42}{'mean summed weight':>22}")
    for i, g in enumerate(GROUPS):
        print(f"{g:20}{np.mean([s[i] for s in share]):42.2f}{np.mean([s[i] for s in mean_sum]):22.2f}")
    print(f"\n{'opening (median over clips)':30}{'p50':>6}{'p90':>6}{'>0.6':>7}")
    for k, v in res.items():
        v = np.median(np.array(v), axis=0)
        print(f"{k:30}{v[0]:6.2f}{v[1]:6.2f}{v[2]:7.2f}")


main()
