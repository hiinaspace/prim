#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy"]
# ///
"""Summarise matrix.py's results.jsonl: one line per condition, medians over clips.

    report.py results.jsonl [--visible 0.2]

Columns (Prim's final mouth, i.e. after expressions.gd's smoothing, over speech hops only):
  open>V   median over clips of the share of speech hops whose opening is above V (the visible threshold)
  p50/p90  median over clips of the opening percentiles
  cls      median number of viseme classes that win at least 2% of speech hops
  weak     clips whose p50 is under half of that clip's own p50 at the clean -25 dBFS cell (and under 0.2)
  ref p50  the Basis reference's p50 (smoothed weights), when the run had --ref; dP50 = prim - ref (median of per-clip differences)
"""
import json, sys
from collections import defaultdict
import numpy as np

rows = [json.loads(l) for l in open(sys.argv[1])]
base = {r["clip"]: r["prim_final"]["p50"] for r in rows if r["cond"] == "level-25"}
by = defaultdict(list)
for r in rows:
    by[r["cond"]].append(r)
has_ref = any("ref_final" in r for r in rows)
head = f"{'condition':24}{'n':>3} {'open>0.2':>9}{'p50':>7}{'p90':>7}{'cls':>5}{'weak':>6}"
if has_ref:
    head += f"{'ref p50':>9}{'dP50':>7}{'dP50max':>8}"
print(head)
for c, rs in by.items():
    f = lambda k, j: float(np.median([r[k][j] for r in rs]))
    weak = sum(1 for r in rs if r["prim_final"]["p50"] < 0.5 * base.get(r["clip"], 1) and r["prim_final"]["p50"] < 0.2)
    line = f"{c:24}{len(rs):>3} {f('prim_final','frac'):>9.2f}{f('prim_final','p50'):>7.2f}{f('prim_final','p90'):>7.2f}{f('prim_final','classes'):>5.0f}{weak:>6}"
    if has_ref and all("ref_final" in r for r in rs):
        d = [r["prim_final"]["p50"] - r["ref_final"]["p50"] for r in rs]
        line += f"{f('ref_final','p50'):>9.2f}{np.median(d):>7.2f}{max(d, key=abs):>8.2f}"
    print(line)
