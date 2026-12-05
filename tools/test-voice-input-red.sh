#!/usr/bin/env bash
# Red check for tools/test-voice-input.gd: each mutant of the UI (on a copy of the client tree)
# must make it FAIL. usage: tools/test-voice-input-red.sh GODOT CLIENT_DIR
set -u
G=$1; C=$2; T=$(cd "$(dirname "$0")" && pwd)
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
run() {  # name sed-file sed-expr
  rm -rf "$W/c"; cp -r "$C" "$W/c"
  sed -i "$3" "$W/c/ui/$2"
  cp "$T/test-voice-input.gd" "$W/c/"
  out=$(cd "$W" && timeout 120 "$G" --headless --audio-driver Dummy --path c --script test-voice-input.gd 2>&1 | grep -E "^FAIL|RESULT")
  echo "mutant $1: $(echo "$out" | tail -1)"
  echo "$out" | grep "^FAIL" | head -3
}
run "esc binding broken" room_menu.gd 's/ev.physical_keycode == KEY_ESCAPE/ev.physical_keycode == KEY_F24/'
run "bar hit-test broken" voice_panel.gd 's/var f := clampf(e.position.x \/ maxf(bar.size.x, 1.0), 0.0, 1.0)/var f := 0.0/'
run "next arrow unwired" voice_panel.gd 's/nxt.pressed.connect(func(): _step_option(id, 1))/nxt.pressed.connect(func(): pass)/'
