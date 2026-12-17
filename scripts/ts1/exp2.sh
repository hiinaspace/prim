#!/usr/bin/env bash
# TS1 experiment 2: nextest pool shape. Unmerged tests. Run inside `nix develop -c`.
set -uo pipefail
OUT=${OUT:-ts1-out}; mkdir -p "$OUT"; T=${CARGO_TARGET_DIR:?}
ms() { echo $(( ($(date +%s%N) - $1) / 1000000 )); }
nproc > "$OUT/nproc.txt"; cargo test --workspace --locked --no-run 2> "$OUT/build.stderr"
SENS='test(=rt_delay_stays_small_while_the_core_is_flooded) | test(=listener_poses_are_forwarded_at_once_and_replaced_not_queued) | test(=listener_age_is_stamped_per_block_from_the_source_time) | test(=two_talkers_render_non_silent_stereo_placed_on_their_seats_at_the_matched_level) | (binary_id(prim::audio) & test(=loopback_goes_through_opus)) | (binary_id(prim::watch) & test(=hidden_half_second_offset_is_corrected))'
cp .config/nextest.toml "$OUT/nextest-base.toml"
for v in 14:7 14:4; do
  th=${v%%:*}; req=${v##*:}
  cat .config/nextest.toml > ".config/ts1-$th-$req.toml"
  cat >> ".config/ts1-$th-$req.toml" <<EOT

[profile.x]
inherits = "ci"
test-threads = $th

[[profile.x.overrides]]
filter = '''$SENS'''
threads-required = $req
EOT
done
run() { # name, extra-args...
  local name=$1; shift
  local s; s=$(date +%s%N)
  "$@" > "$OUT/run-$name.log" 2>&1; local rc=$?
  echo "$name rc=$rc wall_ms=$(ms $s)" | tee -a "$OUT/walls.txt"
}
for pass in 1; do
  run "t7-p$pass"        cargo nextest run --workspace --locked --profile ci --no-fail-fast
  run "t14r7-p$pass"     cargo nextest run --workspace --locked --config-file .config/ts1-14-7.toml --profile x --no-fail-fast
  run "t14r4-p$pass"     cargo nextest run --workspace --locked --config-file .config/ts1-14-4.toml --profile x --no-fail-fast
done
# seeds 5 (sim tests only): patch the const, rebuild just that test, run the 14/7 shape
sed -i 's/^const SEEDS: u64 = 50;/const SEEDS: u64 = 5;/' crates/room-core/tests/sim.rs
cargo test --workspace --locked --no-run 2>> "$OUT/build.stderr"
for pass in 1; do
  run "t14r7-seeds5-p$pass" cargo nextest run --workspace --locked --config-file .config/ts1-14-7.toml --profile x --no-fail-fast
  run "t7-seeds5-p$pass"    cargo nextest run --workspace --locked --profile ci --no-fail-fast
done
echo "=== walls"; cat "$OUT/walls.txt"
for f in "$OUT"/run-*.log; do echo "=== $f"; head -5 "$f"; grep -E "Summary|FAIL \[|SIGABRT|TIMEOUT" "$f" | head -12; done
echo "=== nproc $(cat "$OUT/nproc.txt")"
# per-test times of the 14/4 run, for the report
grep -E "^\s+(PASS|FAIL) " "$OUT/run-t14r4-p1.log" | sed 's/^ *//' | sort -t'[' -k2 -rn | head -50
