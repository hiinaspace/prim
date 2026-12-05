#!/bin/bash
# Runs INSIDE the sandbox of tools/test-package.py: two profiles of an installed copy, one room,
# a headless client each. Prints nothing a person needs; the driver reads $OUT/*.json and the logs.
set -u
P=${PRIM_INSTALL:-/opt/prim}/prim
OUT=${OUT:-$HOME/out}
mkdir -p "$OUT"
pe() { # pe NAME cmd... : run cmd as profile NAME (same paths `prim play --profile NAME` uses)
    local n=$1; shift
    env PRIM_SOCKET="$XDG_RUNTIME_DIR/prim/profiles/$n/room.sock" \
        XDG_STATE_HOME="$HOME/.local/state/prim/profiles/$n/state" \
        PRIM_AUDIO_SETTINGS="$HOME/.local/state/prim/profiles/$n/audio.json" \
        PRIM_NAME="sandbox-$n" "$@"
}
sock() { echo "$XDG_RUNTIME_DIR/prim/profiles/$1/room.sock"; }
for n in a b; do mkdir -p "$XDG_RUNTIME_DIR/prim/profiles/$n" "$HOME/.local/state/prim/profiles/$n/state"; chmod 700 "$XDG_RUNTIME_DIR/prim/profiles/$n"; done
waitopen() { for _ in $(seq 1 80); do pe "$1" "$P" ctl --socket "$(sock "$1")" status --json 2>/dev/null | grep -q '"lifecycle": *"open"' && return 0; sleep 0.25; done; return 1; }

echo "== prim --help"; "$P" --help 2>&1 | head -3
for n in a b; do
    pe $n "$P" ctl --socket "$(sock $n)" session ensure >"$OUT/ensure-$n.txt" 2>&1 || { echo "FAIL session ensure $n"; cat "$OUT/ensure-$n.txt"; exit 3; }
    pe $n "$P" ctl --socket "$(sock $n)" session voice off >/dev/null 2>&1
done
pe a "$P" ctl --socket "$(sock a)" session create pair >"$OUT/create.txt" 2>&1 || { echo "FAIL create"; cat "$OUT/create.txt"; exit 3; }
waitopen a || { echo "FAIL a has no open room"; exit 3; }
tok=$(pe a "$P" ctl --socket "$(sock a)" invite)
case $tok in prim1*) ;; *) echo "FAIL no invite: $tok"; exit 3;; esac
pe b "$P" ctl --socket "$(sock b)" session join "$tok" >"$OUT/join.txt" 2>&1 || { echo "FAIL join"; cat "$OUT/join.txt"; exit 3; }
waitopen b || { echo "FAIL b has no open room"; exit 3; }
echo "both profiles are in the room"
head=(--headless)
if [[ ${WINDOWED:-} == 1 ]]; then   # a virtual X display and the software Vulkan driver (lavapipe)
    Xvfb :77 -screen 0 1280x720x24 -nolisten tcp >"$OUT/xvfb.log" 2>&1 &
    XVFB=$!
    export DISPLAY=:77
    sleep 2
    head=()
fi
pids=()
for n in a b; do
    extra=()
    [[ $n == a ]] && extra=(--walk 60)
    [[ ${WINDOWED:-} == 1 ]] && extra+=(--screenshot "$OUT/$n.png")
    env PRIM_SOCKET="$(sock $n)" XDG_STATE_HOME="$HOME/.local/state/prim/profiles/$n/state" PRIM_AUDIO_SETTINGS="$HOME/.local/state/prim/profiles/$n/audio.json" \
        PRIM_NAME="sandbox-$n" PRIM_CLOSE_KEEPS_SESSION=1 PRIM_SPAWN_X=$([[ $n == a ]] && echo -0.9 || echo 0.9) \
        "$P" play "${head[@]}" -- --verify --hold 6 --report "$OUT/$n.json" "${extra[@]}" >"$OUT/$n.log" 2>&1 &
    pids+=($!)
done
wait "${pids[@]}"
[[ -n ${XVFB:-} ]] && kill "$XVFB" 2>/dev/null
for n in a b; do pe $n "$P" ctl --socket "$(sock $n)" status --json >"$OUT/status-$n.json" 2>&1; done
for n in a b; do pe $n "$P" ctl --socket "$(sock $n)" session quit >/dev/null 2>&1; done
echo "== done"
