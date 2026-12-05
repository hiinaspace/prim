# Headless check of the desktop game menu shell (client/ui/room_menu.gd): Esc, centering,
# opacity, what is on screen when it is closed, and what the menu does to the mouse and the keys.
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
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func display_name() -> String: return ""
	func call_session(_op: String, _arg: String, _extra, _cb: Callable) -> void: pass
	func _apply_session(_d) -> void: pass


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
	check(menu.is_in_group("menu_open"), "open: the 'menu_open' group is set (movement reads it)")
	check(Input.mouse_mode == Input.MOUSE_MODE_VISIBLE, "open: the mouse is visible and free")
	menu._input(_esc())
	await process_frame
	check(not menu.open and not menu.menu_visible() and not menu.is_in_group("menu_open"), "Esc closes it again")
	vis = _visible_controls(menu)
	check(vis == ["HudHolder", "Hint"] or vis == ["Hint", "HudHolder"], "closed again: nothing else visible: %s" % [vis])
	menu._input(_esc())
	await process_frame
	await process_frame

	# Open: one window, centered, opaque, on the Room page.
	var lines: PackedStringArray = menu.voice_panel.dump()
	check(lines[0].begins_with("panel|") and lines[0].contains("|room|"), "opens on the Room page: " + lines[0])
	check(lines[0].ends_with("|bg=1.00"), "the dump says the background alpha is 1: " + lines[0])
	var sb: StyleBoxFlat = menu.voice_panel.get_node("Back").get_theme_stylebox("panel")
	check(sb.bg_color.a == 1.0, "and the stylebox it draws really has alpha 1")
	var r: Rect2 = menu.window_rect()
	var vp := Vector2(root.size)
	check(r.size.x > 100 and absf((r.position.x + r.size.x / 2.0) - vp.x / 2.0) <= 1.0 and absf((r.position.y + r.size.y / 2.0) - vp.y / 2.0) <= 1.0,
		"the window is centered: rect %s in viewport %s" % [r, vp])
	check(menu.voice_panel.dump() == menu.voice_panel.menu.expected_dump(), "the window's Controls equal the tree (Room page)")
	check(menu.name_edit != null and menu.host_button != null, "the Room page's controls are reachable by their old names")
	# one window: the Voice and Volumes pages are tabs of it, no second popup
	var tabs := []
	for id in menu.voice_panel._controls:
		if id.begins_with("tab."):
			tabs.append(id)
	check(tabs.size() == 3, "pages are tabs of one window: %s" % [tabs])
	var windows := 0
	for c in menu.get_children():
		if c is Control and c.is_visible_in_tree() and c.name not in ["Shade", "HudHolder", "Hint"]:
			windows += 1
	check(windows == 1, "exactly one window while open (%d)" % windows)
	menu.voice_panel.activate("tab.own")
	await process_frame
	await process_frame
	check(menu.voice_panel.dump()[0].contains("|own|"), "the Your voice page is a tab of the same window")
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

	# A client with no room has nothing else to look at: the menu opens once, by itself.
	s.changed.emit()
	check(menu.open, "no room yet: the menu opens by itself, once")
	menu.set_open(false)
	s.changed.emit()
	check(not menu.open, "and does not reopen after being closed")

	quit(1 if bad > 0 else 0)
