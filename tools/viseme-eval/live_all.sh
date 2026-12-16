#!/bin/bash
# The real-time scenarios for a handful of clips; heavy-ish (about 20 minutes): run through local-job.
#   local-job --cpus 3 -- tools/viseme-eval/live_all.sh PATH_TO_prim OUT_DIR
set -u
PRIM=$1; OUT=$2
CLIPS=vctk-p237,vctk-p243,ami-EN2002a-MEE073,ami-EN2002c-FEO072,libri-other-4294-35475-0005,so762-0981
cd "$(dirname "$0")/../.."
export VISEME_EVAL=${VISEME_EVAL:-$PWD/target/release/examples/eval}
run() { uv run --script tools/viseme-eval/live.py --prim "$PRIM" --clips "$CLIPS" --out "$OUT" "$@" > /dev/null || echo "FAILED: $*"; }
for s in steady irregular gaps drift+ drift- rate44100 stereo load; do run --scenario $s --agc on; done
run --scenario steady --agc off
run --scenario load --agc off
run --scenario steady --agc on --level -40
run --scenario steady --agc off --level -40
