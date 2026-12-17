#!/usr/bin/env bash
# TS1 experiments. HEAD = merged integration tests, HEAD~1 = as on main. Run inside `nix develop -c`.
#  A: unmerged, dependencies/ mtimes frozen (opus build script stays fresh)  -> warm build timings
#  B: merged, every workspace .rs touched (full rebuild), same frozen deps   -> warm build timings, then nextest
#  C: unmerged, cold build with lld                                           -> timings (compare cold-timing.html of base)
set -uo pipefail
OUT=${OUT:-ts1-out}; mkdir -p "$OUT"; T=${CARGO_TARGET_DIR:?}
ms() { echo $(( ($(date +%s%N) - $1) / 1000000 )); }
freeze() { find dependencies -type f -exec touch -d @946684800 {} + 2>/dev/null; }
touch_ws() { find crates native tools -name '*.rs' -exec touch {} +; }
find "$T/debug" -type f ! -writable -delete 2>/dev/null
git checkout -q 4635d6a && freeze
rm -rf "$T/cargo-timings"; s=$(date +%s%N)
cargo test --workspace --locked --no-run --timings 2> "$OUT/A.stderr"; echo "A rc=$?"; grep -E "^error" -A12 "$OUT/A.stderr" | head -30; echo "A unmerged frozen-deps warm build ms: $(ms $s)" | tee "$OUT/A-wall.txt"
cp "$T"/cargo-timings/cargo-timing-*.html "$OUT/A-timing.html"
git checkout -q 4531313 && freeze && touch_ws
rm -rf "$T/cargo-timings"; s=$(date +%s%N)
cargo test --workspace --locked --no-run --timings 2> "$OUT/B.stderr"; echo "B rc=$?"; grep -E "^error" -A12 "$OUT/B.stderr" | head -30; echo "B merged frozen-deps warm build ms: $(ms $s)" | tee "$OUT/B-wall.txt"
cp "$T"/cargo-timings/cargo-timing-*.html "$OUT/B-timing.html"
s=$(date +%s%N)
cargo nextest run --workspace --locked --profile ci --no-fail-fast > "$OUT/B-full-run.log" 2>&1; echo "B nextest ms: $(ms $s)" | tee "$OUT/B-nextest-wall.txt"
if [ "${STEP_LLD:-0}" = 1 ]; then
  git checkout -q 4635d6a
  C=${COLD_DIR:-/tmp/ts1-cold}; rm -rf "$C"; s=$(date +%s%N)
  RUSTFLAGS='-C link-arg=-fuse-ld=lld' CARGO_TARGET_DIR=$C cargo test --workspace --locked --no-run --timings 2> "$OUT/C.stderr"; echo "C lld cold build ms: $(ms $s)" | tee "$OUT/C-wall.txt"
  cp "$C"/cargo-timings/cargo-timing-*.html "$OUT/C-timing.html"; rm -rf "$C"
fi
for v in A B C; do
  [ -f "$OUT/$v-timing.html" ] || continue
  python3 -I - "$OUT/$v-timing.html" "$v" <<'PY'
import re,json,sys
h=open(sys.argv[1]).read()
d=json.loads(re.search(r'const UNIT_DATA = (\[.*?\]);\n',h,re.S).group(1))
print("UNITS-"+sys.argv[2], json.dumps([[u['name'],u['target'],round(u['start'],2),round(u['duration'],2)] for u in d]))
PY
done
echo "=== walls"; cat "$OUT"/*-wall.txt
grep -E "Summary|FAIL \[" "$OUT/B-full-run.log" | head -20
