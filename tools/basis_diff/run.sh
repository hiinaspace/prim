#!/usr/bin/env bash
# One command: drive Prim and a Basis checkout with the same recorded input and the same avatar, then join the
# two per-bone dumps into a difference table.
#
#   BASIS_DIFF_HOST=<ssh host> tools/basis_diff/run.sh [--vrm PATH_ON_HOST] [--name NAME] [--out DIR]
#
# Run it from a prim checkout. The host holds (all under $BASIS_DIFF_DIR, default ~/code/basis-diff):
#   unity.sh         wrapper: unity.sh <logname> <unity args>, runs the pinned Unity editor in batch mode on a Basis project
#   primside/client  a prim client tree (a prim-try bundle) whose avatar/ folder receives basis_diff_dump.gd
#   inputs/ out/     poses and results
# The Basis side is a private editor script kept next to the checkout (it uses Basis APIs, so it is not part of this
# repo). The avatar named by --vrm stays on the host and is never copied back: only numbers and bone names are.
# CPU-heavy steps go through `local-job` on the host; they refuse on a busy or battery host, in which case wait.
set -euo pipefail
HOST=${BASIS_DIFF_HOST:?set BASIS_DIFF_HOST to the ssh host that has Unity and the Basis checkout}
DIR=${BASIS_DIFF_DIR:-code/basis-diff}      # relative to the remote home
GODOT=${BASIS_DIFF_GODOT:-godot}
VRM=""; NAME=sample; OUT=basis-diff-out
while [ $# -gt 0 ]; do
  case $1 in --vrm) VRM=$2; shift 2;; --name) NAME=$2; shift 2;; --out) OUT=$2; shift 2;; *) echo "unknown arg $1" >&2; exit 2;; esac
done
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$OUT"
rsync -aq "$here/poses.json" "$HOST:$DIR/inputs/poses.json"
rsync -aq "$here/../../client/avatar/basis_diff_dump.gd" "$HOST:$DIR/primside/client/avatar/basis_diff_dump.gd"
[ -n "$VRM" ] || VRM='$HOME/'"$DIR"/inputs/sample.vrm   # bundled sample for Basis when no --vrm: drop the avatar there first
ssh "$HOST" bash -s -- "$DIR" "$GODOT" "$NAME" "$VRM" <<'EOF'
set -euo pipefail
DIR=$1; GODOT=$2; NAME=$3; VRM=$4
cd "$HOME/$DIR"
mkdir -p out
# Prim side: headless, no XR runtime (an installed runtime would otherwise be picked up and a session attempted)
if [ "$NAME" = sample ]; then unset PRIM_AVATAR; else export PRIM_AVATAR="$VRM"; fi
XR_RUNTIME_JSON=/nonexistent local-job --cpus 2 --mem 4G -- timeout 900 \
  "$GODOT" --headless --xr-mode off --fixed-fps 60 --audio-driver Dummy --path primside/client \
  -s res://avatar/basis_diff_dump.gd -- --poses "$PWD/inputs/poses.json" --out "$PWD/out/$NAME.prim.json" > "out/$NAME.prim.log" 2>&1
# Basis side: private editor script, batch mode
local-job --cpus 8 --mem 24G -- ./unity.sh "$NAME" -executeMethod Basis.Tests.Fitting.PrimDiffRunner.Run \
  -primVrm "$VRM" -primInput "$PWD/inputs/poses.json" -primOut "$PWD/out/$NAME.basis.json" > "out/$NAME.unity.out" 2>&1
EOF
scp -q "$HOST:$DIR/out/$NAME.prim.json" "$HOST:$DIR/out/$NAME.basis.json" "$OUT/"
uv run "$here/basis_diff.py" --prim "$OUT/$NAME.prim.json" --other "$OUT/$NAME.basis.json" --out "$OUT/$NAME.diff"
