#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "soundfile", "onnxruntime"]
# ///
"""Run the corpus through the conditions matrix and Prim's chain (and, with --ref, the Basis reference).

    matrix.py --eval target/release/examples/eval [--clips SUBSTR] [--conds SUBSTR,...] [--ref] [--out DIR]

Needs the corpus (fetch_corpus.py) and the built `eval` example (cargo build --release -p prim-viseme --example eval).
Writes results.jsonl (one row per clip x condition); report.py turns it into tables. Heavy: run through
`local-job` on a build host; the quick subset (tools/viseme-eval/quick.sh) is what CI runs.
"""
import argparse, json, subprocess, sys, tempfile
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common, conditions, ref_runner  # noqa: E402


def read_dump(path):
    a = np.fromfile(path, dtype="<f4").reshape(-1, 110)
    return a[:, :80], a[:, 80:95], a[:, 95:110]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--eval", required=True)
    ap.add_argument("--corpus", default=str(common.CORPUS))
    ap.add_argument("--out", default=str(common.DEFAULT_CACHE / "matrix"))
    ap.add_argument("--clips", default="", help="comma list of substrings of clip ids; empty = all")
    ap.add_argument("--conds", default="", help="comma list of substrings; empty = all")
    ap.add_argument("--ref", action="store_true", help="also run the Basis reference on each cell")
    ap.add_argument("--chunk", type=int, default=0, help="push chunk size in samples (0 = 10 ms)")
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    corpus = Path(a.corpus)
    noise = {p.stem: common.sf.read(str(p), dtype="float32")[0] for p in sorted(corpus.glob("demand-*.wav"))}
    streaming = ref_runner.Streaming(common.ROOT / "native/viseme-model/model.onnx") if a.ref else None
    wanted = [s for s in a.conds.split(",") if s]
    clips = [c["id"] for c in common.spec()["clips"] if not a.clips or any(t in c["id"] for t in a.clips.split(","))]
    rows = open(out / "results.jsonl", "w")
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        for cid in clips:
            x = common.load_clip(cid, corpus)
            cells = conditions.build(cid, x, noise)
            mask = cells.pop("_mask")[0]
            names = [n for n in cells if not wanted or any(w in n for w in wanted)]
            jobs = []
            for n in names:
                y, rate = cells[n]
                f = Path(tmp) / f"{n}.f32"
                y.astype("<f4").tofile(f)
                jobs.append(f"{f}:{rate}:{f}.bin")
            cmd = [a.eval] + (["--chunk", str(a.chunk)] if a.chunk else []) + jobs
            subprocess.run(cmd, check=True, cwd=common.ROOT)
            for n in names:
                y, rate = cells[n]
                f = Path(tmp) / f"{n}.f32"
                mel, logits, w = read_dump(f"{f}.bin")
                hops = min(len(w), len(mask))
                row = dict(clip=cid, cond=n, rate=rate, hops=int(hops))
                raw = common.mouth_open(w)
                fin = common.prim_smoothed_open(w)
                row["prim_raw"] = common.summarize(raw, w, mask)
                row["prim_final"] = common.summarize(fin, w, mask)
                if a.ref:
                    r = ref_runner.reference(y, rate, streaming)
                    ws = r["smoothed"]
                    row["ref_final"] = common.summarize(common.mouth_open(ws), ws, mask)
                    k = min(len(w), len(r["weights"]))
                    row["parity"] = dict(mel_max=float(np.abs(mel[:k] - r["mel"][:k]).max()), mel_mean=float(np.abs(mel[:k] - r["mel"][:k]).mean()),
                                         logit_max=float(np.abs(logits[:k] - r["logits"][:k]).max()), logit_mean=float(np.abs(logits[:k] - r["logits"][:k]).mean()),
                                         w_max=float(np.abs(w[:k] - r["weights"][:k]).max()), hops_prim=int(len(w)), hops_ref=int(len(r["weights"])))
                rows.write(json.dumps(row) + "\n")
                rows.flush()
            print(cid, len(names), "cells", flush=True)
    rows.close()


main()
