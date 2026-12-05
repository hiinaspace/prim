#!/bin/bash
# Runs INSIDE the sandbox of tools/test-update.py: start the installed AppImage once with `prim play`
# the way a person would, let it do whatever it does about updates, and record what ran.
#   env: APP (the AppImage), ARGS (extra prim play args, default none), OUT
# The AppImage runs extract-and-run (no FUSE in the sandbox). The real start is headless with the client's
# own menu test as the "did it start" signal; the supervisor's own status reports the version that runs.
set -u
OUT=${OUT:-$HOME/out}
mkdir -p "$OUT"
export APPIMAGE_EXTRACT_AND_RUN=1
sock() { echo "$XDG_RUNTIME_DIR/prim/profiles/u/room.sock"; }
rm -f "$OUT/menu-u.json" "$OUT/status.json"
RUN=${RUN:-$APP}   # RUN: another entry point (the extracted tree) so that a given APPIMAGE is honoured
if [[ -n ${RACE:-} ]]; then
    # two windows (profiles u and v) of one install, started a few seconds apart, sharing HOME and APPIMAGE
    "$RUN" play --headless --profile u -- --menu-test "$OUT/menu-u.json" --menu-keep --no-publish >"$OUT/play.log" 2>&1 &
    PA=$!; sleep 4
    "$RUN" play --headless --profile v -- --menu-test "$OUT/menu-v.json" --menu-keep --no-publish >"$OUT/play-v.log" 2>&1 &
    PB=$!
    for _ in $(seq 1 480); do [[ -s $OUT/menu-v.json && -s $OUT/menu-u.json ]] && break; sleep 0.25; done
    sleep 2
    for d in /proc/[0-9]*; do c=$(tr '\0' ' ' <"$d/cmdline" 2>/dev/null) || continue
        case $c in "prim play "*) kill -TERM ${d#/proc/} 2>/dev/null;; esac; done
    wait $PA $PB 2>/dev/null
    "$APP" --version >"$OUT/version.txt" 2>&1
    sleep 2; echo 0 >"$OUT/leftover"; [[ -s $OUT/menu-u.json ]] && echo started >"$OUT/started"
    exit 0
fi
# shellcheck disable=SC2086
"$RUN" play --headless --profile u ${ARGS:-} -- --menu-test "$OUT/menu-u.json" --menu-keep --no-publish >"$OUT/play.log" 2>&1 &
P=$!
for _ in $(seq 1 600); do [[ -s $OUT/menu-u.json ]] && break; kill -0 $P 2>/dev/null || break; sleep 0.25; done
if [[ -s $OUT/menu-u.json ]]; then
    echo started >"$OUT/started"
    # the exec'd (updated) process keeps the pid; the supervisor reports its own version
    "$APP" ctl --socket "$(sock)" session status >"$OUT/status.json" 2>&1
else
    rm -f "$OUT/started"
fi
# close the window the way a window manager or ^C does: SIGTERM to `prim play` itself (with extract-and-run the
# AppImage runtime process above it does not forward signals; `prim play` renames itself to its own argv)
PP=$P; for d in /proc/[0-9]*; do c=$(tr '\0' ' ' <"$d/cmdline" 2>/dev/null) || continue
    case $c in "prim play "*) PP=${d#/proc/};; esac; done
kill -TERM $PP 2>/dev/null; wait $P 2>/dev/null
echo "play exit $?" >>"$OUT/play.log"
"$APP" --version >"$OUT/version.txt" 2>&1
left() { n=0; : >"$OUT/leftover.txt"; for d in /proc/[0-9]*; do c=$(tr '\0' ' ' <"$d/cmdline" 2>/dev/null) || continue
    case $c in *" session --socket"*|*" room "*|*" voice "*|*"prim session"*) [[ $d != /proc/$$ ]] && { n=$((n+1)); echo "$c" >>"$OUT/leftover.txt"; };; esac; done; }
for _ in $(seq 1 40); do left; [[ $n == 0 ]] && break; sleep 0.25; done
echo "$n" >"$OUT/leftover"
