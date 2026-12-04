# Drives the REAL room menu against a REAL `prim session` so a person's click on the microphone or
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

func _init() -> void:
	var args := OS.get_cmdline_user_args()
	dir = args[0] if args.size() > 0 else ""
	var S = load("res://net/room_session.gd")
	var M = load("res://ui/room_menu.gd")
	sess = S.new()
	root.add_child(sess)
	var client := PrimClient.new() # a node: it must be in the tree to receive replies
	client.name = "PrimClient"
	root.add_child(client)
	sess.setup(client, OS.get_environment("PRIM_SOCKET"), "tester")
	menu = M.new()
	root.add_child(menu)
	menu.setup(sess)

func _snapshot(id: int, blocked: bool) -> Dictionary:
	return {
		"id": id, "blocked": blocked,
		"mic_pressed": menu.mic_button.button_pressed, "deaf_pressed": menu.deafen_button.button_pressed,
		"mic_disabled": menu.mic_button.disabled, "deaf_disabled": menu.deafen_button.disabled,
		"label_visible": menu.voice_label.visible, "label": menu.voice_label.text,
		"voice": sess.voice,
		"session_ready": sess.session_ready, "session_error": sess._session_error, "phase": sess.phase, "error": sess.error,
	}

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
			blocked = menu.mic_button.disabled
			if not blocked:
				menu.mic_button.button_pressed = bool(c.get("on", false)) # emits toggled, as a click does
		"mic_rapid":
			# Unmute and mute again before any reply: two clicks in one frame.
			blocked = menu.mic_button.disabled
			if not blocked:
				menu.mic_button.button_pressed = true
				menu.mic_button.button_pressed = false
		"deaf_rapid":
			blocked = menu.deafen_button.disabled
			if not blocked:
				menu.deafen_button.button_pressed = true
				menu.deafen_button.button_pressed = false
		"deaf":
			blocked = menu.deafen_button.disabled
			if not blocked:
				menu.deafen_button.button_pressed = bool(c.get("on", false))
	pending = {"id": int(c.get("id", 0)), "blocked": blocked}
	# Let the session's reply and a couple of status polls reach the menu.
	settle = 1.2
	return false
