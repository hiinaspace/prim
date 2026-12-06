#!/usr/bin/env bash
# Standalone Godot 4.7 viewer & headless stills runner for Prim's fractured-rock wall swatches.
# Launches in <1s locally with NO daemon, room session, or mpv requirement.
#
# Interactive window:
#   ./worlds/grown-theater/view-swatches.sh [--world /path/to/rock_swatches.glb]
#
# Headless offscreen stills capture (private headless sway, no popup window on desktop):
#   ./worlds/grown-theater/view-swatches.sh --stills /tmp/swatch-stills [--world /path/to/rock_swatches.glb]
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
world="$root/worlds/grown-theater/swatches/rock_swatches.glb"
stills_dir=""
extra_args=()

while (( $# )); do
    case $1 in
        --world) shift; world=$1 ;;
        --stills) shift; stills_dir=$1 ;;
        --help|-h) sed -n '2,10p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *) extra_args+=("$1") ;;
    esac
    shift
done

# 1. Locate Godot 4.7 engine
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
[[ -n $godot ]] || { echo "view-swatches: no Godot binary found (set PRIM_GODOT)" >&2; exit 1; }

# 2. Configure Mesa Vulkan ICD on non-NixOS (matches tools/run-client)
if ! grep -qs '^ID=nixos' /etc/os-release 2>/dev/null; then
    for m in "${PRIM_MESA:-}" "$root/.local/mesa" "$HOME/code/prim-gw/.local/mesa" "$HOME"/.cache/prim-try/roots/mesa-*; do
        icd="$m/share/vulkan/icd.d/radeon_icd.x86_64.json"
        if [[ -n $m && -f $icd ]]; then
            export VK_DRIVER_FILES=$icd
            export VK_LOADER_LAYERS_DISABLE='~implicit~'
            break
        fi
    done
fi

# Ensure class cache exists once (fast headless import)
if [[ ! -d "$root/client/.godot" ]]; then
    "$godot" --headless --path "$root/client" --import >/dev/null 2>&1 || true
fi

if [[ -z $stills_dir ]]; then
    exec "$godot" --audio-driver Dummy --xr-mode off --path "$root/client" res://world/swatch_viewer.tscn -- --world "$world" "${extra_args[@]}"
fi

# Offscreen stills capture inside a private headless sway compositor (never touches user's Wayland desktop)
mkdir -p "$stills_dir"
printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$stills_dir/CACHEDIR.TAG"
rt=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/swatch-sway.XXXXXX")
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
[[ -n $sock ]] || { echo "view-swatches: headless sway did not create socket" >&2; exit 2; }

env -u DISPLAY -u SWAYSOCK \
    XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY="$sock" \
    VK_DRIVER_FILES="${VK_DRIVER_FILES:-}" VK_LOADER_LAYERS_DISABLE="${VK_LOADER_LAYERS_DISABLE:-}" \
    timeout 180 "$godot" --display-driver wayland --audio-driver Dummy --xr-mode off --resolution 1280x720 \
    --path "$root/client" res://world/swatch_viewer.tscn -- --world "$world" --stills "$stills_dir" "${extra_args[@]}" \
    >"$stills_dir/godot.log" 2>&1

grep -q 'rc=0' "$stills_dir/stills.done"
