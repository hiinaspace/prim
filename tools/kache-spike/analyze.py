#!/usr/bin/env python3
"""Per-phase hit/miss summary from the cumulative events-<phase>.jsonl snapshots run.sh saves.
usage: analyze.py OUTDIR PHASE [PHASE ...]   (phases in the order they ran, e.g. B C H0 H1 H2 F1 F2)"""
import collections, json, sys

out, phases = sys.argv[1], sys.argv[2:]
prev = 0
for ph in phases:
    try:
        lines = [l for l in open(f"{out}/events-{ph}.jsonl") if l.startswith("{")]
    except FileNotFoundError:
        print(ph, "no events file"); continue
    new = [json.loads(l) for l in lines[prev:]]
    prev = len(lines)
    ev = [e for e in new if e.get("event") != "heartbeat" and "result" in e]
    c = collections.Counter(e["result"] for e in ev)
    hit = [e for e in ev if e["result"] in ("local_hit", "remote_hit", "prefetch_hit")]
    miss = [e for e in ev if e["result"] == "miss"]
    print(f"== {ph}: {len(ev)} events {dict(c)}; hit wrapper time {sum(e['elapsed_ms'] for e in hit)/1000:.1f}s, "
          f"miss wrapper time {sum(e['elapsed_ms'] for e in miss)/1000:.1f}s")
    for e in sorted(miss, key=lambda e: -e["elapsed_ms"])[:25]:
        print(f"   miss {e['crate_name']:<26} {e['elapsed_ms']:>7} ms {e.get('package','')}")
