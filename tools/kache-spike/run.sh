#!/usr/bin/env bash
# kache spike for prim: measures a warm-cache build at a new path. Runs inside a cc-job pod
# (source in /w, sized like the CI runner: --cpu 7 --cpu-limit 7 --mem 16Gi). See
# tools/kache-spike/README.md for how it was launched and what the numbers mean.
#
# usage: run.sh baseline   # phase A (+G baseline test run) with no kache
#        run.sh kache      # phases B..G with kache
#
# Results land in /w/out (one log per step plus results.tsv: step, seconds, note).
set -uo pipefail

if [ "${KSPIKE_REEXEC:-}" != 1 ]; then
  # The script lives in the tree that is about to be moved; run from a copy.
  cp "$0" /tmp/kspike-run.sh
  KSPIKE_REEXEC=1 exec bash /tmp/kspike-run.sh "$@"
fi

MODE=${1:?baseline|kache}
OUT=/w/out
KACHE_VERSION=2.5.1
S1=/w/s1
export CARGO_HOME=/w/cargo-home
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-7}
export CARGO_TERM_COLOR=never
unset RUSTC_WRAPPER

mkdir -p "$OUT" /w/t /w/home /w/krun
export HOME=/w/home
export XDG_CACHE_HOME=/w/home/.cache
RES=$OUT/results.tsv

now() { date +%s.%N; }
# step NAME NOTE -- cmd...   : run, time, log to $OUT/NAME.log, append to results.tsv
step() {
  local name=$1 note=$2; shift 3
  local t0 t1 rc
  t0=$(now); "$@" >"$OUT/$name.log" 2>&1; rc=$?; t1=$(now)
  printf '%s\t%.1f\t%s\trc=%s\n' "$name" "$(echo "$t1 - $t0" | bc -l 2>/dev/null || python3 -c "print($t1-$t0)")" "$note" "$rc" | tee -a "$RES"
  return $rc
}

# Move the delivered source into /w/s1 so that other copies can sit beside it.
if [ ! -d $S1 ]; then
  mkdir $S1
  shopt -s dotglob
  for f in /w/*; do case $f in $S1|/w/out|/w/t|/w/.ccj|/w/home|/w/krun) ;; *) mv "$f" $S1/ ;; esac; done
  shopt -u dotglob
fi
echo "rustc $(rustc --version) cargo $(cargo --version)" | tee "$OUT/env.txt"
nproc >>"$OUT/env.txt"; free -g | sed -n 2p >>"$OUT/env.txt"; df -h /w | tail -1 >>"$OUT/env.txt"

# Dependencies are fetched once, untimed (the CI runner has a warm cargo home).
(cd $S1 && cargo fetch --locked) >"$OUT/fetch.log" 2>&1 || echo "cargo fetch failed" | tee -a "$RES"

build() { # SRC TARGET : the "build" being measured, as two timed steps
  local src=$1 tgt=$2 tag=$3
  (cd "$src" && CARGO_TARGET_DIR=$tgt step "$tag-tests-build" "nextest --no-run" -- cargo nextest run --workspace --locked --no-run)
  (cd "$src" && CARGO_TARGET_DIR=$tgt step "$tag-bins-build" "prim + prim_native" -- cargo build --locked -p prim -p prim_native)
}

run_tests() { # SRC TARGET TAG
  local src=$1 tgt=$2 tag=$3
  (cd "$src" && CARGO_TARGET_DIR=$tgt step "$tag-nextest" "ci profile" -- cargo nextest run --workspace --locked --profile ci --no-fail-fast)
  cp "$tgt/nextest/ci/junit.xml" "$OUT/$tag-junit.xml" 2>/dev/null
  (cd "$src" && CARGO_TARGET_DIR=$tgt step "$tag-doctest" "cargo test --doc" -- cargo test --workspace --locked --doc)
  grep -E "Summary|^ +(FAIL|SIGABRT|TIMEOUT|LEAK)" "$OUT/$tag-nextest.log" | sort -u >"$OUT/$tag-nextest.summary"
  grep -E "^test result|FAILED|failed" "$OUT/$tag-doctest.log" >"$OUT/$tag-doctest.summary"
  cat "$OUT/$tag-nextest.summary" "$OUT/$tag-doctest.summary" | tee -a "$RES"
}

if [ "$MODE" = baseline ]; then
  build $S1 /w/t/a A
  du -sh /w/t/a | tee "$OUT/A-target-size.txt"
  run_tests $S1 /w/t/a GA
  exit 0
fi

# ---------------------------------------------------------------- kache mode
mkdir -p /w/bin && cd /w/bin
python3 - <<'P'
import urllib.request
b = "https://github.com/kunobi-ninja/kache/releases/download/v2.5.1/kache-x86_64-unknown-linux-musl.tar.gz"
urllib.request.urlretrieve(b, "k.tgz"); urllib.request.urlretrieve(b + ".sha256", "k.sha")
P
(cd /w/bin && echo "$(cut -d' ' -f1 k.sha)  k.tgz" | sha256sum -c && tar xzf k.tgz kache kache-engine) | tee "$OUT/kache-install.txt"
[ -x /w/bin/kache ] || { echo 'kache install failed'; exit 1; }
cd /w
export PATH=/w/bin:$PATH
kache --version | tee -a "$OUT/kache-install.txt"

export KACHE_RUNTIME_DIR=/w/krun        # without a writable HOME the daemon socket path was /dev/null/d.sock and no daemon ran
export KACHE_SEED_NEW_TARGETS=0          # a stateless runner has no donor target; measure the cache itself
export KACHE_BUILD_SCRIPT_IMAGE=sha256:$(printf 'prim-ci-kache-spike' | sha256sum | cut -d' ' -f1)  # stand-in for the runner image digest
cat >/w/kache-remote.toml <<'T'
[cache.remote]
type = "filesystem"
path = "/w/remote"
T
mkdir -p /w/remote
: >/w/kache-local.toml                    # local-only config: no remote
export KACHE_CONFIG=/w/kache-remote.toml

kstats() { # TAG SRC
  kache stats --full --last-build --root "$2" >"$OUT/$1-stats.txt" 2>&1
  kache stats --full --last-build --root "$2" --format json >"$OUT/$1-stats.json" 2>&1
  kache stats >"$OUT/$1-stats-summary.txt" 2>&1
  {
    echo "== $1 stats-summary"; cat "$OUT/$1-stats-summary.txt"
  } >>"$OUT/stats-all.txt"
}
kdaemon_stop() { kache daemon stop >>"$OUT/daemon.log" 2>&1; }
cache_size() { du -sh "$KACHE_CACHE_DIR" 2>/dev/null | tee -a "$OUT/sizes.txt"; }
cp_events() { cp "$KACHE_CACHE_DIR/events.jsonl" "$OUT/events-$1.jsonl" 2>/dev/null; }

if [ "$MODE" = samepath ]; then
  # Same checkout path, fresh target dir, warm cache: what a runner with a stable checkout path sees.
  export KACHE_CACHE_DIR=/w/kc KACHE_CONFIG=/w/kache-local.toml RUSTC_WRAPPER=/w/bin/kache
  build $S1 /w/t/b B
  kdaemon_stop; kstats B $S1; cache_size
  # Which built files carry the checkout path (these become checkout-bound cache entries)?
  grep -rlaF "$S1" /w/t/b/debug/deps /w/t/b/debug/build 2>/dev/null | sed "s#^/w/t/b/##" | sort >"$OUT/files-with-checkout-path.txt"
  wc -l <"$OUT/files-with-checkout-path.txt" | tee -a "$RES"
  for f in $(grep -v '\.\(d\|rmeta\|rlib\)$' "$OUT/files-with-checkout-path.txt" | head -3); do
    echo "== $f"; strings -a "/w/t/b/$f" | grep -F "$S1" | sort | uniq -c | sort -rn | head -8
  done >"$OUT/checkout-path-strings.txt" 2>&1
  rm -rf /w/t/b
  # H0: nothing touched (same mtimes), fresh target dir.
  build $S1 /w/t/h H0; kdaemon_stop; kstats H0 $S1; rm -rf /w/t/h
  # H1: same path, fresh mtimes on every file (a new `git checkout` into the same directory), default settings.
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +
  build $S1 /w/t/h H1; kdaemon_stop; kstats H1 $S1; rm -rf /w/t/h
  # H2: same, with the checkout-mtime relaxation.
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +
  KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 build $S1 /w/t/h H2; kdaemon_stop; kstats H2 $S1
  cp /w/kc/events.jsonl "$OUT/events.jsonl"
  run_tests $S1 /w/t/h GH
  exit 0
fi

if [ "$MODE" = v2 ]; then
  export KACHE_CACHE_DIR=/w/kc RUSTC_WRAPPER=/w/bin/kache KACHE_CONFIG=/w/kache-remote.toml
  kache daemon start >"$OUT/daemon-start.log" 2>&1; kache daemon status >>"$OUT/daemon-start.log" 2>&1
  build $S1 /w/t/b B
  step B-daemon-flush "daemon stop (flushes uploads)" -- kache daemon stop
  kstats B $S1; cp_events B
  echo "B local cache: $(du -sh /w/kc | cut -f1) remote: $(du -sh /w/remote | cut -f1)" | tee -a "$OUT/sizes.txt"
  step B-sync-push-all "kache sync --push outside a project (every local entry)" -- bash -c "cd /tmp && kache sync --push"
  echo "after push-all remote: $(du -sh /w/remote | cut -f1), files $(find /w/remote -type f | wc -l)" | tee -a "$OUT/sizes.txt"
  grep -rlaF "$S1" /w/t/b/debug/deps /w/t/b/debug/build 2>/dev/null | sed "s#^/w/t/b/##" | sort >"$OUT/files-with-checkout-path.txt"
  wc -l <"$OUT/files-with-checkout-path.txt" | tee -a "$RES"
  rm -rf /w/t/b
  export KACHE_CONFIG=/w/kache-local.toml
  # C: new path, fresh mtimes, fresh target, warm local cache, remote off.
  fresh_copy() { rm -rf "$1"; mkdir -p "$1"; (cd $S1 && tar cf - --exclude=./target .) | (cd "$1" && tar xmf -); }
  fresh_copy /w/s2; build /w/s2 /w/t/c C; kdaemon_stop; kstats C /w/s2; cp_events C; rm -rf /w/t/c
  # H0: same path, same mtimes, fresh target.
  build $S1 /w/t/h H0; kdaemon_stop; kstats H0 $S1; cp_events H0; rm -rf /w/t/h
  # H1: same path, every file touched (a new checkout into the same directory).
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +
  build $S1 /w/t/h H1; kdaemon_stop; kstats H1 $S1; cp_events H1; rm -rf /w/t/h
  # H2: same, with the checkout-mtime relaxation.
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +
  KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 build $S1 /w/t/h H2; kdaemon_stop; kstats H2 $S1; cp_events H2
  run_tests $S1 /w/t/h GH; kdaemon_stop; rm -rf /w/t/h
  # F: empty local cache, only the remote. Same path (F1) then a new path (F2).
  export KACHE_CONFIG=/w/kache-remote.toml KACHE_CACHE_DIR=/w/kc-f
  step F1-sync-pull "kache sync --pull" -- bash -c "cd $S1 && kache sync --pull"
  echo "F1 local after pull: $(du -sh /w/kc-f | cut -f1)" | tee -a "$OUT/sizes.txt"
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +
  KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 build $S1 /w/t/f F1; kdaemon_stop; kstats F1 $S1; cp_events F1; rm -rf /w/t/f
  export KACHE_CACHE_DIR=/w/kc-f2
  fresh_copy /w/s3
  step F2-sync-pull "kache sync --pull" -- bash -c "cd /w/s3 && kache sync --pull"
  build /w/s3 /w/t/f F2; kdaemon_stop; kstats F2 /w/s3; cp_events F2
  echo "F2 local after build: $(du -sh /w/kc-f2 | cut -f1)" | tee -a "$OUT/sizes.txt"
  exit 0
fi

if [ "$MODE" = micro ]; then
  # Only the opus cmake build script (audiopus_sys): which conditions let its run be replayed?
  export KACHE_CACHE_DIR=/w/kc RUSTC_WRAPPER=/w/bin/kache KACHE_CONFIG=/w/kache-local.toml
  kache daemon start >"$OUT/daemon-start.log" 2>&1
  fresh_copy() { rm -rf "$1"; mkdir -p "$1"; (cd $S1 && tar cf - --exclude=./target .) | (cd "$1" && tar xmf -); }
  touch_all() { find "$1" -type f -not -path '*/.git/*' -exec touch {} +; }
  one() { # TAG SRC TARGET [ENV=VAL...]
    local tag=$1 src=$2 tgt=$3; shift 3
    rm -rf "$tgt"
    ( cd "$src" && env "$@" CARGO_TARGET_DIR=$tgt bash -c 'cargo build --locked -p audiopus_sys' ) >"$OUT/$tag.log" 2>&1
    local t0=$(now)
    python3 -I - "$tag" "$tgt" <<'P' | tee -a "$RES"
import json,sys
ev=[json.loads(l) for l in open('/w/krun/events.jsonl') if l.startswith('{')]
ev=[e for e in ev if e.get('crate_name')=='build_script_run' and e.get('package')=='audiopus_sys']
e=ev[-1]
print(sys.argv[1], e['result'], e['elapsed_ms'], e.get('miss_reason') or '', sep='\t')
P
  }
  one T1-cold $S1 /w/t/m
  one T2-same-everything $S1 /w/t/m
  touch_all $S1; one T3-touched-default $S1 /w/t/m
  one T3b-again-no-touch $S1 /w/t/m
  one T3c-other-target-dir $S1 /w/t/m9
  touch_all $S1; one T4-touched-omit-store $S1 /w/t/m KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1
  touch_all $S1; one T5-touched-omit-hit $S1 /w/t/m KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1
  touch_all $S1; one T5b-touched-omit-other-target $S1 /w/t/m9 KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1
  fresh_copy /w/s2; one T6-newpath-omit-same-target /w/s2 /w/t/m KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1
  one T7-newpath-omit-other-target /w/s2 /w/t/m2 KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1
  one T8-hermetic-store $S1 /w/t/m KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 KACHE_BUILD_SCRIPT_HERMETIC=1
  fresh_copy /w/s3; one T9-hermetic-newpath-othertarget /w/s3 /w/t/m3 KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 KACHE_BUILD_SCRIPT_HERMETIC=1
  kache explain build_script_run >"$OUT/explain-build-script-run.txt" 2>&1
  exit 0
fi

if [ "$MODE" = micro2 ]; then
  # As micro, but the relaxation is set before the daemon starts (the daemon, not cargo's env, may decide the key).
  export KACHE_CACHE_DIR=/w/kc RUSTC_WRAPPER=/w/bin/kache KACHE_CONFIG=/w/kache-local.toml KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=${OMIT:-1} KACHE_BUILD_SCRIPT_HERMETIC=${HERMETIC:-0}
  kache daemon start >"$OUT/daemon-start.log" 2>&1
  fresh_copy() { rm -rf "$1"; mkdir -p "$1"; (cd $S1 && tar cf - --exclude=./target .) | (cd "$1" && tar xmf -); }
  touch_all() { find "$1" -type f -not -path '*/.git/*' -exec touch {} +; }
  one() { local tag=$1 src=$2 tgt=$3; shift 3; rm -rf "$tgt"
    ( cd "$src" && env "$@" CARGO_TARGET_DIR=$tgt bash -c 'cargo build --locked -p audiopus_sys' ) >"$OUT/$tag.log" 2>&1
    python3 -I - "$tag" <<'P' | tee -a "$RES"
import json,sys
ev=[json.loads(l) for l in open('/w/krun/events.jsonl') if l.startswith('{')]
ev=[e for e in ev if e.get('crate_name')=='build_script_run' and e.get('package')=='audiopus_sys']
e=ev[-1]
print(sys.argv[1], e['result'], e['elapsed_ms'], e.get('miss_reason') or '', sep='\t')
P
  }
  one U1-cold $S1 /w/t/m
  touch_all $S1; one U2-touched-same-target $S1 /w/t/m
  touch_all $S1; one U3-touched-other-target $S1 /w/t/m9
  fresh_copy /w/s2; one U4-newpath-same-target /w/s2 /w/t/m
  one U5-newpath-other-target /w/s2 /w/t/m2
  exit 0
fi

if [ "$MODE" = micro4 ]; then
  # Trace the build-script run key for a same-path build before and after touching every file.
  export KACHE_CACHE_DIR=/w/kc RUSTC_WRAPPER=/w/bin/kache KACHE_CONFIG=/w/kache-local.toml KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 KACHE_LOG=trace
  kache daemon start >"$OUT/daemon-start.log" 2>&1
  for n in 1 2 3; do
    [ $n = 2 ] && find $S1 -type f -not -path '*/.git/*' -exec touch {} +
    rm -rf /w/t/m
    (cd $S1 && CARGO_TARGET_DIR=/w/t/m cargo build --locked -p audiopus_sys) >"$OUT/trace$n.log" 2>&1
    grep -a -i -E "build.?script|rerun|mtime|checkout|key" "$OUT/trace$n.log" | grep -a -i audiopus | head -60 >"$OUT/trace$n.keylines"
  done
  cp /w/krun/daemon.log "$OUT/daemon-trace.log" 2>/dev/null
  kache explain build_script_run >"$OUT/explain.txt" 2>&1
  exit 0
fi

if [ "$MODE" = ci ]; then
  # Steady state of a runner: one fixed checkout path and target dir, fresh files each run.
  export KACHE_CACHE_DIR=/w/kc RUSTC_WRAPPER=/w/bin/kache KACHE_CONFIG=/w/kache-local.toml KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1
  kache daemon start >"$OUT/daemon-start.log" 2>&1
  build $S1 /w/t/ci R1cold; kdaemon_stop; cp_events R1
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +; rm -rf /w/t/ci
  build $S1 /w/t/ci R2; kdaemon_stop; cp_events R2
  find $S1 -type f -not -path '*/.git/*' -exec touch {} +; rm -rf /w/t/ci
  build $S1 /w/t/ci R3; kdaemon_stop; cp_events R3
  run_tests $S1 /w/t/ci GR3; kdaemon_stop
  exit 0
fi

# B: cold cache, remote configured so the daemon uploads as it builds.
export KACHE_CACHE_DIR=/w/kc
export RUSTC_WRAPPER=/w/bin/kache
kache doctor >"$OUT/doctor-before.txt" 2>&1
build $S1 /w/t/b B
step B-daemon-flush "daemon stop (flushes uploads)" -- kache daemon stop
kstats B $S1
echo "B local cache: $(cache_size)  remote: $(du -sh /w/remote | cut -f1)" | tee -a "$OUT/sizes.txt"
step B-sync-push "kache sync --push in workspace" -- bash -c "cd $S1 && kache sync --push"
echo "after sync push remote: $(du -sh /w/remote | cut -f1)" | tee -a "$OUT/sizes.txt"
du -sh /w/t/b | tee "$OUT/B-target-size.txt"
rm -rf /w/t/b

fresh_copy() { # DEST : copy without preserving timestamps, no target dir
  rm -rf "$1"; mkdir -p "$1"
  (cd $S1 && tar cf - --exclude=./target .) | (cd "$1" && tar xmf -)   # -m: new mtimes
}

# C: new path, fresh mtimes, fresh target dir, warm local cache (remote off).
export KACHE_CONFIG=/w/kache-local.toml
fresh_copy /w/s2
build /w/s2 /w/t/c C
kdaemon_stop; kstats C /w/s2
# C2: the same with the checkout-mtime key relaxation (build scripts' declared inputs keyed by content only).
fresh_copy /w/s4
KACHE_BUILD_SCRIPT_OMIT_CHECKOUT_MTIME=1 build /w/s4 /w/t/c2 C2
kdaemon_stop; kstats C2 /w/s4
rm -rf /w/t/c2 /w/s4

# G (kache side): the real test suite on C's tree.
run_tests /w/s2 /w/t/c GC
kdaemon_stop

# D: edit a leaf file in the prim binary crate.
printf '\n#[allow(dead_code)]\nconst KACHE_SPIKE: u32 = 1;\n' >>/w/s2/crates/prim/src/main.rs
build /w/s2 /w/t/c D
kdaemon_stop; kstats D /w/s2
# E: edit the deep crate.
printf '\n#[allow(dead_code)]\npub const KACHE_SPIKE: u32 = 1;\n' >>/w/s2/crates/room-core/src/lib.rs
build /w/s2 /w/t/c E
kdaemon_stop; kstats E /w/s2
rm -rf /w/t/c /w/s2

# F: empty local cache, only the shared-filesystem remote.
export KACHE_CONFIG=/w/kache-remote.toml
export KACHE_CACHE_DIR=/w/kc-f
fresh_copy /w/s3
step F-sync-pull "kache sync --pull (remote -> empty local)" -- bash -c "cd /w/s3 && kache sync --pull"
echo "F local after pull: $(cache_size)" | tee -a "$OUT/sizes.txt"
build /w/s3 /w/t/f F
kdaemon_stop; kstats F /w/s3
echo "F local after build: $(cache_size)" | tee -a "$OUT/sizes.txt"
# F2: repeat with no explicit pull (on-demand remote restores through the daemon only).
export KACHE_CACHE_DIR=/w/kc-f2
rm -rf /w/t/f; fresh_copy /w/s5
build /w/s5 /w/t/f2 F2
kdaemon_stop; kstats F2 /w/s5
echo "F2 local after build: $(cache_size)" | tee -a "$OUT/sizes.txt"
# G on the remote-only tree too.
run_tests /w/s5 /w/t/f2 GF
kdaemon_stop
kache doctor >"$OUT/doctor-after.txt" 2>&1
cp_events final
echo "== kache.toml / env" >"$OUT/config-used.txt"; cat /w/kache-remote.toml >>"$OUT/config-used.txt"
env | grep -E '^(KACHE|CARGO|RUSTC)' | sed 's/^KACHE_BUILD_SCRIPT_IMAGE=.*/KACHE_BUILD_SCRIPT_IMAGE=sha256:<fixed>/' >>"$OUT/config-used.txt"
