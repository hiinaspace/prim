#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "soundfile"]
# ///
"""What the post-processing does to the model's weights on the corpus: openings with expressions.gd's closure (sil and PP), with
PP only, and with none; and a weight gain, all at -25 dBFS speech. Prints medians over clips of p50 / p90 and the share of
speech hops above 0.2 / 0.4 / 0.6 (visible / clear / wide).  study.py --eval EVAL [--clips substr,...]"""
import argparse, subprocess, sys, tempfile
from pathlib import Path
import numpy as np
sys.path.insert(0, str(Path(__file__).resolve().parent))
import common, conditions  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("--eval", required=True)
ap.add_argument("--clips", default="")
a = ap.parse_args()
VARIANTS = {"current (sil+PP closure)": dict(), "PP closure only": dict(closure_from=(1,)), "no closure": dict(closure_from=()),
            "current, weight gain x1.5": dict(gain=1.5), "PP only, gain x1.5": dict(closure_from=(1,), gain=1.5), "current, gain x2": dict(gain=2.0)}
res = {k: [] for k in VARIANTS}
extra = []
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
        for k, kw in VARIANTS.items():
            o = common.prim_smoothed_open(w, **kw)[m[: len(w)]]
            res[k].append([np.percentile(o, 50), np.percentile(o, 90), (o > 0.2).mean(), (o > 0.4).mean(), (o > 0.6).mean()])
        sp = w[m]
        vow = sp[:, [10, 11, 12, 13, 14]].max(axis=1)
        extra.append([(sp[:, 0] > 0.1).mean(), ((sp[:, 0] > 0.1) & (vow > 0.3)).mean(), np.median(vow), np.percentile(vow, 90)])
print(f"{'variant':30}{'p50':>6}{'p90':>6}{'>0.2':>7}{'>0.4':>7}{'>0.6':>7}")
for k, v in res.items():
    v = np.median(np.array(v), axis=0)
    print(f"{k:30}{v[0]:6.2f}{v[1]:6.2f}{v[2]:7.2f}{v[3]:7.2f}{v[4]:7.2f}")
e = np.median(np.array(extra), axis=0)
print(f"speech hops with sil>0.1: {e[0]:.2f}; with sil>0.1 AND a vowel>0.3: {e[1]:.2f}; median / p90 of the largest vowel weight: {e[2]:.2f} / {e[3]:.2f}")
