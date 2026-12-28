# Headless check of the voice panel's off/ready messages and which controls it offers, driven with a
# stub session: godot --headless --path client --script tools/test-voice-menu.gd
# (from a bundle with the native extension staged). Ported from the old room-menu toggles: the same
# cases, now read from the voice panel's own Controls (the dump), through its real sync path.
extends SceneTree

class Stub extends Node:
	var real
	var phase := "in_room"
	var starting_kind := ""
	var solo := false
	var lifecycle := "open"
	var attached := true
	var error := ""
	var invite := ""
	var me := "me"
	var members := {}
	var names := {}
	var voice := {}
	var age := 0
	var calls := []
	func voice_age_ms() -> int: return age
	func short(k) -> String: return str(k)
	func display_name() -> String: return ""
	func call_session(op: String, arg: String, extra, cb: Callable) -> void:
		calls.append(op + ":" + arg)
	func _apply_session(d) -> void: pass

var bad := 0
func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok: bad += 1

func line(panel, id: String) -> PackedStringArray:
	for l in panel.dump():
		if l.begins_with(id + "|"):
			return l.split("|")
	return PackedStringArray()

func enabled(panel, id: String) -> bool:
	var p := line(panel, id)
	return p.size() > 2 and p[2] == "1"

func _init() -> void:
	if not ClassDB.class_exists("PrimMenu"):
		check(false, "the native extension provides PrimMenu")
		quit(1)
		return
	var S = load("res://net/room_session.gd")
	var P = load("res://ui/voice_panel.gd")
	var real = S.new()
	var st = Stub.new()
	st.real = real
	root.add_child(st)
	var panel = P.new()
	root.add_child(panel)
	panel.setup(st)
	var R := {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": "", "audio_open": true, "audio_error": "", "phase": "ready"}
	var say = func(v: Dictionary, age := 0):
		st.voice = v
		st.age = age
		panel._sync()
		panel._apply()
	var notice = func(): return line(panel, "notice.voice")[4]
	# running with devices open: controls live, no message
	say.call(R.duplicate())
	check(notice.call() == "" and enabled(panel, "voice.mic") and enabled(panel, "voice.deaf"), "devices open: no message, controls enabled")
	# the device is gone mid-session: the reason shows, deafen is off, a muted mic stays offered (muting is always possible)
	var v := R.duplicate()
	v["audio_open"] = false
	v["audio_error"] = "the device is no longer available"
	v["phase"] = "device_error"
	say.call(v)
	check(notice.call().contains("the device is no longer available"), "device lost: the notice says why: " + notice.call())
	check(not enabled(panel, "voice.deaf"), "device lost: deafen disabled")
	# a live microphone whose device is gone: mute stays enabled
	v["mic"] = true
	say.call(v)
	check(enabled(panel, "voice.mic") and not enabled(panel, "voice.deaf"), "device lost, microphone on: mute stays enabled, deafen disabled")
	# just started: devices still opening
	v = R.duplicate()
	v["audio_open"] = false
	v["phase"] = "starting"
	say.call(v)
	check(notice.call().begins_with("Opening audio devices") and not enabled(panel, "voice.deaf"), "just started: " + notice.call())
	# device back: message gone, controls enabled again
	say.call(R.duplicate())
	check(notice.call() == "" and enabled(panel, "voice.mic") and enabled(panel, "voice.deaf"), "device back: message gone, controls enabled")
	# failed
	v = {"running": false, "wanted": true, "mic": false, "deaf": false, "state": "failed", "detail": "no usable audio output (speakers): opening the output stream", "phase": "off"}
	say.call(v)
	check(notice.call().contains("no usable audio output (speakers)"), "voice failed: the notice says why: " + notice.call())
	check(not enabled(panel, "voice.mic") and not enabled(panel, "voice.deaf"), "voice failed: nothing runs, nothing to mute")
	# busy
	say.call({"running": false, "wanted": true, "state": "busy", "detail": "", "phase": "busy"})
	check(notice.call() != "" and not enabled(panel, "voice.deaf"), "voice busy: " + notice.call())
	# restarting
	say.call({"running": false, "wanted": true, "state": "restarting", "detail": "lost its lease; restarting", "phase": "restarting"})
	check(notice.call().contains("restarting") and not enabled(panel, "voice.deaf"), "restarting: " + notice.call())
	# not wanted
	say.call({"running": false, "wanted": false, "state": "off", "detail": "", "phase": "off"})
	check(notice.call() != "" and not enabled(panel, "voice.mic"), "voice not wanted: " + notice.call())
	# nothing reported yet (a failed status reply drops what the session last said)
	real.voice = R.duplicate()
	real._apply_session({"ok": false})
	st.voice = real.voice
	panel._sync()
	panel._apply()
	check(real.voice.is_empty() and notice.call() != "" and enabled(panel, "voice.mic"), "no answer: unavailable notice, mute still offered: " + notice.call())
	# a snapshot that is too old reads as unavailable and never shows a live microphone as off
	v = R.duplicate()
	v["mic"] = true
	say.call(v, 3000)
	check(notice.call().contains("not answering") and enabled(panel, "voice.mic") and not enabled(panel, "voice.deaf"), "a session that stopped answering: " + notice.call())
	check(line(panel, "voice.mic")[3] == "unknown", "stale: the microphone is not claimed off: " + line(panel, "voice.mic")[3])
	# ordering: an older reply arriving after a newer one is ignored (the session's rule)
	real.voice = {}
	real._calls = {1: [real._apply_session, 5], 2: [real._apply_session, 3]}
	real._on_session_reply(1, {"ok": true, "voice": {"running": true, "mic": true, "audio_open": true}})
	real._on_session_reply(2, {"ok": true, "voice": {"running": true, "mic": false, "audio_open": true}})
	check(real.voice.get("mic", false) == true, "a late older reply does not overwrite a newer one")
	quit(1 if bad > 0 else 0)
