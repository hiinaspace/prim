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
	func voice_ready() -> bool:
		real.voice = voice
		return real.voice_ready()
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
	var R := {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": "", "audio_open": true, "audio_error": ""}
	# running with devices open: controls live, no message
	st.voice = R.duplicate()
	menu.refresh()
	check(not menu.voice_label.visible and not menu.mic_button.disabled and not menu.deafen_button.disabled, "devices open: no message, controls enabled")
	# running but the device is gone (unplugged mid-session): same process, reason shown, controls disabled
	st.voice = R.duplicate()
	st.voice["audio_open"] = false
	st.voice["audio_error"] = "the device is no longer available"
	menu.refresh()
	check(menu.voice_label.visible and menu.voice_label.text == "Voice off: the device is no longer available", "device lost: label says why: " + menu.voice_label.text)
	check(menu.mic_button.disabled and menu.deafen_button.disabled, "device lost: mic and deafen disabled")
	# a live microphone whose device is gone: the mute toggle stays enabled (muting is always possible), deafen is off
	st.voice = R.duplicate()
	st.voice["mic"] = true
	st.voice["audio_open"] = false
	st.voice["audio_error"] = "the device is no longer available"
	menu.refresh()
	check(not menu.mic_button.disabled and menu.deafen_button.disabled, "device lost, microphone on: mute stays enabled, deafen disabled")
	# running, nothing reported yet (the process just started)
	st.voice = R.duplicate()
	st.voice["audio_open"] = false
	menu.refresh()
	check(menu.voice_label.text == "Voice off: opening the audio devices" and menu.mic_button.disabled and menu.deafen_button.disabled, "just started: " + menu.voice_label.text)
	# device back: message gone, controls enabled again
	st.voice = R.duplicate()
	menu.refresh()
	check(not menu.voice_label.visible and not menu.mic_button.disabled and not menu.deafen_button.disabled, "device back: message gone, controls enabled")
	# failed: reason shown, controls disabled
	st.voice = {"running": false, "wanted": true, "mic": false, "deaf": false, "state": "failed", "detail": "no usable audio output (speakers): opening the output stream"}
	menu.refresh()
	check(menu.voice_label.visible and menu.voice_label.text == "Voice off: no usable audio output (speakers): opening the output stream", "voice failed: label says why: " + menu.voice_label.text)
	check(menu.mic_button.disabled and menu.deafen_button.disabled, "voice failed: mic and deafen disabled")
	# busy
	st.voice = {"running": false, "wanted": true, "state": "busy", "detail": ""}
	menu.refresh()
	check(menu.voice_label.text == "Voice off: another program holds the voice lease" and menu.mic_button.disabled and menu.deafen_button.disabled, "voice busy: " + menu.voice_label.text)
	# off but wanted (about to start): controls disabled, and it says so
	st.voice = {"running": false, "wanted": true, "state": "off", "detail": ""}
	menu.refresh()
	check(menu.voice_label.visible and menu.mic_button.disabled and menu.deafen_button.disabled, "off, wanted: disabled, label: " + menu.voice_label.text)
	# restarting, wanted
	st.voice = {"running": false, "wanted": true, "state": "restarting", "detail": "lost its lease; restarting"}
	menu.refresh()
	check(menu.voice_label.visible and menu.mic_button.disabled and menu.deafen_button.disabled, "restarting, wanted: disabled, label: " + menu.voice_label.text)
	# not wanted
	st.voice = {"running": false, "wanted": false, "state": "off", "detail": ""}
	menu.refresh()
	check(menu.voice_label.text == "Voice off: not running" and menu.mic_button.disabled and menu.deafen_button.disabled, "voice not wanted: " + menu.voice_label.text)
	# a failed status reply: the real session drops what it last said about voice
	real.voice = R.duplicate()
	real._apply_session({"ok": false})
	st.voice = real.voice
	menu.refresh()
	check(real.voice.is_empty() and menu.mic_button.disabled and menu.deafen_button.disabled and menu.voice_label.visible, "failed status reply: stale voice dropped, controls disabled")
	# freshness: a snapshot older than the menu allows reads as unavailable, with the reason, and keeps a
	# live microphone's mute available
	real.voice = R.duplicate()
	real.voice["mic"] = true
	real._voice_at = Time.get_ticks_msec() - 3000
	real._expire_voice(Time.get_ticks_msec())
	st.voice = real.voice
	menu.refresh()
	check(not real.voice.get("audio_open", true) and str(real.voice.get("audio_error", "")) != "" and menu.voice_label.visible, "a session that stopped answering: unavailable with a reason: " + menu.voice_label.text)
	check(not menu.mic_button.disabled and menu.deafen_button.disabled and menu.mic_button.button_pressed, "stale snapshot: mute stays available, mic not shown as off")
	# ordering: an older reply arriving after a newer one is ignored
	real.voice = {}
	real._calls = {1: [real._apply_session, 5], 2: [real._apply_session, 3]}
	real._on_session_reply(1, {"ok": true, "voice": {"running": true, "mic": true, "audio_open": true}})
	real._on_session_reply(2, {"ok": true, "voice": {"running": true, "mic": false, "audio_open": true}})
	check(real.voice.get("mic", false) == true, "a late older reply does not overwrite a newer one")
	quit(1 if bad > 0 else 0)
