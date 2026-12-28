# Headless check of the desktop game menu shell (client/ui/room_menu.gd): Esc and Tab open the Quick Menu, a
# tile opens the Main Menu, centering, opacity, what is on screen when it is closed, the first-run Quick Menu
# (once per install), F3, and what the menu does to the mouse and the keys.
#   godot --headless --audio-driver Dummy --path client --script tools/test-room-menu.gd
extends SceneTree

var bad := 0
func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok: bad += 1


class _Session extends Node:
	signal changed
	var voice := {}
	var members := {}
	var names := {}
	var me := ""
	var phase := "choose"
	var error := ""
	var attached := false
	var lifecycle := ""
	var invite := ""
	var starting_kind := ""
	var socket := ""
	var solo := false # the implicit room of one (room_session.gd has it; the panel's room report reads it)
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func display_name() -> String: return ""
	var ops: Array = []
	var replies := {}
	func call_session(op: String, arg: String, _extra, cb: Callable) -> void:
		ops.append([op, arg])
		if replies.has(op):
			cb.call(replies[op])
	func count(op: String) -> int:
		var n := 0
		for o in ops:
			if o[0] == op:
				n += 1
		return n
	func _apply_session(_d) -> void: pass
	func make_invite(_expiry := 0) -> void:
		invite = ""
		ops.append(["make_invite", ""])
		(func(): invite = "prim1testinvite").call_deferred()


class _Rig extends Node3D:
	var camera: Camera3D
	var xr_active := false
	var hand_nodes := {}


func _esc() -> InputEventKey:
	var e := InputEventKey.new()
	e.physical_keycode = KEY_ESCAPE
	e.keycode = KEY_ESCAPE
	e.pressed = true
	return e


func _visible_controls(menu: Node) -> Array:
	var out := []
	var stack := [menu]
	while not stack.is_empty():
		var n: Node = stack.pop_back()
		for c in n.get_children():
			stack.append(c)
			if c is Control and c.is_visible_in_tree():
				out.append(str(c.name))
	return out


func _key(code: Key) -> InputEventKey:
	var e := InputEventKey.new()
	e.physical_keycode = code
	e.keycode = code
	e.pressed = true
	return e


func _initialize() -> void:
	if not ClassDB.class_exists("PrimMenu"):
		check(false, "the native extension provides PrimMenu")
		quit(1)
		return
	root.size = Vector2i(1280, 720)
	var s := _Session.new()
	s.voice = {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": "", "pid": 7, "starts": 1,
		"audio_open": true, "audio_error": "", "phase": "ready"}
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	root.add_child(menu)
	menu.setup(s, null)
	menu.view_override = Vector2(1280, 720) # (a headless window is 64 x 64)
	await process_frame
	await process_frame

	# Closed: nothing of the menu is on screen. Only the one-line hint remains.
	check(not menu.open and not menu.menu_visible(), "the menu starts closed")
	var vis: Array = _visible_controls(menu)
	# (HudHolder is the empty frame the mute hint sits in; the hint itself is hidden until muted speech)
	check(vis == ["HudHolder", "Hint"] or vis == ["Hint", "HudHolder"], "closed: nothing but the Esc hint line and the hint's empty frame: %s" % [vis])
	check(not menu.hud().visible, "closed and quiet: the mute hint itself is not shown")
	check(not menu.voice_panel.visible and not menu.get_node("Shade").visible, "closed: no window, no shade")
	check(not menu.voice_panel.menu.monitor(), "closed: the meter lease is not wanted")

	# Esc opens it, Esc closes it.
	menu._input(_esc())
	await process_frame
	await process_frame
	check(menu.open and menu.menu_visible(), "Esc opens the menu")
	check(menu.voice_panel.dump()[0].contains("|quick|"), "Esc opens the Quick Menu: " + menu.voice_panel.dump()[0])
	check(menu.is_in_group("menu_open"), "open: the 'menu_open' group is set (movement reads it)")
	check(Input.mouse_mode == Input.MOUSE_MODE_VISIBLE, "open: the mouse is visible and free")
	menu._input(_esc())
	await process_frame
	check(not menu.open and not menu.menu_visible() and not menu.is_in_group("menu_open"), "Esc closes it again")
	vis = _visible_controls(menu)
	check(vis == ["HudHolder", "Hint"] or vis == ["Hint", "HudHolder"], "closed again: nothing else visible: %s" % [vis])
	# Tab does the same, twice.
	menu._input(_key(KEY_TAB))
	await process_frame
	check(menu.open and menu.voice_panel.dump()[0].contains("|quick|"), "Tab opens the Quick Menu too")
	var qr: Rect2 = menu.window_rect()
	check(absf((qr.position.x + qr.size.x / 2.0) - 640.0) <= 1.0 and absf((qr.position.y + qr.size.y / 2.0) - 360.0) <= 1.0, "the Quick Menu is centred: %s" % [qr])
	check(menu.voice_panel.dump() == menu.voice_panel.menu.expected_dump(), "the Quick Menu's Controls equal the tree")
	for id in ["quick.join", "quick.host", "voice.mic", "quick.settings"]:
		var c = menu.voice_panel._controls.get(id)
		check(c != null and c.is_visible_in_tree(), "no room yet: the Quick Menu has %s" % id)
	menu._input(_key(KEY_TAB))
	await process_frame
	check(not menu.open and not menu.menu_visible(), "Tab closes it")
	# A page tile opens the Main Menu, bigger, still centred, at one scale with the Quick Menu.
	menu._input(_esc())
	await process_frame
	var qscale: float = menu.voice_panel.ui_scale
	menu.voice_panel.activate("quick.settings")
	await process_frame
	await process_frame
	check(menu.voice_panel.dump()[0].contains("|own|"), "Settings opens the Main Menu on Voice: " + menu.voice_panel.dump()[0])
	var mr: Rect2 = menu.window_rect()
	check(mr.size.x > qr.size.x and mr.size.y > qr.size.y and is_equal_approx(menu.voice_panel.ui_scale, qscale), "the Main Menu is bigger, at the same scale (%s vs %s)" % [mr, qr])
	menu.voice_panel.activate("tab.room")
	await process_frame
	await process_frame

	# Open: one window, centered, opaque, on the Room page.
	var lines: PackedStringArray = menu.voice_panel.dump()
	check(lines[0].begins_with("panel|") and lines[0].contains("|room|"), "the Room tab shows the Room page: " + lines[0])
	check(lines[0].ends_with("|bg=1.00"), "the dump says the background alpha is 1: " + lines[0])
	var sb: StyleBoxFlat = menu.voice_panel.get_node("Back").get_theme_stylebox("panel")
	check(sb.bg_color.a == 1.0, "and the stylebox it draws really has alpha 1")
	var r: Rect2 = menu.window_rect()
	var vp: Vector2 = menu.view_override
	check(r.size.x > 100 and absf((r.position.x + r.size.x / 2.0) - vp.x / 2.0) <= 1.0 and absf((r.position.y + r.size.y / 2.0) - vp.y / 2.0) <= 1.0,
		"the window is centered: rect %s in viewport %s" % [r, vp])
	check(menu.voice_panel.dump() == menu.voice_panel.menu.expected_dump(), "the window's Controls equal the tree (Room page)")
	check(menu.name_edit != null and menu.host_button != null, "the Room page's controls are reachable by their old names")
	# one window: the Voice and Volumes pages are tabs of it, no second popup
	var tabs := []
	for id in menu.voice_panel._controls:
		if id.begins_with("tab."):
			tabs.append(id)
	check(tabs.size() == 2 and "tab.room" in tabs and "tab.settings" in tabs, "pages are tabs of one window (Room, Settings with no avatars/worlds/film here): %s" % [tabs])
	var windows := 0
	for c in menu.get_children():
		if c is Control and c.is_visible_in_tree() and c.name not in ["Shade", "HudHolder", "Hint"]:
			windows += 1
	check(windows == 1, "exactly one window while open (%d)" % windows)
	menu.voice_panel.activate("tab.settings")
	await process_frame
	await process_frame
	check(menu.voice_panel.dump()[0].contains("|own|"), "the Voice section is a tab of the same window")
	check(menu.voice_panel.menu.monitor(), "open on the voice page: the meter lease is wanted (follows visibility)")
	menu.voice_panel.activate("tab.room")
	check(not menu.voice_panel.menu.monitor(), "on the Room page it is not")

	# Esc works while a text field has focus, and lets go of the focus.
	var ne: LineEdit = menu.name_edit
	ne.grab_focus()
	check(root.gui_get_focus_owner() == ne, "the name field has focus")
	menu._input(_esc())
	await process_frame
	check(not menu.open and root.gui_get_focus_owner() == null, "Esc closes with a field focused and drops the focus")

	# Movement and the mouse: the avatar does not move or look while the menu is open.
	var cam := Camera3D.new()
	root.add_child(cam)
	var mover = load("res://desktop_move.gd").new()
	root.add_child(mover)
	mover.setup(cam)
	var rmb := InputEventMouseButton.new()
	rmb.button_index = MOUSE_BUTTON_RIGHT
	rmb.pressed = true
	menu.set_open(true)
	check(mover._menu_open(), "the mover sees the open menu")
	mover._unhandled_input(rmb)
	check(not mover._looking and Input.mouse_mode == Input.MOUSE_MODE_VISIBLE, "open: right-drag does not start a look or capture the mouse")
	menu.set_open(false)
	check(not mover._menu_open(), "closed: the mover is free")
	mover._unhandled_input(rmb)
	check(mover._looking, "closed: right-drag looks as before")
	rmb.pressed = false
	mover._unhandled_input(rmb)

	# The mute hint is drawn with the menu closed and hidden while it is open.
	var T := 30000
	for i in 10:
		T += 100
		menu.voice_panel.advance(JSON.stringify({"now_ms": T, "voice": {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running",
			"pid": 7, "starts": 1, "audio_open": true, "phase": "ready"}, "voice_at_ms": T,
			"level": {"rms_db": -25.0, "peak_db": -19.0}, "level_at_ms": T}))
	await process_frame
	var holder: Control = menu.get_node("HudHolder")
	check(holder.is_visible_in_tree() and menu.hud().visible and menu.hud().is_visible_in_tree(), "closed, muted and talking: the hint is on screen: " + menu.hud().dump_line())
	check(menu.hud().mouse_filter == Control.MOUSE_FILTER_IGNORE, "and it takes no clicks")
	menu.set_open(true)
	check(not menu.hud().is_visible_in_tree(), "open: the hint is not drawn over the menu")
	menu.set_open(false)

	# A client with no room has nothing else to look at: the menu opens once, by itself, on the Room page.
	s.changed.emit()
	check(menu.open, "no room yet: the menu opens by itself, once")
	check(menu.voice_panel.dump()[0].contains("|room|"), "on the Room page: " + menu.voice_panel.dump()[0])
	menu.set_open(false)
	s.changed.emit()
	check(not menu.open, "and does not reopen after being closed")

	# First run, alone in the room you start in: the Quick Menu with Join a friend and Invite a friend, once per install.
	var fdir := "/tmp/menu-first-%d" % OS.get_process_id()
	DirAccess.make_dir_recursive_absolute(fdir)
	DirAccess.remove_absolute(fdir.path_join("menu-seen"))
	for launch in 2:
		var sf0 := _Session.new()
		sf0.voice = s.voice.duplicate()
		sf0.phase = "in_room"
		sf0.lifecycle = "open"
		sf0.solo = true
		sf0.me = "me"
		sf0.members = {"me": {"online": true}}
		root.add_child(sf0)
		var mf = load("res://ui/room_menu.gd").new()
		mf.settings_path = fdir.path_join("prim-menu.json")
		root.add_child(mf)
		mf.setup(sf0, null)
		mf.view_override = Vector2(1280, 720)
		sf0.changed.emit()
		await process_frame
		if launch == 0:
			check(mf.open and mf.voice_panel.dump()[0].contains("|quick|"), "first launch, alone: the Quick Menu opens by itself")
			var j = mf.voice_panel._controls.get("quick.join")
			var inv = mf.voice_panel._controls.get("quick.invite")
			check(j != null and inv != null and j.text == "Join a friend" and inv.text == "Invite a friend", "its two big tiles are Join a friend and Invite a friend")
			check(j != null and inv != null and j.size.y == inv.size.y and j.size.x >= mf.voice_panel._controls["voice.mic"].size.x, "and they are the biggest")
			mf.voice_panel.activate("quick.invite")
			for i in 4:
				await process_frame
			var note = mf.voice_panel._controls.get("notice.action")
			check(sf0.count("make_invite") == 1 and note != null and note.text.begins_with("Invite copied"), "Invite a friend: one press makes an invite and copies it (%s)" % (note.text if note != null else "no notice"))
			mf._input(_esc())
			check(not mf.open, "Esc closes the first-run Quick Menu")
		else:
			check(not mf.open, "second launch of the same install: it stays closed (menu-seen)")
		mf.queue_free()
		sf0.queue_free()
		await process_frame
	DirAccess.remove_absolute(fdir.path_join("menu-seen"))

	# F3: the debug text, saved with the menu's settings (off by default).
	check(not menu.voice_panel.debug_text(), "the debug text is off by default")
	menu._input(_key(KEY_F3))
	check(menu.voice_panel.debug_text(), "F3 turns it on (menu closed)")
	menu._input(_key(KEY_F3))
	check(not menu.voice_panel.debug_text(), "F3 again turns it off")

	# The production input path: F2 (the wave drive) is the avatar's, not the open menu's.
	var rig := _Rig.new()
	var rcam := Camera3D.new()
	rig.add_child(rcam)
	rig.camera = rcam
	root.add_child(rig)
	var lb = load("res://avatar/local_body.gd").new()
	root.add_child(lb)
	lb.rig = rig
	lb.chase = Camera3D.new()
	rig.add_child(lb.chase)
	var f2 := InputEventKey.new()
	f2.keycode = KEY_F2
	f2.physical_keycode = KEY_F2
	f2.pressed = true
	menu.set_open(true)
	Input.parse_input_event(f2)  # dispatched like a real key: _input, then _unhandled_key_input
	await process_frame
	check(lb.drive_name == "", "menu open: F2 does not start the wave drive")
	menu.set_open(false)
	Input.parse_input_event(f2)
	await process_frame
	check(lb.drive_name == "wave", "menu closed: F2 starts it as before")
	lb.stop_drive()

	# Saved settings survive startup: the shell's first call sets only the tab.
	var spath := "/tmp/menu-r2-settings-%d.json" % OS.get_process_id()
	var sf := FileAccess.open(spath, FileAccess.WRITE)
	sf.store_string(JSON.stringify({"mute_hint": false, "voice": 42.0, "media": 37.0}))
	sf.close()
	var s2 := _Session.new()
	s2.voice = s.voice.duplicate()
	root.add_child(s2)
	var m2 = load("res://ui/room_menu.gd").new()
	m2.set("settings_path", spath)  # (a bundle without the property would read the real user settings)
	root.add_child(m2)
	m2.setup(s2, null)
	for i in 6:
		await process_frame
	var saved = JSON.parse_string(m2.voice_panel.menu.settings_json())
	check(typeof(saved) == TYPE_DICTIONARY and absf(float(saved.get("voice", 0)) - 42.0) < 0.01 and absf(float(saved.get("media", 0)) - 37.0) < 0.01 and saved.get("mute_hint", true) == false,
		"saved settings survive the shell's startup tab change: %s" % [saved])
	check(s2.count("monitor_on") == 0, "saved mute_hint=false, muted, menu closed: no hint lease is sent (%d monitor_on)" % s2.count("monitor_on"))
	DirAccess.remove_absolute(spath)
	# control: with the default setting the same state does ask for the hint's lease
	var s3 := _Session.new()
	s3.voice = s.voice.duplicate()
	root.add_child(s3)
	var m3 = load("res://ui/room_menu.gd").new()
	root.add_child(m3)
	m3.setup(s3, null)
	for i in 6:
		await process_frame
	var hud_asks := 0
	for o in s3.ops:
		if o[0] == "monitor_on" and str(o[1]).ends_with("-hud"):
			hud_asks += 1
	check(hud_asks > 0, "control: default settings, muted, menu closed: the hint asks for its lease (%d)" % hud_asks)

	# A client whose Test was refused (another requester's test runs) does not renew that test.
	var s4 := _Session.new()
	s4.voice = s.voice.duplicate()
	s4.replies["test_start"] = {"ok": false, "error": "a loopback test is already running"}
	root.add_child(s4)
	var m4 = load("res://ui/room_menu.gd").new()
	root.add_child(m4)
	m4.setup(s4, null)
	m4.set_open(true, "own")
	await process_frame
	m4.voice_panel.activate("voice.test")
	await process_frame
	check(s4.count("test_start") == 1, "the losing client pressed Test: one test_start sent")
	s4.voice["loopback"] = {"state": "recording", "t": 1.0, "of": 4.0, "reason": "", "refused": ""}
	s4.changed.emit()
	await create_timer(2.5).timeout  # the panel renews about once a second
	check(s4.count("test_renew") == 0, "refused: it never renews the other requester's test (%d test_renew)" % s4.count("test_renew"))
	# control: a start that was accepted is renewed
	var s5 := _Session.new()
	s5.voice = s.voice.duplicate()
	s5.replies["test_start"] = {"ok": true}
	root.add_child(s5)
	var m5 = load("res://ui/room_menu.gd").new()
	root.add_child(m5)
	m5.setup(s5, null)
	m5.set_open(true, "own")
	await process_frame
	m5.voice_panel.activate("voice.test")
	await process_frame
	s5.voice["loopback"] = {"state": "recording", "t": 1.0, "of": 4.0, "reason": "", "refused": ""}
	s5.changed.emit()
	await create_timer(2.5).timeout
	check(s5.count("test_renew") > 0, "control: a test this client started is renewed (%d test_renew)" % s5.count("test_renew"))

	quit(1 if bad > 0 else 0)
