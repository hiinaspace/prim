#!/bin/bash
# Runs INSIDE the sandbox of tools/test-package.py. CASE picks the scenario:
#   pair   two profiles (headless): a cold start, a room made through the menu's own button, a second
#          person joining, two verify windows, then window closing and killing (session lifecycle)
#   menu   windowed: the Esc menu from the exported pack and from the source tree, dumped to JSON
# Everything goes through `prim play` as an installed copy is started; only `prim ctl` (a separate
# tool) is used to invite and join. The driver reads $OUT.
set -u
P=${PRIM_INSTALL:-/opt/prim}/prim
OUT=${OUT:-$HOME/out}
mkdir -p "$OUT"
sock() { echo "$XDG_RUNTIME_DIR/prim/profiles/$1/room.sock"; }
ctl() { local n=$1; shift; "$P" ctl --socket "$(sock "$n")" "$@"; }
log() { echo "$*" | tee -a "$OUT/steps.txt"; }
# processes (by command line) that belong to the supervisor, room daemon or voice
leftovers() { local n=0 c; for d in /proc/[0-9]*; do c=$(tr '\0' ' ' <"$d/cmdline" 2>/dev/null) || continue
    case $c in *"prim session"*|*"prim room"*|*"prim voice"*|*" session --socket"*|*" room "*|*" voice "*) [[ $d != /proc/$$ ]] && n=$((n+1));; esac; done; echo $n; }
waitfor() { local secs=$1; shift; for _ in $(seq 1 $((secs*4))); do "$@" >/dev/null 2>&1 && return 0; sleep 0.25; done; return 1; }
open_room() { ctl "$1" status --json 2>/dev/null | grep -q '"lifecycle": *"open"'; }
session_up() { ctl "$1" session status >/dev/null 2>&1; }
session_down() { ! session_up "$1"; }
voice_audio() { ctl "$1" session status 2>/dev/null | tr -d ' \n' | grep -q '"running":true.*"audio_open":true'; }
have_json() { [[ -s $1 ]]; }
if [[ ${WINDOWED:-0} == 1 ]]; then
    Xvfb :77 -screen 0 1280x720x24 -nolisten tcp >"$OUT/xvfb.log" 2>&1 &
    XVFB=$!
    export DISPLAY=:77
    sleep 2
    HEAD=()
else
    HEAD=(--headless)
fi
echo "== prim --version: $("$P" --version 2>&1)"
echo "== host check and help"; "$P" play --help 2>&1 | head -2

case ${CASE:-pair} in
pair)
    # the shipped engine is a release build: OS.is_debug_build() is false and a test/fault switch in the environment is
    # ignored (client/avatar/test_hook.gd). The script prints one line the driver checks.
    cat >"$OUT/hooks.gd" <<'GD'
extends SceneTree
func _init():
	var th = load("res://avatar/test_hook.gd")
	print("HOOKS engine_debug=", OS.is_debug_build(), " native_debug=", th.native_debug(), " fault=[", th.get_hook("PRIM_FAULT"), "] raw=[", OS.get_environment("PRIM_FAULT"), "]")
	quit()
GD
    log "$(PRIM_FAULT=nomove /opt/prim/engine/prim-engine --headless --xr-mode off --main-pack /opt/prim/client/prim.pck -s "$OUT/hooks.gd" 2>&1 | grep '^HOOKS ' | head -1)"
    # voice stays ON, against ALSA's null device (silence in, nothing out): no real microphone or speaker is opened
    printf 'pcm.!default { type null }\nctl.!default { type hw card 0 }\n' >"$HOME/.asoundrc"
    # a: cold start, no session. The menu opens by itself; its own "Host a room" button makes the room.
    "$P" play --profile a "${HEAD[@]}" --no-update -- --ensure-session --menu-test "$OUT/menu-a.json" --menu-host --menu-keep --no-publish >"$OUT/win-a1.log" 2>&1 &
    A1=$!
    waitfor 60 have_json "$OUT/menu-a.json" || { log "FAIL a: the menu test wrote nothing"; tail -5 "$OUT/win-a1.log"; exit 3; }
    waitfor 20 open_room a || { log "FAIL a: no open room after the menu's Host button"; exit 3; }
    log "a hosted through the menu"
    tok=$(ctl a invite)
    case $tok in prim1*) ;; *) log "FAIL no invite: $tok"; exit 3;; esac
    "$P" play --profile b "${HEAD[@]}" --no-update -- --ensure-session --menu-test "$OUT/menu-b.json" --menu-keep --no-publish >"$OUT/win-b1.log" 2>&1 &
    B1=$!
    waitfor 60 have_json "$OUT/menu-b.json" || { log "FAIL b: the menu test wrote nothing"; exit 3; }
    ctl b session join "$tok" >"$OUT/join.txt" 2>&1 || { log "FAIL join"; cat "$OUT/join.txt"; exit 3; }
    waitfor 40 open_room b || { log "FAIL b has no open room"; exit 3; }
    log "both profiles are in the room"
    # the running version, from the processes themselves
    waitfor 30 voice_audio a && log "a: voice running with an open audio device (null)" || log "FAIL a: voice has no open audio device"
    ctl a session status > "$OUT/session-status-a.json" 2>&1
    # second windows of the same profiles: the verify oracles, as prim-try --pair --check
    pids=()
    for n in a b; do
        extra=(); [[ $n == a ]] && extra=(--walk 60)
        env PRIM_NAME="sandbox-$n" PRIM_SPAWN_X=$([[ $n == a ]] && echo -0.9 || echo 0.9) \
            "$P" play --profile $n "${HEAD[@]}" --no-update -- --verify --hold 6 --report "$OUT/$n.json" "${extra[@]}" >"$OUT/$n.log" 2>&1 &
        pids+=($!)
    done
    wait "${pids[@]}"
    session_up a && session_up b && log "sessions survived the closing of the second windows" || log "FAIL a verify window took its session down"
    # close window a1 (SIGTERM: what the window manager's close or a terminal ^C does): last window of a
    kill -TERM $A1; wait $A1 2>/dev/null
    waitfor 15 session_down a && log "a: last window closed, session gone" || log "FAIL a: session still up after its last window closed"
    # kill -9 the engine of b1 (a crash): the wrapper must still clean up
    E=$(for d in /proc/[0-9]*; do [[ $(awk '/^PPid:/{print $2}' $d/status 2>/dev/null) == $B1 ]] && basename $d; done | head -1)
    log "killing engine pid ${E:-none} of window b1 (prim play $B1)"
    [[ -n ${E:-} ]] && kill -KILL $E
    wait $B1 2>/dev/null; log "b1 prim play exited: $?"
    waitfor 15 session_down b && log "b: engine killed, session gone" || log "FAIL b: session still up after the engine was killed"
    sleep 1
    log "leftover supervisor/room/voice processes: $(leftovers)"
    ;;
menu)
    SRC=/opt/src-client
    mkdir -p "$XDG_RUNTIME_DIR/prim/profiles/s" "$HOME/.local/state/prim/profiles/s/state"; chmod 700 "$XDG_RUNTIME_DIR/prim/profiles/s"
    "$P" play --profile m --no-update -- --ensure-session --menu-test "$OUT/menu-pack.json" --menu-host --screenshot "$OUT/pack.png" >"$OUT/menu-pack.log" 2>&1
    log "pack run exit $?"
    sleep 2
    log "leftover after pack run: $(leftovers)"
    if [[ -d $SRC ]]; then
        env PRIM_BIN="$P" PRIM_SOCKET="$XDG_RUNTIME_DIR/prim/profiles/s/room.sock" XDG_STATE_HOME="$HOME/.local/state/prim/profiles/s/state" \
            PRIM_AUDIO_SETTINGS="$HOME/.local/state/prim/profiles/s/audio.json" PRIM_NAME="sandbox-m" PRIM_CLOSE_KEEPS_SESSION=1 \
            /opt/prim/engine/prim-engine --path "$SRC" -- --desktop --ensure-session --menu-test "$OUT/menu-src.json" --menu-host >"$OUT/menu-src.log" 2>&1
        log "source run exit $?"
        "$P" ctl --socket "$XDG_RUNTIME_DIR/prim/profiles/s/room.sock" session quit >/dev/null 2>&1
    fi
    ;;
esac
[[ -n ${XVFB:-} ]] && kill "$XVFB" 2>/dev/null
echo "== done"
