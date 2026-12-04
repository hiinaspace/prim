# Headless check of the room menu's voice-off message, driven with a stub session: godot --headless --path client --script tools/test-voice-menu.gd (from a bundle with the native extension staged).
extends SceneTree

class Stub extends Node:
	signal changed
	var real
	var phase := "in_room"
	var me := ""
	var lifecycle := "open"
	var members := {}
	var names := {}
	var invite := ""
	var error := ""
	var starting_kind := ""
	var attached := false
	var voice := {}
	func voice_off_reason() -> String:
		real.voice = voice
		return real.voice_off_reason()
	func display_name() -> String: return "tester"
	func short(k) -> String: return str(k)

var bad := 0
func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok: bad += 1

func _init() -> void:
	var S = load("res://net/room_session.gd")
	var M = load("res://ui/room_menu.gd")
	var real = S.new()
	var st = Stub.new()
	st.real = real
	var menu = M.new()
	root.add_child(menu)
	menu.setup(st)
	# running: controls live, no message
	st.voice = {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": ""}
	menu.refresh()
	check(not menu.voice_label.visible and not menu.mic_button.disabled and not menu.deafen_button.disabled, "voice running: no message, controls enabled")
	# failed: reason shown, controls disabled
	st.voice = {"running": false, "wanted": true, "mic": false, "deaf": false, "state": "failed", "detail": "no usable audio output (speakers): opening the output stream"}
	menu.refresh()
	check(menu.voice_label.visible and menu.voice_label.text == "Voice off: no usable audio output (speakers): opening the output stream", "voice failed: label says why: " + menu.voice_label.text)
	check(menu.mic_button.disabled and menu.deafen_button.disabled, "voice failed: mic and deafen disabled")
	# busy
	st.voice = {"running": false, "wanted": true, "state": "busy", "detail": ""}
	menu.refresh()
	check(menu.voice_label.text == "Voice off: another program holds the voice lease" and menu.mic_button.disabled, "voice busy: " + menu.voice_label.text)
	# starting (off, wanted, no detail): no alarm yet, controls still disabled until it runs
	st.voice = {"running": false, "wanted": true, "state": "off", "detail": ""}
	menu.refresh()
	check(not menu.voice_label.visible, "voice about to start: no message")
	# not wanted
	st.voice = {"running": false, "wanted": false, "state": "off", "detail": ""}
	menu.refresh()
	check(menu.voice_label.text == "Voice off: not running" and menu.mic_button.disabled, "voice not wanted: " + menu.voice_label.text)
	# back up
	st.voice = {"running": true, "wanted": true, "state": "running", "detail": ""}
	menu.refresh()
	check(not menu.voice_label.visible and not menu.mic_button.disabled, "voice back: message gone, controls enabled")
	quit(1 if bad > 0 else 0)
