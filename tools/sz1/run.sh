#!/usr/bin/env bash
# SZ1: release size of prim and libprim_native.so under one profile variant. Run inside a cc-job pod (source in /w).
#   bash tools/sz1/run.sh MODE   (v0 thin fat cgu1 fatcgu1 fatcgu1abort fatcgu1abort_s)
set -uo pipefail
MODE=$1
export HOME=/w/home; mkdir -p $HOME /w/out
export CARGO_TARGET_DIR=/w/t/$MODE CARGO_INCREMENTAL=0 CMAKE_POLICY_VERSION_MINIMUM=3.5 LIBOPUS_STATIC=1
case $MODE in
  v0) ;;
  fft) ;;  # run on branch claude/sz1-fft: the v0 profile, plus the prim-viseme tests
  v0nobloat) ;;
  thin) export CARGO_PROFILE_RELEASE_LTO=thin ;;
  fat) export CARGO_PROFILE_RELEASE_LTO=fat ;;
  cgu1) export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 ;;
  fatcgu1) export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 ;;
  fatcgu1abort) export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_PANIC=abort ;;
  fatcgu1abort_s) export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_PANIC=abort CARGO_PROFILE_RELEASE_OPT_LEVEL=s ;;
  *) echo bad mode; exit 2 ;;
esac
env | grep CARGO_PROFILE || true
rustc -V; cargo -V; which strip zstd xz || true
cargo fetch --locked 2>&1 | tail -1
S=$(date +%s)
cargo build --release --locked -p prim -p prim_native 2>&1 | tail -5
if [ "$MODE" = fft ]; then cargo test --release --locked -p prim-viseme 2>&1 | tail -40 | tee /w/out/viseme-tests.txt; fi
echo "BUILD_SECONDS $MODE $(( $(date +%s) - S ))"
R=$CARGO_TARGET_DIR/release
O=/w/out/$MODE; mkdir -p $O
for f in prim libprim_native.so; do
  [ -f $R/$f ] || { echo "missing $f"; continue; }
  cp $R/$f $O/$f.unstripped
  strip --strip-debug -o $O/$f.sd $R/$f
  strip --strip-unneeded -o $O/$f.su $R/$f
  strip --strip-all -o $O/$f.sa $R/$f
  for v in unstripped sd su sa; do
    printf '%s %s %s bytes=%s zstd19=%s\n' $MODE $f $v $(stat -c %s $O/$f.$v) $(zstd -19 -q -c $O/$f.$v 2>/dev/null | wc -c)
  done | tee -a /w/out/sizes-$MODE.txt
  readelf -SW $R/$f | awk '/^ *\[ *[0-9]+\]/ {print}' > $O/$f.sections.txt
done
# keep only the stripped copy for fetch (unstripped of v0 is needed for local per-crate analysis)
if [ "$MODE" != v0 ]; then rm -f $O/*.unstripped $O/*.sd $O/*.sa; fi
if [ "$MODE" = v0 ] || [ "$MODE" = fft ]; then
  cargo install cargo-bloat --locked 2>&1 | tail -2
  export PATH=$CARGO_HOME/bin:$HOME/.cargo/bin:$PATH
  cargo bloat --release -p prim --crates -n 60 > /w/out/bloat-prim-crates.txt 2>&1
  cargo bloat --release -p prim_native --crates -n 60 > /w/out/bloat-native-crates.txt 2>&1
  cargo bloat --release -p prim --filter rustfft -n 25 > /w/out/bloat-prim-rustfft-fns.txt 2>&1
  cargo tree -p prim -e normal -i ring > /w/out/tree-ring.txt 2>&1
  cargo tree -p prim -e normal -i aws-lc-rs > /w/out/tree-awslc.txt 2>&1
  cargo tree -p prim_native -e normal -i ring > /w/out/tree-ring-native.txt 2>&1
  cargo tree -p prim_native -e normal -i aws-lc-rs > /w/out/tree-awslc-native.txt 2>&1
  rm -f $O/*.sd $O/*.sa
fi
ls -l /w/out
