# Drives the REAL voice panel (ui/voice_panel.gd, bound to prim-view) against a REAL `prim session` so a person's click on the microphone or
# deafen toggle can be exercised end to end: godot --headless --audio-driver Dummy --path client --script <this> -- <dir>
# (from a bundle with the native extension staged; PRIM_SOCKET names the session's room socket).
#
# <dir> is the conversation with tools/test-voice-desktop-audio.py: it writes <dir>/cmd as JSON
# {"id": n, "op": "mic"|"deaf"|"snapshot", "on": bool}; this script performs it and writes
# <dir>/res.<n>.json with what the menu shows afterwards. A click on a disabled toggle is not
# performed (a person cannot press it) and is reported as blocked. No stub: the toggles' own
# handlers call the real session, and the menu state is what the real session answered.
extends SceneTree

var sess
var menu
var dir := ""
var pending := {}
var settle := 0.0
var volume_signals: Array = []  # what the panel handed the host: [kind, id, percent], in order

func _init() -> void:
	var args := OS.get_cmdline_user_args()
	dir = args[0] if args.size() > 0 else ""
	var S = load("res://net/room_session.gd")
	var M = load("res://ui/voice_panel.gd")
	sess = S.new()
	root.add_child(sess)
	var client := PrimClient.new() # a node: it must be in the tree to receive replies
	client.name = "PrimClient"
	root.add_child(client)
	sess.setup(client, OS.get_environment("PRIM_SOCKET"), "tester")
	menu = M.new()
	root.add_child(menu)
	menu.setup(sess, null, OS.get_environment("PRIM_SOCKET"))
	menu.volume_changed.connect(func(kind, id, pct): volume_signals.append([kind, id, pct]))
	# The popup is closed, as when a person only clicks the toggles in passing: no meter is held
	# open by it (the meter's own lease has its own checks in test-voice-meter.py). The Controls
	# of a closed panel are only refreshed on demand, below.
	menu.visible = false

func _line(id: String) -> PackedStringArray:
	menu._apply()
	for l in menu.dump():
		if l.begins_with(id + "|"):
			return l.split("|")
	return PackedStringArray()

func _on(id: String) -> bool: return _line(id).size() > 3 and _line(id)[3] == "on"
func _off(id: String) -> bool: return _line(id).size() > 2 and _line(id)[2] != "1"

## What the panel's own Controls show, in the shape the driver (test-voice-desktop-audio.py) reads.
func _snapshot(id: int, blocked: bool) -> Dictionary:
	if menu == null:
		return {"id": id, "blocked": false, "dump": []}
	var notice := _line("notice.voice")
	var text := notice[4] if notice.size() > 4 else ""
	return {
		"id": id, "blocked": blocked,
		"mic_pressed": _on("voice.mic"), "deaf_pressed": _on("voice.deaf"),
		"mic_disabled": _off("voice.mic"), "deaf_disabled": _off("voice.deaf"),
		"label_visible": text != "", "label": text,
		"dump": menu.dump(),
		"controls": _controls_info(),
		"monitor": menu.menu.monitor(), "hud_monitor": menu.menu.hud_monitor(),
		"volume_signals": volume_signals, "settings": JSON.parse_string(menu.menu.settings_json()),
		"voice": sess.voice,
		"session_ready": sess.session_ready, "session_error": sess._session_error, "phase": sess.phase, "error": sess.error,
	}

## What the audio controls draw, read from the Controls themselves: sliders (bar value, range,
## marks), selects (the selected id, the line, the tooltip) and the hint toggle.
func _controls_info() -> Dictionary:
	var out := {}
	if menu == null:
		return out
	for id in menu._controls:
		var c: Control = menu._controls[id]
		var role: String = menu._roles.get(id, "")
		if role == "slider":
			var bar: ProgressBar = c.get_node("Bar")
			out[id] = {"value": bar.value, "min": bar.min_value, "max": bar.max_value, "marks": c.get_meta("marks", []).size(), "enabled": not c.get_node("Inc").disabled}
		elif role == "select":
			out[id] = {"selected": c.get_meta("selected", ""), "text": c.get_node("Text").text, "tooltip": c.tooltip_text, "options": c.get_meta("options", []), "enabled": not c.get_node("Next").disabled}
		elif id == "volume.hint":
			out[id] = {"on": c.button_pressed, "text": c.text, "enabled": not c.disabled}
	return out

## A person's press on the toggle `id`, wanting it `on`: nothing to do when it already shows that
## (the old check button did not emit then either); a disabled toggle is not pressed (blocked).
func _press(id: String, on: bool) -> bool:
	if _off(id):
		return true
	if _on(id) != on:
		menu.activate(id)
	return false

func _process(dt: float) -> bool:
	if dir == "":
		return false
	if not pending.is_empty():
		settle -= dt
		if settle <= 0.0:
			var f := FileAccess.open("%s/res.%d.json" % [dir, pending["id"]], FileAccess.WRITE)
			f.store_string(JSON.stringify(_snapshot(pending["id"], pending["blocked"])))
			f.close()
			pending = {}
		return false
	var path := dir + "/cmd"
	if not FileAccess.file_exists(path):
		return false
	var c = JSON.parse_string(FileAccess.get_file_as_string(path))
	DirAccess.remove_absolute(path)
	if typeof(c) != TYPE_DICTIONARY:
		return false
	var blocked := false
	match str(c.get("op", "")):
		"quit":
			quit(0)
			return false
		"mic":
			blocked = _press("voice.mic", bool(c.get("on", false)))
		"mic_rapid":
			# Unmute and mute again before any reply: two clicks in one frame.
			blocked = _off("voice.mic")
			if not blocked:
				menu.activate("voice.mic")
				menu.activate("voice.mic")
		"deaf_rapid":
			blocked = _off("voice.deaf")
			if not blocked:
				menu.activate("voice.deaf")
				menu.activate("voice.deaf")
		"deaf":
			blocked = _press("voice.deaf", bool(c.get("on", false)))
		"free":
			# The panel is freed while the process lives (a client closing its menu).
			menu.get_parent().remove_child(menu)
			menu.free()
			menu = null
		"show":
			# Open or close the popup, as a person would: the meter is held only while it is open.
			menu.visible = bool(c.get("on", false))
		"choose":
			# A select, as a click on its stepper ends up: the option by id (a disabled one is blocked).
			blocked = _off(str(c.get("node", "")))
			menu.choose(str(c.get("node", "")), str(c.get("option", "")))
		"slider":
			blocked = _off(str(c.get("node", "")))
			menu.set_slider(str(c.get("node", "")), float(c.get("value", 0.0)))
		"press":
			# Any control by node id, as a click: a disabled one answers in the notice instead.
			blocked = _off(str(c.get("node", "")))
			menu.activate(str(c.get("node", "")))
	pending = {"id": int(c.get("id", 0)), "blocked": blocked}
	# Let the session's reply and a couple of status polls reach the menu.
	settle = 0.1 if str(c.get("op", "")) in ["snapshot", "press", "show"] else 1.2
	return false
