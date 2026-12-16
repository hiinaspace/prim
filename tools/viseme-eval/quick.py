#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "soundfile", "onnxruntime"]
# ///
"""The always-on subset: six corpus clips through the cells that matter, with the pass/fail bounds the full matrix
justified (tools/viseme-eval/README.md). Fetches the clips by pinned hash first (about 6 MB).

    quick.py --eval target/release/examples/eval [--corpus DIR] [--fault level-gate]

Checks, per clip (all over speech hops, Prim's final mouth):
  - level independence: p50 opening at -45 dBFS and at -6 dBFS is at least 0.75 of the p50 at -25 dBFS;
  - a clean talker's mouth is visible: p90 opening at -25 dBFS above 0.5, and 8 or more viseme classes win;
  - ordinary background: washing-machine noise at 10 dB SNR keeps p50 above 0.6 of clean;
  - the 44.1 kHz and 16 kHz paths and an Opus 24 kb/s round trip keep p50 above 0.8 of clean.
Exit 1 with the failing cells listed. `--fault level-gate` expects the evaluator built with the `mutant-level-gate`
feature (frames under -35 dBFS read as silence): the level check must then fail.
"""
import argparse, json, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import common  # noqa: E402

CLIPS = ["vctk-p237", "vctk-p243", "vctk-p231", "ami-EN2002c-FEO072", "libri-other-4294-35475-0005", "so762-0981"]
CONDS = ["level-45", "level-25", "level-6", "noise-washing-snr10", "opus24", "rate44100", "rate16000"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--eval", required=True)
    ap.add_argument("--corpus", default=str(common.CORPUS))
    ap.add_argument("--fault", choices=["level-gate"])
    a = ap.parse_args()
    ids = ",".join(CLIPS)
    for c in CLIPS:
        subprocess.run(["uv", "run", "--script", str(HERE / "fetch_corpus.py"), "--out", a.corpus, "--only", c], check=True)
    with tempfile.TemporaryDirectory() as out:
        subprocess.run(["uv", "run", "--script", str(HERE / "matrix.py"), "--eval", a.eval, "--corpus", a.corpus, "--out", out,
                        "--clips", ids, "--conds", ",".join(CONDS)], check=True)
        rows = [json.loads(l) for l in open(Path(out) / "results.jsonl")]
    cell = {(r["clip"], r["cond"]): r["prim_final"] for r in rows}
    bad = []
    for c in CLIPS:
        base = cell[(c, "level-25")]
        for cond, ratio in (("level-45", 0.75), ("level-6", 0.75), ("noise-washing-snr10", 0.6), ("opus24", 0.8), ("rate44100", 0.8), ("rate16000", 0.8)):
            if (c, cond) not in cell:
                continue  # opus cells are skipped when ffmpeg is missing
            got = cell[(c, cond)]["p50"]
            if got < ratio * base["p50"]:
                bad.append(f"{c} {cond}: p50 {got:.2f} < {ratio} x clean {base['p50']:.2f}")
        if base["p90"] < 0.5 or base["classes"] < 8:
            bad.append(f"{c} clean: p90 {base['p90']:.2f} (need >0.5), classes {base['classes']} (need >=8)")
    print(f"quick: {len(rows)} cells, {len(bad)} failing")
    for b in bad:
        print("  FAIL", b)
    sys.exit(1 if bad else 0)


main()
