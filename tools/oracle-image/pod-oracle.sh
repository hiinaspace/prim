#!/bin/sh
# runs inside the prim-oracle pod: stage the bundle's client, then the oracle. usage: pod-oracle.sh NAME [harness args...]
set -u
name=$1; shift
cd /w
t0=$(date +%s)
echo "pod: nproc=$(nproc) CC_JOB_CPU=${CC_JOB_CPU:-} node=$(cat /etc/hostname) $(date -u +%T)"
mkdir -p client/bin/linux out
cp target/debug/libprim_native.so client/bin/linux/
if [ ! -f client/.godot/extension_list.cfg ]; then
  # the engine can crash at exit after a good import (prim-try only checks that extension_list.cfg exists)
  "$PRIM_GODOT" --headless --path client --import >out/import.log 2>&1; echo "import rc=$?"
  [ -f client/.godot/extension_list.cfg ] || { echo "import produced no extension_list.cfg"; exit 90; }
fi
t1=$(date +%s); echo "pod: staged in $((t1-t0)) s"
export VSEAT_WLR_RENDERER=${VSEAT_WLR_RENDERER:-pixman} VSEAT_SLOW=${VSEAT_SLOW:-3}
export PRIM_BIN=/w/target/debug/prim
python3 tools/test-voice-seats.py --product --bundle /w --offline --out /w/out/$name "$@"
rc=$?
echo "pod: oracle rc=$rc, wall $(( $(date +%s) - t1 )) s after staging"
exit $rc
