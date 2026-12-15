#!/usr/bin/env bash
# One-command live hot-reload procgen workbench for Prim's fractured-rock theater.
# Starts the Python procgen sidecar, builds the initial glb if needed, opens Godot 4.7,
# and cleans up the sidecar when you close the window.
#
# Interactive workbench:
#   ./worlds/grown-theater/view-workbench.sh [--port 8765] [--high]
#
# Headless offscreen stills (private headless sway, no window on desktop):
#   ./worlds/grown-theater/view-workbench.sh --stills /tmp/wb-stills [--high]
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
out_dir="$root/worlds/grown-theater/workbench_out"
world="$out_dir/theater_workbench.glb"
port=8765
stills_dir=""
quality="fast"

while (( $# )); do
    case $1 in
        --port) shift; port=$1 ;;
        --out) shift; out_dir=$1; world="$out_dir/theater_workbench.glb" ;;
        --stills) shift; stills_dir=$1 ;;
        --high) quality="high" ;;
        --help|-h) sed -n '2,10p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *) echo "Unknown arg: $1" >&2; exit 2 ;;
    esac
    shift
done

godot=${PRIM_GODOT:-}
if [[ -z $godot || ! -x $godot ]]; then
    godot=""
    for c in \
        "$root/.local/godot/bin/godot" \
        "$HOME/code/prim-gw/.local/godot/bin/godot" \
        "$HOME"/.cache/prim-try/roots/godot-*/bin/godot \
        "$(command -v godot || true)"; do
        if [[ -n $c && -x $c ]]; then godot=$c; break; fi
    done
fi
[[ -n $godot ]] || { echo "view-workbench: no Godot binary found (set PRIM_GODOT)" >&2; exit 1; }

if [[ ! -d "$root/client/.godot" ]]; then
    "$godot" --headless --path "$root/client" --import >/dev/null 2>&1 || true
fi

if [[ ! -f "$world" ]]; then
    echo "Building initial theater workbench world (quality=$quality)..."
    uv run "$root/worlds/grown-theater/workbench_gen.py" --out "$out_dir" --quality "$quality"
fi

if [[ -z $stills_dir ]]; then
    # Start local Python hot-reload sidecar for interactive session; kill cleanly on exit
    sidecar_pid=""
    cleanup_ui() {
        if [[ -n $sidecar_pid ]]; then kill "$sidecar_pid" 2>/dev/null || true; fi
    }
    trap cleanup_ui EXIT
    uv run "$root/worlds/grown-theater/workbench_sidecar.py" --port "$port" --out "$out_dir" >"$out_dir/sidecar.log" 2>&1 &
    sidecar_pid=$!
    for _ in $(seq 1 60); do
        if curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1; then break; fi
        sleep 0.1
    done
    "$godot" --audio-driver Dummy --xr-mode off --resolution 1600x900 --path "$root/client" \
        res://world/theater_workbench.tscn -- --world "$world" --sidecar "http://127.0.0.1:$port"
    exit 0
fi

# Offscreen stills capture inside private headless sway (never touches desktop)
mkdir -p "$stills_dir"
printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$stills_dir/CACHEDIR.TAG"
rt=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/wb-sway.XXXXXX")
chmod 700 "$rt"
sway_pid=""
cleanup() {
    if [[ -n $sway_pid ]]; then kill "$sway_pid" 2>/dev/null || true; fi
    rm -rf "$rt"
}
trap cleanup EXIT

printf 'default_border none\nfocus_follows_mouse no\n' > "$rt/cfg"
env -u WAYLAND_DISPLAY -u DISPLAY -u SWAYSOCK \
    XDG_RUNTIME_DIR="$rt" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=gles2 WLR_HEADLESS_OUTPUTS=1 \
    sway -c "$rt/cfg" >"$stills_dir/sway.log" 2>&1 &
sway_pid=$!

sock=""
for _ in $(seq 1 80); do
    for s in "$rt"/wayland-[0-9]*; do
        if [[ -S $s ]]; then sock=$(basename "$s"); break 2; fi
    done
    sleep 0.05
done
[[ -n $sock ]] || { echo "view-workbench: headless sway did not create socket" >&2; exit 2; }

env -u DISPLAY -u SWAYSOCK \
    XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY="$sock" \
    timeout 180 "$godot" --display-driver wayland --audio-driver Dummy --xr-mode off --resolution 1280x720 \
    --path "$root/client" res://world/theater_workbench.tscn -- --world "$world" --stills "$stills_dir" \
    >"$stills_dir/godot.log" 2>&1

grep -q 'rc=0' "$stills_dir/stills.done"
