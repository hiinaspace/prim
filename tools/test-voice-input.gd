# The Esc menu through REAL input events, not direct calls: the Esc key reaches the menu through the
# input system, a mouse click lands on the tab, on a select's Next arrow and on a slider's bar (the
# bar's own hit-test), and each ends in the request the session would get.
# Events go through SubViewport.push_input, the path the engine uses for real ones.
#   godot --headless --audio-driver Dummy --path client --script tools/test-voice-input.gd
# Red check: break the Esc binding in room_menu.gd, the arrow's signal or the bar's hit-test in
# voice_panel.gd; this fails (tools/test-voice-input-red.sh does so on a copy).
extends SceneTree

var bad := 0
var view: SubViewport  # the headless root window is 64x64, so the menu lives in a real-sized viewport
func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok: bad += 1


class _Session extends Node:
	signal changed
	var voice := {}
	var members := {}
	var names := {}
	var me := ""
	var phase := "in_room"
	var error := ""
	var attached := true
	var lifecycle := "open"
	var invite := ""
	var starting_kind := ""
	var solo := false
	var socket := ""
	var ops: Array = []
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func display_name() -> String: return ""
	func call_session(op: String, arg: String, extra, cb: Callable) -> void:
		ops.append([op, arg, extra])
		cb.call({"ok": true})
	func _apply_session(_d) -> void: pass
	func asked(op: String) -> Array:
		return ops.filter(func(o): return o[0] == op)


func _key(code: Key, pressed: bool) -> InputEventKey:
	var e := InputEventKey.new()
	e.physical_keycode = code
	e.keycode = code
	e.pressed = pressed
	return e


func _click(p: Vector2) -> void:
	var mm := InputEventMouseMotion.new()
	mm.position = p
	mm.global_position = p
	view.push_input(mm)
	await process_frame
	for down in [true, false]:
		var e := InputEventMouseButton.new()
		e.button_index = MOUSE_BUTTON_LEFT
		e.pressed = down
		e.position = p
		e.global_position = p
		e.button_mask = MOUSE_BUTTON_MASK_LEFT if down else 0
		view.push_input(e)
		await process_frame
	await process_frame


func _initialize() -> void:
	if not ClassDB.class_exists("PrimMenu"):
		check(false, "the native extension provides PrimMenu")
		quit(1)
		return
	view = SubViewport.new()
	view.size = Vector2i(1280, 720)
	view.gui_embed_subwindows = true
	root.add_child(view)
	var s := _Session.new()
	s.voice = {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": "", "pid": 7, "starts": 1,
		"audio_open": true, "audio_error": "", "phase": "ready",
		"audio": {"inputs": [{"id": "i1", "name": "Mic 1", "default": true}], "outputs": [{"id": "o1", "name": "Speakers 1", "default": true}, {"id": "o2", "name": "Speakers 2", "default": false}],
			"input": {"selected": null, "active": "Mic 1"}, "output": {"selected": null, "active": "Speakers 1"}, "voice_cdb": 0, "people": {}, "notice": ""}}
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	menu.settings_path = OS.get_temp_dir().path_join("prim-vi-%d-menu.json" % OS.get_process_id())
	view.add_child(menu)
	menu.setup(s, null)
	await process_frame
	await process_frame
	check(not menu.open, "the menu starts closed")

	# Esc, as the viewport's input path delivers it.
	view.push_input(_key(KEY_ESCAPE, true))
	await process_frame
	await process_frame
	check(menu.open and menu.voice_panel.visible, "the Esc key opens the menu")

	var vp = menu.voice_panel
	check(vp.dump()[0].contains("|quick|"), "Esc opens the Quick Menu: " + vp.dump()[0])
	# Its Settings tile, by a click: the Main Menu, on Settings > Voice.
	var st: Control = vp._controls.get("quick.settings")
	check(st != null, "the Quick Menu has a Settings tile")
	if st != null:
		await _click(st.get_global_rect().get_center())
	await process_frame
	await process_frame
	check(vp.dump()[0].contains("|own|"), "a click on Settings opens the Main Menu on Voice: " + vp.dump()[0])
	# The Voice section, by a click on its button.
	var tab: Control = vp._controls.get("tab.own")
	check(tab != null, "the tab button exists")
	if tab != null:
		await _click(tab.get_global_rect().get_center())
	await process_frame
	var sel: Control = vp._controls.get("voice.output")
	check(sel != null and sel.is_visible_in_tree(), "a click on the tab shows the Voice page")
	# Next on the speakers select.
	if sel != null:
		await _click(sel.get_node("Next").get_global_rect().get_center())
	await process_frame
	var picks := s.asked("voice_output")
	check(picks.size() == 1 and picks[0][1] == "o1", "a click on Next asks the session for the first speakers: %s" % [picks])

	# The Volumes tab and a click in the voice slider's bar, three quarters along.
	var vt: Control = vp._controls.get("tab.volumes")
	if vt != null:
		await _click(vt.get_global_rect().get_center())
	await process_frame
	var vs: Control = vp._controls.get("volume.voice")
	check(vs != null and vs.is_visible_in_tree(), "the Volumes page shows the voice slider")
	if vs != null:
		var bar: ProgressBar = vs.get_node("Bar")
		var r := bar.get_global_rect()
		await _click(Vector2(r.position.x + r.size.x * 0.75, r.position.y + r.size.y * 0.5))
		await process_frame
		var gains := s.asked("voice_gain")
		var cdb: int = int(gains[-1][2][0]) if gains.size() > 0 else -9999
		check(gains.size() > 0 and cdb > 280 and cdb < 320, "a click in the bar sets about 150 (300 cdb): asked %s" % [gains])
		check(bar.value > 130.0 and bar.value < 170.0, "and the bar shows it: %s" % bar.value)

	# Esc again.
	view.push_input(_key(KEY_ESCAPE, true))
	await process_frame
	check(not menu.open and not menu.voice_panel.visible, "the Esc key closes it again")
	DirAccess.remove_absolute(menu.settings_path)
	print("RESULT %s" % ("PASS" if bad == 0 else "FAIL (%d)" % bad))
	quit(1 if bad > 0 else 0)
