#!/usr/bin/env python3
"""Inventory table: per test binary, tests, per-test seconds (full run, 7-way pool), CPU seconds
(per-binary run minus the ~0.8 s cargo/nextest overhead of one invocation), compile+link seconds (warm timings).
Usage: inventory.py DIR   (DIR = unpacked ts1-out from measure.sh)"""
import json, re, sys, collections
from pathlib import Path
d = Path(sys.argv[1])
lst = json.load(open(d/"list.json"))["rust-suites"]
pat = re.compile(r'^\s+PASS\s+\[\s*([\d.]+)s\]\s+\(\s*\d+/\d+\)\s+(\S+)')
bt = collections.Counter(); mx = collections.Counter()
for l in open(d/"full-run.log"):
    m = pat.match(l)
    if m:
        t = float(m.group(1)); bt[m.group(2)] += t; mx[m.group(2)] = max(mx[m.group(2)], t)
cpu = {}; real = {}
for l in open(d/"per-binary.tsv"):
    b, r = l.rstrip("\n").split("\t")
    p = r.split()
    try:
        real[b] = float(p[0]); cpu[b] = float(p[1]) + float(p[2])
    except ValueError:
        real[b] = float(p[0]) if p else 0; cpu[b] = float("nan")
units = json.load(open(d/"warm-units.json"))
def unit_for(b):
    if "::" in b:
        crate, t = b.split("::", 1)
        if t.startswith("bin/"): sel = lambda u: u["name"] == crate and f'"{t[4:]}" bin' in u["target"] and "(test)" in u["target"]
        else: sel = lambda u: u["name"] == crate and u["target"].strip().startswith(t + ' "test"')
    else:
        sel = lambda u: u["name"] == b and '"lib" (test)' in u["target"]
    return sum(u["duration"] for u in units if sel(u))
PROP = json.load(open(Path(__file__).with_name("props.json")))
rows = []
for b, v in lst.items():
    n = len(v["testcases"]);
    if n == 0: continue
    ign = sum(1 for tc in v["testcases"].values() if tc.get("ignored"))
    rows.append((bt[b], b, n, ign, mx[b], cpu.get(b, float("nan")), unit_for(b)))
rows.sort(reverse=True)
print("| Binary | tests (ignored) | sum of test s | longest s | CPU s | compile+link s | protects |")
print("|---|---|---|---|---|---|---|")
for s, b, n, ign, m, c, u in rows:
    cc = "" if c != c else f"{max(c-0.8,0):.1f}"
    print(f"| {b} | {n} ({ign}) | {s:.1f} | {m:.1f} | {cc} | {u:.1f} | {PROP.get(b,'')} |")
