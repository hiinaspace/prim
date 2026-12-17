#!/usr/bin/env bash
# TS1 measurement driver. Run inside `nix develop -c`. Writes results to $OUT (default ts1-out/).
# Steps: (1) warm test build with --timings, (2) nextest list json, (3) one full nextest run with
# junit in the ci profile, (4) per-binary runs with user/sys CPU, (5) optional cold build timings.
set -uo pipefail
OUT=${OUT:-ts1-out}; mkdir -p "$OUT"
{ echo "nproc=$(nproc)"; uname -a; cargo --version; rustc --version; cargo nextest --version | head -1; echo "target=$CARGO_TARGET_DIR"; } > "$OUT/env.txt"
T=${CARGO_TARGET_DIR:-target}
if [ "${STEP_BUILD:-1}" = 1 ]; then
  rm -rf "$T/cargo-timings"
  s=$(date +%s%N)
  cargo test --workspace --locked --no-run --timings 2> "$OUT/build.stderr"
  echo "warm test build wall: $(( ($(date +%s%N) - s) / 1000000 )) ms" | tee "$OUT/build-wall.txt"
  cp "$T"/cargo-timings/cargo-timing-*.html "$OUT/warm-timing.html" 2>/dev/null || true
fi
cargo nextest list --workspace --locked --message-format json > "$OUT/list.json" 2> "$OUT/list.stderr"
if [ "${STEP_FULL:-1}" = 1 ]; then
  s=$(date +%s%N)
  cargo nextest run --workspace --locked --profile ci --no-fail-fast > "$OUT/full-run.log" 2>&1
  echo "full nextest wall: $(( ($(date +%s%N) - s) / 1000000 )) ms" | tee "$OUT/full-wall.txt"
  cp "$T"/nextest/ci/junit.xml "$OUT/full-junit.xml" 2>/dev/null || true
fi
if [ "${STEP_BIN:-1}" = 1 ]; then
  : > "$OUT/per-binary.tsv"
  python3 -I - "$OUT/list.json" > "$OUT/binids.txt" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
for k,v in d["rust-suites"].items():
    if v["testcases"]: print(k)
PY
  TIMEFORMAT='%R %U %S'
  while read -r b; do
    { time cargo nextest run --workspace --locked --profile ci --no-fail-fast -E "binary_id($b)" > "$OUT/bin-$(echo "$b" | tr ':/' '__').log" 2>&1 ; } 2> "$OUT/.t"
    rc=$?
    printf '%s\t%s\n' "$b" "$(tail -1 "$OUT/.t")" >> "$OUT/per-binary.tsv"
    cp "$T"/nextest/ci/junit.xml "$OUT/junit-$(echo "$b" | tr ':/' '__').xml" 2>/dev/null || true
  done < "$OUT/binids.txt"
fi
if [ "${STEP_COLD:-0}" = 1 ]; then
  C=${COLD_DIR:-/tmp/ts1-cold}; rm -rf "$C"
  s=$(date +%s%N)
  CARGO_TARGET_DIR=$C cargo test --workspace --locked --no-run --timings 2> "$OUT/cold.stderr"
  echo "cold test build wall: $(( ($(date +%s%N) - s) / 1000000 )) ms" | tee "$OUT/cold-wall.txt"
  cp "$C"/cargo-timings/cargo-timing-*.html "$OUT/cold-timing.html" 2>/dev/null || true
  rm -rf "$C"
fi
