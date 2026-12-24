# Headless checks for the VR basics round: the menu in the headset (laser, trigger, B/Y, sliders,
# fields, mute on A/X), the mute icon (desktop and head), the sticks (walk, snap turn about the
# head), the desktop menu's size, the laser-driven keyboard for the menu's text fields, and the slow
# drift of the head-attached mute icon (anti burn-in).
#   godot --headless --audio-driver Dummy --path client --script /path/to/tools/test-vr-basics.gd
#
# The controllers are driven through the real path: each hand is a real XRController3D bound to an
# XRControllerTracker that this script adds to the XRServer, and every button, stick, trigger and
# pose goes in through that tracker (set_input / set_pose), the same values the OpenXR actions
# deliver. What it cannot show is the real Index action map and the pixels the headset draws
# (the round's verdict sheet lists what was checked another way).
#
# On a commit that predates a feature the check says FAIL (each section tests that the thing is there
# first), so the script is red on f2eca31 and green on this round's head.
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
	var phase := "in_room"
	var error := ""
	var attached := true
	var solo := false # voice_panel reads it (the stub went stale when solo rooms landed)
	var lifecycle := "open"
	var invite := ""
	var starting_kind := ""
	var socket := ""
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func display_name() -> String: return "Ana"
	var ops: Array = []
	func call_session(op: String, arg: String, _extra, cb: Callable) -> void:
		ops.append([op, arg])
		cb.call({"ok": true})
	func count(op: String) -> int:
		var n := 0
		for o in ops:
			if o[0] == op:
				n += 1
		return n
	func _apply_session(_d) -> void: pass


class _Video extends Node:
	var available := true
	var status_text := "Nothing loaded."
	func is_spatial() -> bool: return false
	func load_source(_s) -> void: pass


class _Rig extends Node3D:
	var camera: Camera3D
	var xr_active := true
	var xr_origin: XROrigin3D
	var xr_camera: Camera3D
	var hand_nodes := {}


func frames(n := 2) -> void:
	for i in n:
		await process_frame


func ready_voice(mic := false) -> Dictionary:
	return {"running": true, "wanted": true, "mic": mic, "deaf": false, "state": "running", "detail": "", "pid": 7, "starts": 1,
		"audio_open": true, "audio_error": "", "phase": "ready"}


func hud_reports(t: int, db, mic := false) -> Dictionary:
	return {"now_ms": t, "voice": ready_voice(mic), "voice_at_ms": t, "level": {"rms_db": db, "peak_db": db + 6.0}, "level_at_ms": t}


func talk_muted(menu, ticks := 10) -> void:
	var t := 30000
	for i in ticks:
		t += 100
		menu.voice_panel.advance(JSON.stringify(hud_reports(t, -25.0)))


# ---- the controllers: real trackers behind real XRController3D nodes ----------------------

var trackers := {}


func make_tracker(side: String) -> XRControllerTracker:
	var t := XRControllerTracker.new()
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	XRServer.add_tracker(t)
	trackers[side] = t
	return t


func pose(side: String, tf: Transform3D) -> void:
	trackers[side].set_pose(&"default", tf, Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)


func put(side: String, name: String, v) -> void:
	trackers[side].set_input(StringName(name), v)


## A controller at `from`, pointing at `to` (in the origin's own coordinates).
func aim(side: String, from: Vector3, to: Vector3) -> void:
	pose(side, Transform3D(Basis.looking_at((to - from).normalized(), Vector3.UP), from))


func panel_point(vr, px: Vector2) -> Vector3:
	var size: Vector2 = (vr.quad.mesh as QuadMesh).size
	var u: float = px.x / vr.viewport.size.x
	var v: float = px.y / vr.viewport.size.y
	return vr.quad.global_transform * Vector3((u - 0.5) * size.x, (0.5 - v) * size.y, 0.0)


func center_px(menu, id: String) -> Vector2:
	var c: Control = menu.voice_panel._controls[id]
	return c.position + c.size / 2.0


## Point `side` at the middle of a Control from 0.35 m in front of it.
func point_at(menu, side: String, id: String, frac := Vector2(0.5, 0.5)) -> Vector2:
	var vr = menu.vr
	var c: Control = menu.voice_panel._controls[id]
	var px := c.position + c.size * frac
	var target: Vector3 = panel_point(vr, px)
	var n: Vector3 = vr.quad.global_basis.z
	aim(side, target + n * 0.35 + Vector3(0.02, 0.01, 0.0), target)
	return px


func tap(side: String, name: String) -> void:
	put(side, name, true)
	await process_frame
	put(side, name, false)
	await process_frame


func pull(side: String, v: float) -> void:
	put(side, "trigger", v)


func tab_of(menu) -> String:
	return str(menu.voice_panel.dump()[0].split("|")[2])


func _initialize() -> void:
	if not ClassDB.class_exists("PrimMenu"):
		check(false, "the native extension provides PrimMenu")
		quit(1)
		return
	await _desktop_size()
	await _desktop_keys()
	await _desktop_icon()
	await _vr()
	await _vr_keyboard()
	await _vr_keyboard_fix()
	await _vr_keyboard_layout()
	await _vr_keyboard_media()
	await _desktop_no_keyboard()
	await _drift()
	print("test-vr-basics: %s" % ("FAILED (%d)" % bad if bad > 0 else "all passed"))
	quit(1 if bad > 0 else 0)


# ---- the desktop menu's size -----------------------------------------------------------------

func _desktop_size() -> void:
	var s := _Session.new()
	s.voice = ready_voice()
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	root.add_child(menu)
	menu.setup(s, null)
	check("view_override" in menu, "the menu can be given a window size to lay out for (tests)")
	for sz in [Vector2(1920, 1080), Vector2(1280, 720), Vector2(2560, 1440)]:
		if "view_override" in menu:
			menu.view_override = sz
		menu.set_open(true)
		await frames()
		var r: Rect2 = menu.window_rect()
		check(absf(r.size.y / sz.y - 0.76) < 0.012, "%dx%d: the window is about 76%% of the height: %.3f" % [sz.x, sz.y, r.size.y / sz.y])
		check(absf(r.size.x / sz.x - 0.61) < 0.012, "%dx%d: and about 61%% of the width: %.3f" % [sz.x, sz.y, r.size.x / sz.x])
		check(absf(r.position.x + r.size.x / 2.0 - sz.x / 2.0) <= 1.0 and absf(r.position.y + r.size.y / 2.0 - sz.y / 2.0) <= 1.0, "%dx%d: centered" % [sz.x, sz.y])
		var panel = menu.voice_panel
		check(panel.dump() == panel.menu.expected_dump(), "%dx%d: the Controls equal the tree (logical units, whatever the scale)" % [sz.x, sz.y])
		var scale: float = panel.ui_scale if "ui_scale" in panel else 1.0
		var body: int = panel._controls["notice.voice"].get_theme_font_size("font_size")
		var ctl: int = panel._controls["tab.room"].get_theme_font_size("font_size")
		var h1080: float = sz.y / 1080.0
		check(body >= roundi(16.0 * h1080) and body <= roundi(18.0 * h1080) + 1, "%dx%d: body text %d px (Basis-sized: 16-18 at 1080 high, scaled)" % [sz.x, sz.y, body])
		check(ctl >= roundi(21.0 * h1080) - 1 and ctl <= roundi(24.0 * h1080) + 1, "%dx%d: button and tab text %d px (21-24 at 1080 high, scaled)" % [sz.x, sz.y, ctl])
		var row: Control = panel._controls["room.name"]
		check(row.size.y >= 52.0 * h1080 and row.size.y <= 62.0 * h1080, "%dx%d: a row is 52-62 px at 1080, closer to VRChat's than Basis's 48 (%.1f px)" % [sz.x, sz.y, row.size.y])
		check(panel.size.x <= sz.x and panel.size.y <= sz.y, "%dx%d: the whole window is on screen" % [sz.x, sz.y])
		menu.set_open(false)
	# a narrow window shrinks it to fit rather than overflowing
	if "view_override" in menu:
		menu.view_override = Vector2(600, 1000)
		menu.set_open(true)
		await frames()
		check(menu.window_rect().size.x <= 600.0, "a narrow 600x1000 window: the menu fits (%.0f px wide)" % menu.window_rect().size.x)
		var wr: Rect2 = menu.window_rect()
		var shape: float = menu.voice_panel.logical_size.x / menu.voice_panel.logical_size.y
		check(absf(wr.size.x / wr.size.y - shape) < 0.02, "and keeps its shape (%.3f vs %.3f)" % [wr.size.x / wr.size.y, shape])
		menu.set_open(false)
		for tiny in [Vector2(150, 150), Vector2(80, 400), Vector2(1280, 800)]:
			menu.view_override = tiny
			menu.set_open(true)
			await frames()
			var tr: Rect2 = menu.window_rect()
			check(tr.size.x <= tiny.x + 0.5 and tr.size.y <= tiny.y + 0.5 and tr.position.x >= -0.5, "%s window: the menu never exceeds it (%s)" % [tiny, tr.size])
			menu.set_open(false)
		menu.view_override = Vector2(1280, 800)
		menu.set_open(true)
		await frames()
		check(absf(menu.window_rect().size.y / 800.0 - 0.76) < 0.02, "16:10 (1280x800): about 76%% of the height (%.3f)" % (menu.window_rect().size.y / 800.0))
		menu.set_open(false)
	menu.queue_free()
	s.queue_free()


# ---- the V key on the desktop --------------------------------------------------------------------

func _desktop_keys() -> void:
	var s := _Session.new()
	s.voice = ready_voice()
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	root.add_child(menu)
	menu.setup(s, null)
	await frames()
	# the V key toggles the microphone, but not while a text field has the keyboard
	var kev := InputEventKey.new()
	kev.physical_keycode = KEY_V
	kev.keycode = KEY_V
	kev.pressed = true
	var mics0: int = s.count("mic_on") + s.count("mic_off")
	if menu.has_method("_input"):
		menu._input(kev)
	await frames()
	check(s.count("mic_on") + s.count("mic_off") == mics0 + 1, "V toggles the microphone from the desktop")
	menu.set_open(true)
	await frames()
	var name_edit: LineEdit = menu.voice_panel._controls.get("room.name")
	if name_edit != null:
		name_edit.grab_focus()
		await frames()
		menu._input(kev)
		await frames()
		check(s.count("mic_on") + s.count("mic_off") == mics0 + 1, "V typed into a text field does not toggle it")
		name_edit.release_focus()
	menu.set_open(false)
	await frames()
	menu.queue_free()
	s.queue_free()


# ---- the mute icon on the desktop --------------------------------------------------------------

func _desktop_icon() -> void:
	var s := _Session.new()
	s.voice = ready_voice()
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	root.add_child(menu)
	menu.setup(s, null)
	if "view_override" in menu:
		menu.view_override = Vector2(1920, 1080)
	await frames()
	var hud = menu.hud()
	check(hud.has_method("icon_visible"), "the mute hint is an icon (it has an icon to inspect)")
	if not hud.has_method("icon_visible"):
		menu.queue_free()
		return
	check(not hud.icon_visible(), "closed and quiet: no icon")
	talk_muted(menu)
	await frames()
	check(hud.icon_visible(), "muted and talking, menu closed: the icon is on screen")
	var side: float = hud.icon_side()
	check(absf(side - 0.067 * 1080.0) <= 1.5, "icon side %.1f px is 6.7%% of the window's 1080" % side)
	var c: Vector2 = hud.icon_center()
	check(absf(c.x - 0.20 * 1920.0) <= 1.5 and absf(c.y - 0.85 * 1080.0) <= 1.5, "icon centre %s is 20%% from the left, 15%% from the bottom" % [c])
	check(absf(hud.icon_alpha() - 0.67) < 0.01, "full-strength alpha is 0.67: %.3f" % hud.icon_alpha())
	var col: Color = hud.icon_color()
	check(col.r > 0.8 and col.g < 0.4 and col.b < 0.4 and hud.icon_slashed(), "muted: red, with the slash")
	check(not ("Label" in str(hud.get_children())), "no text pill: the hint draws no Label")
	var has_label := false
	var stack := [hud]
	while not stack.is_empty():
		var n: Node = stack.pop_back()
		for k in n.get_children():
			stack.append(k)
			if k is Label:
				has_label = true
	check(not has_label, "and no Label anywhere under it")
	menu.set_open(true)
	await frames()
	check(not hud.icon_visible(), "the menu open: the icon is hidden")
	menu.set_open(false)
	await frames()
	check(hud.icon_visible(), "the menu closed again: it is back")
	# the fade: a few ticks after the speech stops, the icon is dimmer and still red
	var t := 30000 + 1000
	var seen_dim := false
	for i in 30:
		t += 100
		menu.voice_panel.advance(JSON.stringify(hud_reports(t, -80.0)))
		var a: float = hud.icon_alpha()
		if hud.icon_visible() and a < 0.66 and a > 0.05:
			seen_dim = true
	check(seen_dim, "after the speech it holds, then fades through dimmer alphas (existing timing)")
	await frames()
	check(not hud.icon_visible(), "and is gone after the fade")
	# the short pulse when mute changes: unmuted shows the microphone, white and without the slash
	var u := t + 5000
	menu.voice_panel.advance(JSON.stringify(hud_reports(u, -80.0, false)))
	for i in 3:
		u += 100
		menu.voice_panel.advance(JSON.stringify(hud_reports(u, -80.0, i > 0)))
	await frames()
	check(hud.icon_visible() and hud.icon_color().r > 0.95 and hud.icon_color().g > 0.95 and not hud.icon_slashed(), "mute turned off: the 'Mic on' moment shows the plain white microphone")
	check(absf(hud.icon_alpha() - 0.67 * hud.modulate.a) < 0.01, "at 0.67 of the tree's opacity")
	# the Volumes page's "Mute hint" toggle turns the icon off too (the tree's hud is what is drawn)
	var vp_ = menu.voice_panel
	vp_._do(vp_.menu.activate("tab.volumes"))
	vp_._do(vp_.menu.activate("volume.hint"))
	await frames()
	talk_muted(menu)
	await frames()
	check(not hud.icon_visible(), "mute hint turned off in the menu: speech while muted draws no icon")
	vp_._do(vp_.menu.activate("volume.hint"))
	await frames()
	talk_muted(menu)
	await frames()
	check(hud.icon_visible(), "and back on: the icon returns")
	# a 1280x720 window: same fractions
	menu.view_override = Vector2(1280, 720)
	await frames()
	check(absf(hud.icon_side() - 0.067 * 720.0) <= 1.5, "1280x720: the icon scales with the window (%.1f px)" % hud.icon_side())
	# the picture itself: a microphone, with a gap-and-slash variant, drawn in code
	var tex_on: Texture2D = hud.get_script().texture(false)
	var tex_off: Texture2D = hud.get_script().texture(true)
	var im_on := tex_on.get_image()
	var im_off := tex_off.get_image()
	var w := im_on.get_width()
	check(im_on.get_pixel(w / 2, int(w * 0.3)).a > 0.9, "the microphone's body is solid")
	check(im_on.get_pixel(2, 2).a < 0.05 and im_on.get_pixel(w - 3, w - 3).a < 0.05, "and the corners are clear")
	var diff := 0
	for y in range(0, w, 2):
		for x in range(0, w, 2):
			if absf(im_on.get_pixel(x, y).a - im_off.get_pixel(x, y).a) > 0.3:
				diff += 1
	check(diff > 150, "the slashed picture differs from the plain one (%d samples)" % diff)
	menu.queue_free()
	s.queue_free()


# ---- the headset ------------------------------------------------------------------------------

func _vr() -> void:
	var s := _Session.new()
	s.voice = ready_voice()
	root.add_child(s)
	var rig := _Rig.new()
	var origin := XROrigin3D.new()
	rig.xr_origin = origin
	rig.add_child(origin)
	var cam := XRCamera3D.new()
	cam.position = Vector3(0, 1.6, 0)
	origin.add_child(cam)
	rig.xr_camera = cam
	rig.camera = cam
	for side in ["left", "right"]:
		make_tracker(side)
		var c := XRController3D.new()
		c.tracker = &"%s_hand" % side
		origin.add_child(c)
		rig.hand_nodes[side] = c
	root.add_child(rig)
	var menu = load("res://ui/room_menu.gd").new()
	root.add_child(menu)
	check("rig" in menu, "the menu takes a headset rig")
	if not ("rig" in menu):
		return
	menu.rig = rig
	menu.setup(s, null)
	var mv = load("res://xr_move.gd") if ResourceLoader.exists("res://xr_move.gd") else null
	check(mv != null, "there is a headset movement script")
	for side in ["left", "right"]:
		pose(side, Transform3D(Basis.IDENTITY, Vector3(side == "left" and -0.2 or 0.2, 1.2, -0.3)))
	await frames(3)
	var vr = menu.vr
	check(vr != null, "in the headset the menu is a VR menu")
	if vr == null:
		return
	check(not menu.open and not vr.quad.visible, "starts closed: nothing in the room")
	check(not vr.hands["left"].laser.visible and not vr.hands["right"].laser.visible, "closed: no lasers")
	check(not menu.hud().head_icon().visible, "closed and quiet: no mute icon on the head")
	check(rig.xr_camera.get_parent() == origin and not menu.is_in_group("menu_open"), "the menu being open does not lock the sticks (no 'menu_open' group)")

	# -- B/Y on either controller opens the Quick Menu on that hand, on release
	put("left", "by_button", true)
	await frames()
	check(not menu.open, "the left B/Y button pressed: not yet (it toggles on release)")
	put("left", "by_button", false)
	await frames()
	check(menu.open and vr.quad.visible and tab_of(menu) == "quick", "released: the Quick Menu opens (%s)" % tab_of(menu))
	var head: Vector3 = cam.global_position
	var lh: Vector3 = rig.hand_nodes["left"].global_position
	var qpos: Vector3 = vr.quad.global_position
	var qs: Vector2 = (vr.quad.mesh as QuadMesh).size
	check(absf(qs.x - 0.36) < 0.001 and absf(qs.y - 0.36 * 328.0 / 600.0) < 0.003, "the Quick Menu is 0.36 x 0.20 m: %s" % qs)
	check(absf(qpos.x - lh.x) < 0.001 and absf(qpos.z - lh.z) < 0.001 and absf(qpos.y - (lh.y + 0.06 + qs.y / 2.0)) < 0.002,
		"it sits on the left hand, its lower edge 6 cm above it: quad %s hand %s" % [qpos, lh])
	check(vr.quad.global_basis.z.dot((head - qpos).normalized()) > 0.99, "facing the head")
	check(vr.viewport.size == Vector2i(1200, 656), "its texture is the Quick Menu's: %s" % vr.viewport.size)
	pose("left", Transform3D(Basis.IDENTITY, Vector3(-0.35, 1.3, -0.25)))
	await frames()
	lh = rig.hand_nodes["left"].global_position
	check(absf(vr.quad.global_position.x - lh.x) < 0.001 and absf(vr.quad.global_position.y - (lh.y + 0.06 + qs.y / 2.0)) < 0.002, "it goes where the hand goes")
	await tap("right", "by_button")
	await frames()
	check(not menu.open and not vr.quad.visible, "B on the other controller closes it")
	await tap("right", "by_button")
	await frames()
	var rhp: Vector3 = rig.hand_nodes["right"].global_position
	check(menu.open and absf(vr.quad.global_position.x - rhp.x) < 0.001, "B on the right controller opens it on the right hand")
	check(vr.quick_side == "right", "held by the right hand")
	# the holding hand's own ray does not press it; the other hand's does
	point_at(menu, "right", "quick.settings")
	await frames()
	check(not vr.hands["right"].hit, "the holding hand's ray is not on its own Quick Menu")
	check(not vr.hands["right"].laser.visible, "and it draws no beam through the menu it holds")
	var qpx := point_at(menu, "left", "quick.settings")
	await frames()
	check(vr.hands["left"].hit and vr.hands["left"].px.distance_to(qpx) < 1.5, "the other hand's laser is on the Settings tile")
	pull("left", 1.0)
	await frames()
	pull("left", 0.0)
	await frames(3)
	check(tab_of(menu) == "own", "pressing Settings opens the Main Menu on Voice: %s" % tab_of(menu))
	# -- the Main Menu: 0.65 m ahead, facing the head, fixed
	head = cam.global_position
	qpos = vr.quad.global_position
	check(absf(qpos.distance_to(head) - 0.65) < 0.01, "the Main Menu is 0.65 m from the head: %.3f" % qpos.distance_to(head))
	var fwd: Vector3 = -cam.global_basis.z
	check(((qpos - head).normalized()).dot(fwd) > 0.99, "straight ahead of a level head")
	check(vr.quad.global_basis.z.dot((head - qpos).normalized()) > 0.99, "facing the head")
	qs = (vr.quad.mesh as QuadMesh).size
	check(absf(qs.x - 0.9) < 0.001 and absf(qs.y - 0.9 * 580.0 / 830.0) < 0.003, "0.9 x 0.63 m: %s" % qs)
	check(vr.viewport.size.x >= 1500, "the texture is sharp enough: %s" % vr.viewport.size)
	var rowc: Control = menu.voice_panel._controls["voice.deaf"]
	var row_deg := rad_to_deg(2.0 * atan(rowc.size.y / vr.viewport.size.y * qs.y / 2.0 / 0.65))
	check(row_deg >= 3.8, "a row is %.2f degrees tall (at least 3.8)" % row_deg)
	cam.position = Vector3(0.3, 1.6, 0.2)
	await frames()
	check(vr.quad.global_position.is_equal_approx(qpos), "a head movement of half a metre does not move it (it is fixed in the room)")
	cam.position = Vector3(2.0, 1.6, 0.0)
	await frames()
	check(absf(vr.quad.global_position.distance_to(cam.global_position) - 0.65) < 0.01, "a head 2 m away: it comes back to 0.65 m")
	cam.position = Vector3(0, 1.6, 0)
	await frames()
	# -- the pitch cap, looking steeply down and up
	await tap("left", "by_button")
	await frames()
	check(not menu.open and not vr.quad.visible, "B/Y closes the Main Menu too")
	cam.rotation = Vector3(deg_to_rad(-70.0), 0, 0)
	menu.set_open(true)
	await frames()
	var dirv: Vector3 = (vr.quad.global_position - cam.global_position).normalized()
	check(absf(rad_to_deg(asin(dirv.y)) + 30.0) < 0.6, "head looking 70 degrees down: it opens only 30 degrees down (%.1f)" % rad_to_deg(asin(dirv.y)))
	cam.rotation = Vector3(deg_to_rad(-10.0), deg_to_rad(90.0), 0)
	menu.set_open(false)
	await frames()
	menu.set_open(true)
	await frames()
	dirv = (vr.quad.global_position - cam.global_position).normalized()
	check(absf(rad_to_deg(asin(dirv.y)) + 10.0) < 0.6 and dirv.dot(-cam.global_basis.z) > 0.99, "a head turned 90 degrees and tilted 10 down: it opens where the head looks")
	cam.rotation = Vector3.ZERO
	menu.set_open(false)
	await frames()
	menu.set_open(true, "room")
	await frames()

	# -- the laser: it hits the right Control, and the trigger clicks it
	check(menu.open and tab_of(menu) == "room", "open on the Room page")
	var want := point_at(menu, "right", "tab.settings")
	await frames()
	var rh = vr.hands["right"]
	check(rh.hit and rh.px.distance_to(want) < 1.5, "the ray's hit maps to the Settings tab: %s vs %s" % [rh.px, want])
	check(rh.laser.visible and rh.dot.visible, "the laser and its dot are visible")
	var dotp: Vector3 = rh.dot.global_position
	check(dotp.distance_to(panel_point(vr, want)) < 0.01, "the dot sits where the ray meets the menu")
	check(tab_of(menu) == "room", "pointing alone clicks nothing")
	# hysteresis: 0.45 from rest is not a press; 0.6 is; 0.45 then still holds; 0.35 releases (the click)
	pull("right", 0.45)
	await frames()
	check(not rh.down and tab_of(menu) == "room", "trigger at 0.45 from rest: no press")
	pull("right", 0.6)
	await frames()
	check(rh.down and tab_of(menu) == "room", "trigger at 0.6: pressed (the click lands on release)")
	pull("right", 0.45)
	await frames()
	check(rh.down and tab_of(menu) == "room", "back to 0.45: still held (hysteresis)")
	pull("right", 0.35)
	await frames()
	check(not rh.down and tab_of(menu) == "own", "below 0.4: released, and Settings opened on Voice (page: %s)" % tab_of(menu))
	# either hand: the left hand clicks the Volumes section
	point_at(menu, "left", "tab.volumes")
	await frames()
	pull("left", 1.0)
	await frames()
	pull("left", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "the left hand's laser clicks too: %s" % tab_of(menu))
	# a press that starts off the menu does not click what it is dragged onto
	aim("right", Vector3(0.5, 1.4, -0.2), Vector3(2, 1.4, -3))
	await frames()
	pull("right", 1.0)
	await frames()
	point_at(menu, "right", "tab.room")
	await frames()
	pull("right", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "a trigger pulled off the menu and released on a tab does not click it")

	# -- a slider drags
	point_at(menu, "right", "tab.volumes")
	await frames()
	pull("right", 1.0)
	await frames()
	pull("right", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "the Volumes tab again")
	var bar: Control = menu.voice_panel._controls["volume.voice"].get_node("Bar")
	var before := float(bar.value)
	point_at(menu, "right", "volume.voice", Vector2(0.5, 0.75))
	await frames()
	# aim at a fraction along the bar itself
	var c: Control = menu.voice_panel._controls["volume.voice"]
	var y := c.position.y + bar.position.y + bar.size.y / 2.0
	var x0: float = c.position.x + bar.position.x + bar.size.x * 0.25
	var x1: float = c.position.x + bar.position.x + bar.size.x * 0.75
	var n: Vector3 = vr.quad.global_basis.z
	var p0: Vector3 = panel_point(vr, Vector2(x0, y))
	aim("right", p0 + n * 0.35, p0)
	await frames()
	pull("right", 1.0)
	await frames()
	var v0 := float(menu.voice_panel._controls["volume.voice"].get_node("Bar").value)
	check(absf(v0 - 50.0) <= 6.0, "pressed 25%% along the 0-200 bar: about 50 (%.0f)" % v0)
	var p1: Vector3 = panel_point(vr, Vector2(x1, y))
	for i in 5:
		var q := p0.lerp(p1, (i + 1) / 5.0)
		aim("right", q + n * 0.35, q)
		await frames()
	var v1 := float(menu.voice_panel._controls["volume.voice"].get_node("Bar").value)
	check(absf(v1 - 150.0) <= 6.0, "dragged to 75%%: about 150 (%.0f), the slider followed the laser" % v1)
	var far: Vector3 = panel_point(vr, Vector2(vr.viewport.size.x + 400, y))
	aim("right", far + n * 0.35, far)
	await frames()
	var v2 := float(menu.voice_panel._controls["volume.voice"].get_node("Bar").value)
	check(v2 >= 195.0, "dragged past the end of the bar: it stays at the end (%.0f)" % v2)
	pull("right", 0.0)
	await frames()
	aim("right", p0 + n * 0.35, p0)
	await frames()
	var v3 := float(menu.voice_panel._controls["volume.voice"].get_node("Bar").value)
	check(absf(v3 - v2) < 0.5, "released: pointing around no longer moves it (%.0f)" % v3)
	check(s.count("voice_gain") > 0, "and the volume reached the session (%d voice_gain calls)" % s.count("voice_gain"))

	# -- two triggers: the hand that pressed owns the pointer until it lets go
	var vs0: float = float(menu.voice_panel._controls["volume.voice"].get_node("Bar").value)
	aim("right", p0 + n * 0.35, p0)
	await frames()
	pull("right", 1.0)
	await frames()
	check(vr.get("owner_side") == "right", "the right hand owns the pointer after its press")
	aim("right", p1 + n * 0.35, p1)
	await frames()
	point_at(menu, "left", "tab.room")
	await frames()
	pull("left", 1.0)
	await frames()
	check(vr.get("owner_side") == "right" and not vr.hands["left"].captured, "a second trigger on a control is ignored while the first is held")
	check(tab_of(menu) == "volumes", "and clicks nothing")
	pull("right", 0.0)
	await frames()
	var vh := float(menu.voice_panel._controls["volume.voice"].get_node("Bar").value)
	check(absf(vh - 150.0) <= 6.0 and vr.get("owner_side") == "", "the first hand's release lands at its own position (%.0f) and frees the pointer" % vh)
	pull("left", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "the other hand's later release does not click the tab it was pressed over")
	aim("left", Vector3(-0.5, 1.4, -0.2), Vector3(-2, 1.4, -3))
	await frames()

	# -- a release with no hit cancels instead of clicking
	point_at(menu, "right", "tab.own")
	await frames()
	check(menu.voice_panel._controls["tab.own"].is_hovered(), "pointing at a tab hovers it")
	pull("right", 1.0)
	await frames()
	var ro: Vector3 = rig.hand_nodes["right"].global_position
	aim("right", ro, ro + vr.quad.global_basis.x) # now parallel to the panel
	await frames()
	pull("right", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "the ray turned parallel to the panel, then released: the press is cancelled, no click")
	check(vr.get("owner_side") == "" and not menu.voice_panel._controls["tab.own"].is_hovered(), "and the hover is gone")
	point_at(menu, "right", "tab.own")
	await frames()
	pull("right", 1.0)
	await frames()
	aim("right", ro, ro + vr.quad.global_basis.z * 3.0) # pointing away from the panel (into the room)
	await frames()
	pull("right", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "pointing away, then released: no click either")
	point_at(menu, "right", "tab.own")
	await frames()
	check(menu.voice_panel._controls["tab.own"].is_hovered(), "hovering again")
	aim("right", ro, ro + vr.quad.global_basis.x * 2.0)
	await frames()
	check(not menu.voice_panel._controls["tab.own"].is_hovered(), "the ray leaves the menu with nothing held: the hover clears")
	# pressed on a tab and released off the panel's edge (ray still hits the plane): cancelled
	point_at(menu, "right", "tab.own")
	await frames()
	pull("right", 1.0)
	await frames()
	var off: Vector3 = panel_point(vr, Vector2(vr.viewport.size.x + 300, 100))
	aim("right", off + n * 0.35, off)
	await frames()
	pull("right", 0.0)
	await frames()
	check(tab_of(menu) == "volumes", "released past the panel's edge: cancelled")

	# -- the beam runs from the hand to the dot, whatever the direction
	var hand_pos := Vector3(0.45, 1.25, -0.1)
	var tgt: Vector3 = panel_point(vr, center_px(menu, "tab.volumes"))
	aim("right", hand_pos, tgt)
	await frames()
	var lz: MeshInstance3D = vr.hands["right"].laser
	var e0: Vector3 = lz.global_transform * Vector3(0, 0, -0.5)
	var e1: Vector3 = lz.global_transform * Vector3(0, 0, 0.5)
	var ends_ok: bool = (e0.distance_to(hand_pos) < 0.002 and e1.distance_to(tgt) < 0.002) or (e1.distance_to(hand_pos) < 0.002 and e0.distance_to(tgt) < 0.002)
	check(ends_ok, "a slanted ray: the beam's two ends are the hand and the hit point (%s %s)" % [e0, e1])
	check(absf(e0.distance_to(e1) - hand_pos.distance_to(tgt)) < 0.002, "and its length is the distance to the hit")
	# a ray along the room's X, with the hit 0.35 m away: the old scaling left it 1 m long
	var hx := Vector3(-0.2, 1.3, -0.3)
	var rx_hit: Dictionary = vr.ray_hit(hx, Vector3.RIGHT)
	var ps_len: float = vr.STUB
	aim("right", hx, hx + Vector3.RIGHT)
	await frames()
	var e2: Vector3 = lz.global_transform * Vector3(0, 0, -0.5)
	var e3: Vector3 = lz.global_transform * Vector3(0, 0, 0.5)
	check(absf(e2.distance_to(e3) - (float(rx_hit["t"]) if (not rx_hit.is_empty() and rx_hit["inside"]) else ps_len)) < 0.002, "a ray along the room's X: the beam is as long as its stub or hit, not a metre (%.3f)" % e2.distance_to(e3))

	# -- the menu is drawn over the world
	var qm: StandardMaterial3D = vr.quad.material_override
	check(qm.no_depth_test and qm.render_priority > 0, "the menu quad is drawn without a depth test: a wall nearer than the menu cannot hide it")
	check((vr.hands["right"].laser.material_override as StandardMaterial3D).no_depth_test and (vr.hands["right"].dot.material_override as StandardMaterial3D).no_depth_test, "so are the beam and the dot")
	check(qm.texture_filter == BaseMaterial3D.TEXTURE_FILTER_LINEAR, "the viewport texture has no mip chain, so the material uses plain bilinear")

	# -- text fields are not typed into directly; pressing one opens the keyboard on that field
	point_at(menu, "right", "tab.room")
	await frames()
	pull("right", 1.0)
	await frames()
	pull("right", 0.0)
	await frames()
	var ne: LineEdit = menu.voice_panel._controls["room.name"]
	check(not ne.editable and ne.focus_mode == Control.FOCUS_NONE, "the name field is not editable in the headset itself (the keyboard types for it)")
	point_at(menu, "right", "room.name")
	await frames()
	pull("right", 1.0)
	await frames()
	pull("right", 0.0)
	await frames()
	await frames()
	var kb0 = vr.get("kb")
	check(kb0 != null and kb0.open and kb0.field_id == "room.name", "pressing the name field opens the keyboard on it")
	if kb0 != null:
		kb0.cancel()
	await frames()
	check(menu.voice_panel.dump() == menu.voice_panel.menu.expected_dump(), "the VR panel's Controls still equal the tree")

	# -- A/X mutes, B/Y is the menu; pointing at the menu keeps A/X away from the microphone
	var before_ops: int = s.count("mic_on") + s.count("mic_off")
	aim("right", Vector3(0.5, 1.4, -0.2), Vector3(2, 1.4, -3))
	aim("left", Vector3(-0.5, 1.4, -0.2), Vector3(-2, 1.4, -3))
	await frames()
	put("left", "ax_button", true)
	await frames()
	check(s.count("mic_on") + s.count("mic_off") == before_ops, "A/X pressed: nothing yet (it toggles on release)")
	put("left", "ax_button", false)
	await frames()
	await frames()
	check(s.count("mic_on") == 1, "A/X released with the menu open on another page: the microphone is turned on (mic_on x%d)" % s.count("mic_on"))
	s.voice["mic"] = true
	await frames(3)
	point_at(menu, "left", "tab.room")
	await frames()
	put("left", "ax_button", true)
	await frames()
	put("left", "ax_button", false)
	await frames(2)
	check(s.count("mic_off") == 0, "the left laser on the menu: A/X leaves the microphone alone")
	aim("left", Vector3(-0.5, 1.4, -0.2), Vector3(-2, 1.4, -3))
	point_at(menu, "right", "tab.room")
	await frames()
	put("left", "ax_button", true)
	await frames()
	put("left", "ax_button", false)
	await frames(2)
	check(s.count("mic_off") == 1, "only the right hand is on the menu: the left A/X still mutes (mic_off x%d)" % s.count("mic_off"))
	s.voice["mic"] = false
	await frames(3)
	aim("right", Vector3(0.5, 1.4, -0.2), Vector3(2, 1.4, -3))
	await frames()
	await tap("left", "by_button")
	await frames(2)
	check(not menu.open, "B/Y closed the menu")
	var ops_now: int = s.count("mic_on") + s.count("mic_off")
	put("left", "ax_button", true)
	await frames()
	put("left", "ax_button", false)
	await frames(2)
	check(s.count("mic_on") + s.count("mic_off") == ops_now + 1, "menu closed: A/X toggles the microphone as well")

	# -- the thumb pose still reads the buttons
	var lb = load("res://avatar/local_body.gd").new()
	root.add_child(lb)
	lb.rig = rig
	lb.chase = Camera3D.new()
	rig.add_child(lb.chase)
	var mic_ops: int = s.count("mic_on") + s.count("mic_off")
	var menu_state: bool = menu.open
	put("left", "ax_touch", true)
	put("left", "by_touch", true)
	await frames(2)
	var smp: Dictionary = lb.sample()
	check(absf(float(smp["curls"][0]) - 0.7) < 0.01, "a thumb resting on A/X and B/Y: raised in the body pose (curl %.2f)" % float(smp["curls"][0]))
	put("left", "ax_touch", false)
	put("left", "by_touch", false)
	put("left", "primary_touch", true)
	await frames(2)
	smp = lb.sample()
	check(absf(float(smp["curls"][0]) - 0.7) < 0.01, "or on the stick")
	put("left", "primary_touch", false)
	await frames(2)
	smp = lb.sample()
	check(absf(float(smp["curls"][0])) < 0.01, "and relaxed when it is lifted")
	check(s.count("mic_on") + s.count("mic_off") == mic_ops and menu.open == menu_state, "posing the thumb (touch only) never toggled the microphone or the menu")
	put("left", "ax_button", true)
	await frames(2)
	smp = lb.sample()
	check(absf(float(smp["curls"][0])) < 0.01, "a click alone (no touch) does not raise the thumb: the pose reads the touch sensors")
	put("left", "ax_button", false)
	await frames(2)
	# not the menu's laser: the hand pose handed to the body is the controller's
	check(((smp["left"] as Transform3D).origin).distance_to(rig.hand_nodes["left"].global_position) < 0.001, "the body gets the controller's own pose")

	# -- the mute icon on the head
	var hud = menu.hud()
	var icon: MeshInstance3D = hud.head_icon()
	check(icon != null and icon.get_parent() == cam, "the icon is a quad on the camera")
	var base_pos := Vector3(-0.175, -0.17, -0.5)
	check(rad_to_deg(icon.position.angle_to(base_pos)) <= 1.5 and absf(icon.position.length() - base_pos.length()) < 0.001, "17.5 cm left, 17 cm down, 50 cm ahead, give or take the anti burn-in drift (under 1.5 degrees): %s" % icon.position)
	check(absf((icon.mesh as QuadMesh).size.x - 0.051) < 0.0005, "5.1 cm wide")
	talk_muted(menu)
	await frames()
	check(icon.visible, "muted and talking, menu closed: the icon is drawn")
	var mat: StandardMaterial3D = icon.material_override
	check(absf(mat.albedo_color.a - 0.67) < 0.01 and mat.albedo_color.r > 0.8 and mat.albedo_color.g < 0.4, "alpha 0.67, red: %s" % mat.albedo_color)
	menu.set_open(true)
	await frames()
	check(not icon.visible, "the menu open: the icon steps aside")
	menu.set_open(false)

	# -- walking: the left stick, relative to where the head faces
	var xm = load("res://xr_move.gd").new()
	root.add_child(xm)
	xm.setup(rig)
	origin.global_transform = Transform3D.IDENTITY
	cam.rotation = Vector3.ZERO
	put("left", "primary", Vector2(0, 1))
	var p_before := origin.global_position
	xm._process(0.5)
	var moved := origin.global_position - p_before
	check(absf(moved.z + 0.8) < 0.01 and absf(moved.x) < 0.01, "stick forward, head facing -Z: 0.5 s walks 0.8 m ahead at 1.6 m/s (%s)" % moved)
	cam.rotation = Vector3(0, deg_to_rad(90.0), 0)
	p_before = origin.global_position
	xm._process(0.5)
	moved = origin.global_position - p_before
	check(absf(moved.x + 0.8) < 0.01 and absf(moved.z) < 0.01, "head turned 90 degrees left: forward is now -X (%s)" % moved)
	put("left", "primary", Vector2(1, 0))
	p_before = origin.global_position
	xm._process(0.5)
	moved = origin.global_position - p_before
	check(absf(moved.z + 0.8) < 0.01 or absf(moved.z - 0.8) < 0.01, "stick right strafes along the head's right (%s)" % moved)
	put("left", "primary", Vector2(0.15, 0.1))
	p_before = origin.global_position
	xm._process(0.5)
	check(origin.global_position.is_equal_approx(p_before), "inside the deadzone nothing moves")
	put("left", "primary", Vector2.ZERO)
	cam.rotation = Vector3.ZERO
	# walking works with the menu open
	menu.set_open(true)
	put("left", "primary", Vector2(0, 1))
	p_before = origin.global_position
	xm._process(0.5)
	check(origin.global_position.distance_to(p_before) > 0.7, "the menu open does not stop walking")
	put("left", "primary", Vector2.ZERO)
	var qd: float = vr.quad.global_position.distance_to(cam.global_position)
	check(absf(qd - 0.65) < 0.02, "and the menu came along with the play space (still %.2f m away)" % qd)
	menu.set_open(false)

	# -- snap turn about the head
	origin.global_transform = Transform3D(Basis.IDENTITY, Vector3(1, 0, 2))
	cam.position = Vector3(0.4, 1.6, -0.3)
	await frames()
	var head0 := cam.global_position
	var yaw0 := cam.global_basis.get_euler().y
	put("right", "primary", Vector2(0.6, 0))
	xm._process(0.016)
	check(xm.turns == 0, "right stick at 0.6: under the turn threshold, no turn")
	put("right", "primary", Vector2(1, 0))
	xm._process(0.016)
	await frames()
	check(xm.turns == 1, "right stick to 1.0: one turn")
	var yaw1 := cam.global_basis.get_euler().y
	check(absf(wrapf(rad_to_deg(yaw0 - yaw1), -180, 180) - 30.0) < 0.5, "to the right: 30 degrees clockwise from above (%.1f)" % rad_to_deg(yaw0 - yaw1))
	check(cam.global_position.distance_to(head0) < 0.001, "about the head: the head did not move (%s)" % [cam.global_position - head0])
	xm._process(0.016)
	xm._process(0.016)
	check(xm.turns == 1, "held: no repeat turns")
	put("right", "primary", Vector2(0.5, 0))
	xm._process(0.016)
	xm._process(0.016)
	check(xm.turns == 1, "easing to 0.5: still not re-armed, no turn")
	put("right", "primary", Vector2(0.1, 0))
	xm._process(0.016)
	put("right", "primary", Vector2(-1, 0))
	xm._process(0.016)
	check(xm.turns == 2 and absf(rad_to_deg(cam.global_basis.get_euler().y - yaw0)) < 0.5, "back through the middle and left: 30 degrees back to where it was")
	check(cam.global_position.distance_to(head0) < 0.001, "still about the head")
	# the body pose follows the turn
	put("right", "primary", Vector2.ZERO)
	xm._process(0.016)
	put("right", "primary", Vector2(1, 0))
	xm._process(0.016)
	smp = lb.sample()
	var hy := rad_to_deg(((smp["head"] as Transform3D).basis.get_euler().y))
	check(absf(wrapf(hy - rad_to_deg(yaw0), -180, 180) + 30.0) < 0.5, "the body's head pose (what others see) turned with the play space (%.1f)" % (hy - rad_to_deg(yaw0)))
	check(((smp["right"] as Transform3D).origin).distance_to(rig.hand_nodes["right"].global_position) < 0.001, "and its hand is where the turned controller is")
	var d_hand: float = rig.hand_nodes["right"].global_position.distance_to(head0)
	check(d_hand < 1.5, "the hands turned about the head too (%.2f m from it)" % d_hand)

	menu.queue_free()
	xm.queue_free()
	lb.queue_free()
	for victim in [menu, rig, s]:
		if is_instance_valid(victim):
			victim.queue_free()
	await frames()


# ---- the keyboard ------------------------------------------------------------------------------

func kb_world(vr, px: Vector2) -> Vector3:
	var size: Vector2 = (vr.kb.quad.mesh as QuadMesh).size
	var u: float = px.x / vr.kb.viewport.size.x
	var v: float = px.y / vr.kb.viewport.size.y
	return vr.kb.quad.global_transform * Vector3((u - 0.5) * size.x, (0.5 - v) * size.y, 0.0)


func kb_point(vr, side: String, id: String) -> void:
	var c: Control = vr.kb.key_control(id)
	var target: Vector3 = kb_world(vr, c.position + c.size * 0.5)
	var n: Vector3 = vr.kb.quad.global_basis.z
	aim(side, target + n * 0.35 + Vector3(0.02, 0.01, 0.0), target)


func kb_click(vr, side: String, id: String) -> void:
	kb_point(vr, side, id)
	await frames()
	pull(side, 1.0)
	await frames()
	pull(side, 0.0)
	await frames()


func kb_type(vr, side: String, s: String) -> void:
	for ch in s:
		var keys: Array = vr.kb.keys_for(ch)
		if keys.is_empty():
			check(false, "the keyboard has no way to type '%s'" % ch)
		for k in keys:
			await kb_click(vr, side, k)


## A fresh headset rig with the menu open on the Room page (name field) and a session.
func vr_rig(phase := "in_room", with_video := false) -> Dictionary:
	var s := _Session.new()
	s.phase = phase
	s.voice = ready_voice()
	root.add_child(s)
	var rig := _Rig.new()
	var origin := XROrigin3D.new()
	rig.xr_origin = origin
	rig.add_child(origin)
	var cam := XRCamera3D.new()
	cam.position = Vector3(0, 1.6, 0)
	origin.add_child(cam)
	rig.xr_camera = cam
	rig.camera = cam
	for side in ["left", "right"]:
		if not trackers.has(side):
			make_tracker(side)
		var c := XRController3D.new()
		c.tracker = &"%s_hand" % side
		origin.add_child(c)
		rig.hand_nodes[side] = c
	root.add_child(rig)
	var menu = load("res://ui/room_menu.gd").new()
	menu.settings_path = "/tmp/prim-vrkb-test-settings.json"
	root.add_child(menu)
	menu.rig = rig
	var vid = null
	if with_video:
		vid = _Video.new()
		root.add_child(vid)
	menu.setup(s, vid)
	return {"vid": vid, "s": s, "rig": rig, "menu": menu, "cam": cam}


func field_dump(menu, id: String) -> String:
	for l in menu.voice_panel.dump():
		if l.begins_with(id + "|"):
			return l
	return ""


func _vr_keyboard() -> void:
	var w := vr_rig()
	var menu = w["menu"]
	var rig = w["rig"]
	var vr = menu.vr
	for side in ["left", "right"]:
		pose(side, Transform3D(Basis.IDENTITY, Vector3(side == "left" and -0.2 or 0.2, 1.2, -0.3)))
		put(side, "trigger", 0.0)
	await frames(3)
	check(vr != null and vr.get("kb") != null, "the headset menu owns a keyboard")
	if vr == null or vr.get("kb") == null:
		return
	var kb = vr.kb
	check(not kb.open and not kb.quad.visible, "the keyboard starts closed and out of the room")
	menu.set_open(true)
	await frames(3)
	check(not kb.open, "opening the menu does not open the keyboard")

	# -- the Room page's name field opens it, with the field's own text
	var ne: LineEdit = menu.voice_panel._controls["room.name"]
	var before_text := ne.text
	var before_dump := field_dump(menu, "room.name")
	await kb_click_menu(menu, "right", "room.name")
	check(kb.open and kb.quad.visible and kb.field_id == "room.name", "pressing the name field opens the keyboard on it")
	check(kb.buffer == before_text, "its line starts with the field's text ('%s')" % kb.buffer)
	check(kb.line_text() == kb.buffer + "|", "the line shows the text and a caret: '%s'" % kb.line_text())
	check(kb.hint_text() != "", "and the field's name: '%s'" % kb.hint_text())
	check(not ne.editable, "the field stays read-only in the headset")
	# size of the glyphs: the line is big enough to read at 0.6 m (>= 2 cm tall glyphs)
	var px_per_m: float = kb.viewport.size.x / (kb.quad.mesh as QuadMesh).size.x
	var line_m: float = kb.line_font_px() / px_per_m
	check(line_m >= 0.02, "the text line's characters are %.1f cm tall (at least 2 cm)" % (line_m * 100.0))

	# -- where it sits: just below the menu, facing the head
	var head: Vector3 = w["cam"].global_position
	var mq: Transform3D = vr.quad.global_transform
	var kq: Transform3D = kb.quad.global_transform
	var mh: float = (vr.quad.mesh as QuadMesh).size.y
	var kh: float = (kb.quad.mesh as QuadMesh).size.y
	var rel: Vector3 = mq.affine_inverse() * kq.origin
	check(rel.y < -(mh / 2.0 + kh / 4.0), "the keyboard's centre is below the menu's lower edge (%.2f m below the menu centre)" % -rel.y)
	var top_edge_y: float = (mq.affine_inverse() * (kq * Vector3(0, kh / 2.0, 0))).y
	check(top_edge_y < -mh / 2.0 + 0.001, "its top edge does not overlap the menu (%.3f vs %.3f)" % [top_edge_y, -mh / 2.0])
	check(top_edge_y > -mh / 2.0 - 0.08, "and is close under it (gap %.1f cm)" % ((-mh / 2.0 - top_edge_y) * 100.0))
	check(absf(rel.x) < 0.02, "centred under it")
	check(kq.basis.z.dot((head - kq.origin).normalized()) > 0.99, "tilted to face the head")
	check(kq.basis.z.dot(mq.basis.z) < 0.995, "so not the menu's own plane (tilted toward the user)")
	var dk := kq.origin.distance_to(head)
	check(dk > 0.5 and dk < 1.0, "within reach of the lasers: %.2f m from the head" % dk)
	var qm: StandardMaterial3D = kb.quad.material_override
	check(qm.no_depth_test, "drawn without a depth test, like the menu")

	# -- every key is a big target
	var smallest := 99.0
	var smallest_id := ""
	for id in kb.key_ids():
		var sz: Vector2 = kb.key_world_size(id)
		var m := minf(sz.x, sz.y)
		if m < smallest:
			smallest = m
			smallest_id = id
	check(smallest >= 0.04, "the smallest key ('%s') is %.1f cm across (at least 4 cm)" % [smallest_id, smallest * 100.0])
	for need in ["back", "clear", "paste", "copy", "enter", "cancel", "shift", "shift_r", "caps", "tab", "space", "left", "right", "up", "down"]:
		check(kb.key_control(need) != null, "there is a '%s' key" % need)
	for ch in ":/.-_?=&%@#aZ09 ":
		check(not kb.keys_for(ch).is_empty(), "the character '%s' can be typed" % ch)

	# -- type a URL with the laser, then commit it
	await kb_click(vr, "right", "clear")
	check(kb.buffer == "", "Clear empties the line")
	var url := "https://x.org/a-b_c?d=1&e=2%3f@g#h"
	await kb_type(vr, "right", url)
	check(kb.buffer == url, "ray-clicking the keys typed the URL: '%s'" % kb.buffer)
	check(kb.line_text() == url + "|", "and the line shows it")
	check(field_dump(menu, "room.name") == before_dump, "nothing reached the field before Enter")
	await kb_click(vr, "right", "enter")
	check(not kb.open and not kb.quad.visible, "Enter closes the keyboard")
	check(ne.text == url, "the field holds the typed text")
	var vr_dump: String = field_dump(menu, "room.name")
	check(url in vr_dump, "and the tree has it: %s" % vr_dump.substr(0, 100))
	# the desktop path: the same text set into the field and its text_changed signal
	ne.text = before_text
	ne.text_changed.emit(before_text)
	check(field_dump(menu, "room.name") == before_dump, "(reset through the desktop path: back to the start)")
	ne.text = url
	ne.text_changed.emit(url)
	var desk_dump: String = field_dump(menu, "room.name")
	check(desk_dump == vr_dump, "the keyboard's commit left the tree exactly as the desktop field's own signal does")
	check(menu.voice_panel.dump() == menu.voice_panel.menu.expected_dump(), "the Controls still equal the tree")
	ne.text = before_text
	ne.text_changed.emit(before_text)

	# -- shift, backspace
	await kb_click_menu(menu, "right", "room.name")
	await kb_click(vr, "right", "clear")
	await kb_click(vr, "right", "back")
	check(kb.buffer == "", "backspace at an empty line does nothing")
	await kb_click(vr, "right", "shift")
	check(kb.shift, "Shift lights up")
	check(kb.key_label("a") == "A", "and the letters show as capitals")
	await kb_click(vr, "right", "a")
	check(kb.buffer == "A" and not kb.shift, "the next letter is a capital and Shift lets go: '%s'" % kb.buffer)
	await kb_click(vr, "right", "a")
	check(kb.buffer == "Aa" and kb.key_label("a") == "a", "then lower case again")
	await kb_click(vr, "right", "shift")
	await kb_click(vr, "right", "shift")
	check(not kb.shift, "Shift twice is off again")
	await kb_click(vr, "right", "shift")
	await kb_click(vr, "right", ";")
	check(kb.buffer == "Aa:" and not kb.shift, "Shift before the ; key types its shifted character ':' and lets go: '%s'" % kb.buffer)
	await kb_click(vr, "right", "back")
	check(kb.buffer == "Aa", "backspace removes the last character")
	await kb_click(vr, "right", "space")
	await kb_click(vr, "right", "b")
	check(kb.buffer == "Aa b", "space")

	# -- copy and paste go through the system clipboard
	# (always a stand-in: the routine suite never touches the operator's real clipboard)
	var store := {"t": ""}
	kb.clip_get = func(): return store["t"]
	kb.clip_set = func(t): store["t"] = t
	await kb_click(vr, "right", "copy")
	check(kb.clip_get.call() == "Aa b", "Copy puts the line on the clipboard: '%s'" % kb.clip_get.call())
	kb.clip_set.call("  https://example.org/v?x=1\n")
	await kb_click(vr, "right", "clear")
	await kb_click(vr, "right", "paste")
	check(kb.buffer == "https://example.org/v?x=1", "Paste inserts the clipboard, trimmed, on one line: '%s'" % kb.buffer)
	await kb_click(vr, "right", "paste")
	check(kb.buffer == "https://example.org/v?x=1https://example.org/v?x=1", "a second Paste appends")

	# -- Cancel restores
	await kb_click(vr, "right", "cancel")
	check(not kb.open, "Cancel closes the keyboard")
	check(ne.text == before_text and field_dump(menu, "room.name") == before_dump, "and the field has its previous text, the tree too")

	# -- a second trigger cannot take the keyboard's pointer
	await kb_click_menu(menu, "right", "room.name")
	await kb_click(vr, "right", "clear")
	kb_point(vr, "right", "a")
	await frames()
	pull("right", 1.0)
	await frames()
	kb_point(vr, "left", "b")
	await frames()
	pull("left", 1.0)
	await frames()
	pull("left", 0.0)
	await frames()
	check(kb.buffer == "", "while the right hand holds a key, the left hand's click does nothing")
	check(vr.owner_side == "right", "the right hand still owns the pointer")
	pull("right", 0.0)
	await frames()
	check(kb.buffer == "a", "the first hand's release types its own key: '%s'" % kb.buffer)
	check(vr.owner_side == "", "and frees the pointer")
	# release with no hit: nothing is typed
	kb_point(vr, "right", "z")
	await frames()
	pull("right", 1.0)
	await frames()
	aim("right", Vector3(0.2, 1.2, -0.3), Vector3(0.2, 3.0, -0.3))
	await frames()
	pull("right", 0.0)
	await frames()
	check(kb.buffer == "a", "released with the ray pointing away: the press is cancelled, nothing typed")
	pull("right", 1.0)
	kb_point(vr, "right", "z")
	await frames()
	aim("right", Vector3(0.2, 1.2, -0.3), Vector3(5.0, 1.2, -0.3))
	await frames()
	pull("right", 0.0)
	await frames()
	check(kb.buffer == "a", "and off the keyboard's edge too")

	# -- held backspace repeats after a delay, and the release after a repeat is not one more
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "abcdefgh")
	kb_point(vr, "right", "back")
	await frames()
	pull("right", 1.0)
	await frames()
	check(kb.buffer == "abcdefgh", "backspace held: nothing yet (a key acts on release)")
	kb.tick(0.55)
	check(kb.buffer.length() <= 7, "held past 0.5 s: it starts deleting (%s)" % kb.buffer)
	kb.tick(0.25)
	var held_len: int = kb.buffer.length()
	check(held_len <= 5 and held_len >= 3, "then about ten a second (%d left)" % held_len)
	pull("right", 0.0)
	await frames()
	check(kb.buffer.length() == held_len, "the release after a repeat deletes nothing more")
	await kb_click(vr, "right", "back")
	check(kb.buffer.length() == held_len - 1, "a plain tap deletes one")

	# -- the page changing under it closes it (the field is gone)
	await kb_click(vr, "right", "a")
	menu.voice_panel.activate("tab.settings")
	await frames(3)
	check(not kb.open, "the Room page left behind: the keyboard closes, nothing committed")
	menu.voice_panel.activate("tab.room")
	await frames(3)
	ne = menu.voice_panel._controls["room.name"] # (the page was rebuilt)

	# -- closing the menu closes it and drops the edit
	await kb_click_menu(menu, "right", "room.name")
	await kb_type(vr, "right", "qq")
	check(kb.open and kb.buffer.ends_with("qq"), "open with an edit in it")
	menu.set_open(false)
	await frames(3)
	check(not kb.open and not kb.quad.visible, "closing the menu closes the keyboard")
	check(ne.text == before_text and field_dump(menu, "room.name") == before_dump, "and the edit is gone")
	menu.set_open(true)
	await frames(3)
	check(not kb.open, "reopening the menu: the keyboard stays closed")
	# -- re-summon takes the keyboard along
	await kb_click_menu(menu, "right", "room.name")
	await kb_type(vr, "right", "zq")
	var draft_before: String = kb.buffer
	w["cam"].position = Vector3(2.5, 1.6, 0.0)
	await frames(3)
	check(kb.quad.global_position.distance_to(w["cam"].global_position) < 1.0 and kb.open, "the menu coming back to the head brings the open keyboard with it")
	check(kb.buffer == draft_before and kb.field_id == "room.name" and not kb.holding(), "and it keeps the draft ('%s') with no key held" % kb.buffer)
	w["cam"].position = Vector3(0, 1.6, 0)
	menu.set_open(false)
	await frames(2)
	for n in [menu, rig, w["s"]]:
		n.queue_free()
	await frames(2)


## Point at a menu Control and click it.
func kb_click_menu(menu, side: String, id: String) -> void:
	point_at(menu, side, id)
	await frames()
	pull(side, 1.0)
	await frames()
	pull(side, 0.0)
	await frames(3)


func _desktop_no_keyboard() -> void:
	var s := _Session.new()
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	menu.settings_path = "/tmp/prim-vrkb-test-settings.json"
	root.add_child(menu)
	menu.setup(s, null)
	menu.set_open(true)
	await frames(2)
	check(menu.vr == null and not menu.voice_panel.vr_mode, "on the desktop there is no VR menu and the panel is not in VR mode")
	var ne: LineEdit = menu.voice_panel._controls["room.name"]
	check(ne.editable and ne.focus_mode == Control.FOCUS_ALL, "the desktop name field is editable with the physical keyboard, as before")
	check(menu.find_children("*Keyboard*", "", true, false).is_empty() and root.find_children("*Keyboard*", "", true, false).is_empty(), "no keyboard node exists anywhere")
	var ev := InputEventMouseButton.new()
	ev.button_index = MOUSE_BUTTON_LEFT
	ev.pressed = true
	ne.gui_input.emit(ev)
	await frames()
	check(root.find_children("*Keyboard*", "", true, false).is_empty(), "pressing the desktop field opens nothing")
	ne.text = "typed"
	ne.text_changed.emit("typed")
	check("typed" in field_dump(menu, "room.name"), "typing on the desktop reaches the tree as before")
	menu.queue_free()
	s.queue_free()
	await frames(2)


# ---- the head icon's slow drift --------------------------------------------------------------

func _drift() -> void:
	var hd = load("res://ui/hud_drift.gd") if ResourceLoader.exists("res://ui/hud_drift.gd") else null
	check(hd != null, "there is a head-locked drift helper")
	if hd == null:
		return
	var period: float = hd.PERIOD_S
	var bound: float = hd.BOUND_DEG
	var limit: float = hd.MAX_SPEED_DEG_S
	check(period >= 120.0 and period <= 900.0, "its period is a few minutes (%.0f s)" % period)
	# the icon's stroke: the microphone's cradle ring is 0.064 of the icon's side
	var stroke_deg := rad_to_deg(atan2(0.064 * 0.051, 0.5))
	var mn := Vector2(1e9, 1e9)
	var mx := Vector2(-1e9, -1e9)
	var cells := {}
	var peak := 0.0
	var worst := 0.0
	var prev: Vector2 = hd.angles(0.0)
	var t := 0.0
	var dt := 0.5
	while t <= period + 0.001:
		var a: Vector2 = hd.angles(t)
		mn = Vector2(minf(mn.x, a.x), minf(mn.y, a.y))
		mx = Vector2(maxf(mx.x, a.x), maxf(mx.y, a.y))
		worst = maxf(worst, a.length())
		cells[Vector2i(floori(a.x / stroke_deg), floori(a.y / stroke_deg))] = true
		if t > 0.0:
			peak = maxf(peak, (a - prev).length() / dt)
		prev = a
		t += dt
	var span := mx - mn
	check(span.x >= 4.0 * stroke_deg and span.y >= 4.0 * stroke_deg, "over one period it covers %.2f x %.2f degrees: at least 4 stroke widths (%.2f degrees each)" % [span.x, span.y, stroke_deg])
	check(worst <= bound and bound <= 1.5, "and never leaves the bound: %.3f of %.2f degrees" % [worst, bound])
	check(cells.size() >= 12, "the path visits %d different stroke-sized cells" % cells.size())
	check(peak < limit and limit <= 0.1, "peak angular speed %.3f degrees/s, under the stated limit %.2f" % [peak, limit])
	var closed := true
	for tt in [0.0, 13.7, 101.0, 333.3]:
		var d: float = (hd.angles(tt) - hd.angles(tt + period)).length()
		if d > 1e-6:
			closed = false
	check(closed, "the path is closed: one period later it is the same point")
	check(hd.angles(1000.0) == hd.angles(1000.0), "and deterministic for a given clock value")
	var zero := true
	for tt in [0.0, 1.0, 77.7, 200.0, 1e6]:
		if hd.angles(tt, false) != Vector2.ZERO:
			zero = false
		if hd.shift(Vector3(-0.175, -0.17, -0.5), tt, false) != Vector3(-0.175, -0.17, -0.5):
			zero = false
	check(zero, "on the desktop the offset is exactly zero")

	# the VR mute icon uses it, from a clock; the desktop icon does not move
	var w := vr_rig()
	var menu = w["menu"]
	await frames(2)
	var hud = menu.hud()
	var icon: MeshInstance3D = hud.head_icon()
	var base := Vector3(-0.175, -0.17, -0.5)
	check(hud.get("drift_t") != null, "the mute hud has a drift clock (tests set it)")
	if hud.get("drift_t") == null:
		return
	var seen := {}
	var maxdev := 0.0
	var maxr := 0.0
	var tt := 0.0
	while tt <= period:
		hud.drift_t = tt
		await frames(2)
		var p: Vector3 = icon.position
		seen[Vector2(snappedf(p.x, 0.0005), snappedf(p.y, 0.0005))] = true
		maxdev = maxf(maxdev, rad_to_deg(p.angle_to(base)))
		maxr = maxf(maxr, absf(p.length() - base.length()))
		tt += 24.0
	check(seen.size() >= 8, "the head icon really moves over a period (%d places)" % seen.size())
	check(maxdev <= bound + 0.01, "and stays within the bound of its place in view: %.3f degrees" % maxdev)
	check(maxr < 0.001, "and at the same distance from the eyes (%.4f m)" % maxr)
	hud.drift_t = 0.0
	await frames(2)
	var p0: Vector3 = icon.position
	hud.drift_t = period / 4.0
	await frames(2)
	check(icon.position.distance_to(p0) > 0.002, "a quarter period later it has moved by %.1f mm" % (icon.position.distance_to(p0) * 1000.0))
	hud.drift_t = period
	await frames(2)
	check(icon.position.distance_to(p0) < 0.0001, "a full period later it is back")
	# desktop icon: the same clock, no motion
	var s2 := _Session.new()
	root.add_child(s2)
	var dm = load("res://ui/room_menu.gd").new()
	dm.settings_path = "/tmp/prim-vrkb-test-settings.json"
	root.add_child(dm)
	dm.view_override = Vector2(1920, 1080)
	dm.setup(s2, null)
	var dh = dm.voice_panel.hud
	dh.apply({"visible": true, "opacity": 1.0, "reason": "muted", "text": "x", "kind": "mute"})
	await frames(2)
	var c0: Vector2 = dh.icon_center()
	if dh.get("drift_t") != null:
		dh.drift_t = 123.0
	await frames(2)
	check(dh.icon_center() == c0, "the desktop icon does not move with the clock")
	for n in [dm, s2, menu, w["rig"], w["s"]]:
		n.queue_free()
	await frames(2)


# ---- the keyboard, fix round -----------------------------------------------------------------

func away(side: String) -> void:
	aim(side, Vector3(0.2, 1.2, -0.3), Vector3(0.2, 3.0, -0.3))


func type_any(vr, side: String, str_: String) -> void:
	await kb_type(vr, side, str_)


func _vr_keyboard_fix() -> void:
	var w := vr_rig("choose")
	var menu = w["menu"]
	var vr = menu.vr
	var cam: Camera3D = w["cam"]
	var kb = vr.get("kb")
	if kb == null:
		check(false, "fix round: the keyboard exists")
		return
	var store := {"t": ""}
	kb.clip_get = func(): return store["t"]
	kb.clip_set = func(t): store["t"] = t
	for side in ["left", "right"]:
		pose(side, Transform3D(Basis.IDENTITY, Vector3(side == "left" and -0.2 or 0.2, 1.2, -0.3)))
		put(side, "trigger", 0.0)
	menu.set_open(true)
	await frames(3)

	# 1. a held backspace stops repeating the moment the ray is off Del
	for mode in ["misses the plane", "off the edge", "over the menu"]:
		await kb_click_menu(menu, "right", "room.name")
		await kb_click(vr, "right", "clear")
		await kb_type(vr, "right", "abcdefghijklmnop")
		kb_point(vr, "right", "back")
		await frames()
		pull("right", 1.0)
		await frames()
		kb.tick(0.6)
		var n0: int = kb.buffer.length()
		check(n0 < 16 and kb.holding(), "(%s) held Del repeats while the ray is on it (%d left)" % [mode, n0])
		if mode == "misses the plane":
			away("right")
		elif mode == "off the edge":
			aim("right", Vector3(0.2, 1.2, -0.3), Vector3(5.0, 1.2, -0.3))
		else:
			point_at(menu, "right", "tab.room")
		await frames()
		check(not kb.holding(), "(%s) repeat stops as soon as the ray leaves Del" % mode)
		kb.tick(2.0)
		check(kb.buffer.length() == n0, "(%s) and a second more deletes nothing (%d)" % [mode, kb.buffer.length()])
		pull("right", 0.0)
		await frames(2)
		check(kb.buffer.length() == n0, "(%s) the release deletes nothing either" % mode)
		kb.cancel()
		await frames()

	# 4. every RFC 3986 reserved and unreserved character can be typed, and every key is big
	var rfc := ":/?#[]@!$&'()*+,;=-._~%"
	for ch in rfc:
		check(not kb.keys_for(ch).is_empty(), "the character '%s' has a key (with Shift or without)" % ch)
	var smallest := 99.0
	for id in kb.key_ids():
		var sz: Vector2 = kb.key_world_size(id)
		smallest = minf(smallest, minf(sz.x, sz.y))
	check(smallest >= 0.04, "with every key of the layout, each is still at least 4 cm (%.1f)" % (smallest * 100.0))
	await kb_click_menu(menu, "right", "room.token")
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "~")
	check(kb.buffer == "~" and not kb.shift, "a shifted symbol is typed with Shift and the shift lets go: '%s'" % kb.buffer)
	await kb_type(vr, "right", "prim1ab")
	await kb_click(vr, "right", "enter")
	var tok_vr := field_dump(menu, "room.token")
	var te: LineEdit = menu.voice_panel._controls["room.token"]
	te.text = ""
	te.text_changed.emit("")
	te.text = "~prim1ab"
	te.text_changed.emit("~prim1ab")
	check(field_dump(menu, "room.token") == tok_vr and "~prim1ab" in tok_vr, "room address: the commit equals the desktop path")
	te.text = ""
	te.text_changed.emit("")

	# 3. a field opens on a completed click only
	await kb_click_menu(menu, "right", "room.name")
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "zz")
	point_at(menu, "right", "room.token")
	await frames()
	pull("right", 1.0)
	await frames()
	away("right")
	await frames()
	pull("right", 0.0)
	await frames(3)
	check(kb.open and kb.field_id == "room.name" and kb.buffer == "zz", "a cancelled click on another field leaves the draft alone (field %s, '%s')" % [kb.field_id, kb.buffer])
	point_at(menu, "right", "room.token")
	await frames()
	pull("right", 1.0)
	await frames()
	check(kb.field_id == "room.name" and kb.buffer == "zz", "the press alone changes nothing")
	pull("right", 0.0)
	await frames(3)
	check(kb.field_id == "room.token" and kb.buffer == te.text, "a completed click on another field opens that one (the first draft is dropped)")
	kb.cancel()

	# 7. paste takes the first non-empty line and says so; delete removes a whole character
	store["t"] = "\n  https://a.example/\r\nhttps://b.example/\n"
	await kb_click_menu(menu, "right", "room.name")
	await kb_click(vr, "right", "clear")
	await kb_click(vr, "right", "paste")
	check(kb.buffer == "https://a.example/", "Paste with several lines takes the first one: '%s'" % kb.buffer)
	check("first line" in kb.hint_text(), "and the keyboard says so: '%s'" % kb.hint_text())
	await kb_click(vr, "right", "clear")
	store["t"] = "e" + String.chr(0x301)
	await kb_click(vr, "right", "paste")
	await kb_click(vr, "right", "back")
	check(kb.buffer == "", "Del removes a letter with its accent in one press (%d left)" % kb.buffer.length())
	store["t"] = "a" + String.chr(0x1F468) + String.chr(0x200D) + String.chr(0x1F469)
	await kb_click(vr, "right", "paste")
	await kb_click(vr, "right", "back")
	check(kb.buffer == "a", "and a joined emoji whole (%d left)" % kb.buffer.length())
	# a long paste does not stall the UI, and the line shows the end with the caret, unclipped
	await kb_click(vr, "right", "clear")
	store["t"] = "x".repeat(20000)
	await kb_click(vr, "right", "paste")
	var t0 := Time.get_ticks_usec()
	var shown: String = kb._fit(kb.line_text())
	var ms := (Time.get_ticks_usec() - t0) / 1000.0
	check(ms < 50.0, "fitting a 20000-character line took %.1f ms" % ms)
	check(shown.ends_with("|") and kb.line_fits(), "the rendered line ends with the caret and fits its box")
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "short")
	check(kb.line_fits() and kb.rendered_line() == "short|", "a short line is shown whole: '%s'" % kb.rendered_line())
	kb.cancel()

	# 5. crouched, looking down: the keyboard stays above the floor
	menu.set_open(false)
	await frames(2)
	cam.position = Vector3(0, 0.7, 0)
	cam.rotation = Vector3(deg_to_rad(-70.0), 0, 0)
	menu.set_open(true)
	await frames(3)
	await kb_click_menu(menu, "right", "room.name")
	check(kb.open, "(crouched) the keyboard opens")
	var kq: Transform3D = kb.quad.global_transform
	var kqs: Vector2 = (kb.quad.mesh as QuadMesh).size
	var low := 99.0
	for sx in [-0.5, 0.5]:
		low = minf(low, (kq * Vector3(kqs.x * sx, -kqs.y / 2.0, 0)).y)
	check(low >= 0.04, "(crouched) the keyboard's bottom corners are %.2f m above the floor" % low)
	var mq: Transform3D = vr.quad.global_transform
	var mqs: Vector2 = (vr.quad.mesh as QuadMesh).size
	var gap: float = (mq.affine_inverse() * (kq * Vector3(0, kqs.y / 2.0, 0))).y + mqs.y / 2.0
	check(gap < 0.001, "(crouched) it still does not overlap the menu")
	cam.position = Vector3(0, 1.6, 0)
	cam.rotation = Vector3.ZERO
	menu.set_open(false)
	await frames(2)
	for victim in [menu, w["rig"], w["s"]]:
		victim.queue_free()
	await frames(2)

	# 6. the drift follows a steady clock: a step of the wall clock does not move the icon
	var MH = load("res://ui/mute_hud.gd")
	if not ("wall_clock" in MH):
		check(false, "the mute hud reads its clocks through seams (wall_clock, ticks_msec)")
		return
	var wall := {"t": 1000.0}
	var ticks := {"ms": 5000}
	MH.wall_clock = func(): return wall["t"]
	MH.ticks_msec = func(): return ticks["ms"]
	var w2 := vr_rig()
	await frames(2)
	var hud = w2["menu"].hud()
	var icon: MeshInstance3D = hud.head_icon()
	var base := Vector3(-0.175, -0.17, -0.5)
	var hd = load("res://ui/hud_drift.gd")
	ticks["ms"] = 15000
	await frames(2)
	check(icon.position.distance_to(hd.shift(base, 1010.0)) < 1e-5, "10 s after the start it is where the path says for start + 10 s")
	wall["t"] = 99999.0
	await frames(2)
	check(icon.position.distance_to(hd.shift(base, 1010.0)) < 1e-5, "the wall clock jumping a day does not move it")
	wall["t"] = 5.0
	ticks["ms"] = 16000
	await frames(2)
	check(icon.position.distance_to(hd.shift(base, 1011.0)) < 1e-5, "nor going backwards; one more second of steady time moves it by the path's own step")
	MH.wall_clock = func(): return Time.get_unix_time_from_system()
	MH.ticks_msec = func(): return Time.get_ticks_msec()
	for victim in [w2["menu"], w2["rig"], w2["s"]]:
		victim.queue_free()
	await frames(2)


## The layout is an ANSI PC keyboard's main block: where a key starts and how wide it is, in key units from the block's left
## edge, for the keys a touch typist finds by position; the shifted characters; Caps; the caret keys; Tab.
func _vr_keyboard_layout() -> void:
	var w := vr_rig("choose")
	var menu = w["menu"]
	var vr = menu.vr
	var kb = vr.get("kb")
	if kb == null:
		check(false, "layout: the keyboard exists")
		return
	for side in ["left", "right"]:
		pose(side, Transform3D(Basis.IDENTITY, Vector3(side == "left" and -0.2 or 0.2, 1.2, -0.3)))
		put(side, "trigger", 0.0)
	menu.set_open(true)
	await frames(3)
	await kb_click_menu(menu, "right", "room.name")
	check(kb.open, "layout: the keyboard is open")
	var unit: float = kb.UNIT * kb.PX_PER_UNIT
	var left: float = kb.LEFT * kb.PX_PER_UNIT
	var top: float = kb.ROWS_TOP * kb.PX_PER_UNIT
	# [key, row, start unit, width in units]
	var want := [
		["`", 0, 0.0, 1.0], ["1", 0, 1.0, 1.0], ["0", 0, 10.0, 1.0], ["-", 0, 11.0, 1.0], ["=", 0, 12.0, 1.0], ["back", 0, 13.0, 2.0],
		["tab", 1, 0.0, 1.5], ["q", 1, 1.5, 1.0], ["p", 1, 10.5, 1.0], ["[", 1, 11.5, 1.0], ["]", 1, 12.5, 1.0], ["\\", 1, 13.5, 1.5],
		["caps", 2, 0.0, 1.75], ["a", 2, 1.75, 1.0], ["l", 2, 9.75, 1.0], [";", 2, 10.75, 1.0], ["'", 2, 11.75, 1.0], ["enter", 2, 12.75, 2.25],
		["shift", 3, 0.0, 2.25], ["z", 3, 2.25, 1.0], ["m", 3, 8.25, 1.0], [",", 3, 9.25, 1.0], [".", 3, 10.25, 1.0], ["/", 3, 11.25, 1.0], ["shift_r", 3, 12.25, 2.75],
		["space", 4, 3.75, 6.25], ["up", 3, 16.5, 1.0], ["left", 4, 15.5, 1.0], ["down", 4, 16.5, 1.0], ["right", 4, 17.5, 1.0]]
	for k in want:
		var c: Control = kb.key_control(k[0])
		if c == null:
			check(false, "layout: key '%s' exists" % k[0])
			continue
		var x: float = (c.position.x - left) / unit
		var wd: float = (c.size.x + kb.GAP * kb.PX_PER_UNIT) / unit
		var row: float = (c.position.y - top) / unit
		check(absf(x - k[2]) < 0.01 and absf(wd - k[3]) < 0.01 and absf(row - k[1]) < 0.01,
			"layout: '%s' is in row %d at %.2f, %.2f wide (as a standard keyboard; found row %.0f at %.2f, %.2f wide)" % [k[0], k[1], k[2], k[3], row, x, wd])
	for id in ["back", "\\", "enter", "shift_r"]:
		var c2: Control = kb.key_control(id)
		check(absf((c2.position.x + c2.size.x + kb.GAP * kb.PX_PER_UNIT - left) / unit - 15.0) < 0.01, "layout: '%s' ends the main block's right edge" % id)
	# the keys this panel adds sit right of the block, never inside it
	for id in ["copy", "paste", "clear", "cancel"]:
		var c3: Control = kb.key_control(id)
		check((c3.position.x - left) / unit >= 15.5 - 0.01, "layout: '%s' is right of the main block" % id)

	# shifted characters: the number row
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "1234567890")
	check(kb.buffer == "1234567890", "layout: the number row types digits: '%s'" % kb.buffer)
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "!@#$%^&*()_+{}|:\"<>?~")
	check(kb.buffer == "!@#$%^&*()_+{}|:\"<>?~", "layout: every shifted symbol of a US keyboard types with Shift ('%s')" % kb.buffer)
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "`-=[]\\;',./")
	check(kb.buffer == "`-=[]\\;',./", "layout: the unshifted ones as they are ('%s')" % kb.buffer)
	check(kb.key_label("1") == "1" and str(kb.key_control("1").text) == "!\n1", "layout: a number key shows its shifted character over its plain one ('%s')" % str(kb.key_control("1").text).replace("\n", "/"))

	# either Shift key, one-shot; Caps locks letters; Shift under Caps gives lower case
	await kb_click(vr, "right", "clear")
	await kb_click(vr, "right", "shift_r")
	check(kb.shift, "layout: the right Shift lights up too")
	await kb_click(vr, "right", "q")
	check(kb.buffer == "Q" and not kb.shift, "layout: the right Shift makes a capital and lets go")
	await kb_click(vr, "right", "caps")
	check(kb.caps and kb.key_label("a") == "A", "layout: Caps shows capitals")
	await kb_type(vr, "right", "ab")
	check(kb.buffer == "QAB" and kb.caps, "layout: Caps stays on ('%s')" % kb.buffer)
	await kb_click(vr, "right", "shift")
	await kb_click(vr, "right", "c")
	check(kb.buffer == "QABc", "layout: Shift under Caps gives a lower-case letter ('%s')" % kb.buffer)
	await kb_click(vr, "right", "4")
	check(kb.buffer == "QABc4", "layout: Caps does not touch digits")
	await kb_click(vr, "right", "caps")
	check(not kb.caps, "layout: Caps again turns it off")

	# Tab does nothing in a single line
	var before: String = kb.buffer
	await kb_click(vr, "right", "tab")
	check(kb.buffer == before and kb.open, "layout: Tab changes nothing and closes nothing")

	# the caret keys
	await kb_click(vr, "right", "clear")
	await kb_type(vr, "right", "abcd")
	await kb_click(vr, "right", "left")
	await kb_click(vr, "right", "left")
	check(kb.caret == 2 and kb.line_text() == "ab|cd", "layout: Left twice puts the caret between b and c ('%s')" % kb.line_text())
	await kb_type(vr, "right", "X")
	check(kb.buffer == "abXcd" and kb.caret == 3, "layout: a typed character goes in at the caret ('%s')" % kb.buffer)
	await kb_click(vr, "right", "back")
	check(kb.buffer == "abcd" and kb.caret == 2, "layout: Backspace removes the character before the caret ('%s')" % kb.buffer)
	await kb_click(vr, "right", "up")
	check(kb.caret == 0, "layout: Up goes to the start")
	await kb_click(vr, "right", "back")
	check(kb.buffer == "abcd", "layout: Backspace at the start does nothing")
	await kb_click(vr, "right", "left")
	check(kb.caret == 0, "layout: Left at the start stays")
	await kb_click(vr, "right", "down")
	check(kb.caret == 4, "layout: Down goes to the end")
	await kb_click(vr, "right", "right")
	check(kb.caret == 4, "layout: Right at the end stays")
	await kb_click(vr, "right", "left")
	await kb_click(vr, "right", "space")
	check(kb.buffer == "abc d", "layout: space goes in at the caret ('%s')" % kb.buffer)
	var store := {"t": "ZZ"}
	kb.clip_get = func(): return store["t"]
	kb.clip_set = func(t): store["t"] = t
	await kb_click(vr, "right", "paste")
	check(kb.buffer == "abc ZZd", "layout: Paste goes in at the caret ('%s')" % kb.buffer)
	await kb_click(vr, "right", "enter")
	check(not kb.open, "layout: Enter commits")
	await frames(2)
	var after_commit: String = (menu.voice_panel._controls["room.name"] as LineEdit).text
	check(after_commit == "abc ZZd", "layout: and the field has the text as typed ('%s')" % after_commit)
	for victim in [menu, w["rig"], w["s"]]:
		victim.queue_free()
	await frames(2)

func _vr_keyboard_media() -> void:
	var w := vr_rig("in_room", true)
	var menu = w["menu"]
	var vr = menu.vr
	var kb = vr.get("kb")
	if kb == null:
		check(false, "media: the keyboard exists")
		return
	var store := {"t": ""}
	kb.clip_get = func(): return store["t"]
	kb.clip_set = func(t): store["t"] = t
	for side in ["left", "right"]:
		pose(side, Transform3D(Basis.IDENTITY, Vector3(side == "left" and -0.2 or 0.2, 1.2, -0.3)))
		put(side, "trigger", 0.0)
	menu.set_open(true)
	await frames(3)
	# 2. a long value is never changed by opening it, copying it or pressing Enter
	menu.voice_panel.activate("tab.theater")
	await frames(3)
	var long := "https://cdn.example.org/v/clip.mp4?sig=" + "a1B2".repeat(400) + "&exp=17"
	check(long.length() > 1024, "(the test URL is %d characters)" % long.length())
	check(menu.voice_panel.commit_field("theater.source", long), "the long URL is in the media field")
	var dump_long := field_dump(menu, "theater.source")
	await kb_click_menu(menu, "right", "theater.source")
	check(kb.open and kb.buffer == long, "opening it: the draft is the whole value (%d of %d)" % [kb.buffer.length(), long.length()])
	await kb_click(vr, "right", "copy")
	check(store["t"] == long, "Copy gives the whole value")
	await kb_click(vr, "right", "enter")
	check(field_dump(menu, "theater.source") == dump_long, "Enter on an untouched long value leaves the tree exactly as it was")
	await kb_click_menu(menu, "right", "theater.source")
	await kb_click(vr, "right", "clear")
	await kb_click(vr, "right", "paste")
	check(kb.buffer == long, "Paste of the long value is not cut (%d)" % kb.buffer.length())
	kb.cancel()
	# the media URL typed through the keyboard reaches the tree as the desktop path does
	var ml: LineEdit = menu.voice_panel._controls["theater.source"]
	await kb_click_menu(menu, "right", "theater.source")
	await kb_click(vr, "right", "clear")
	await type_any(vr, "right", "http://[::1]:8080/a+b?c=d")
	check(kb.buffer == "http://[::1]:8080/a+b?c=d", "an IPv6 literal with a plus is typed with the keys: '%s'" % kb.buffer)
	await kb_click(vr, "right", "enter")
	var vr_media := field_dump(menu, "theater.source")
	ml.text = ""
	ml.text_changed.emit("")
	ml.text = "http://[::1]:8080/a+b?c=d"
	ml.text_changed.emit("http://[::1]:8080/a+b?c=d")
	check(field_dump(menu, "theater.source") == vr_media and "[::1]" in vr_media, "media URL: the commit equals the desktop path")
	ml.text = ""
	ml.text_changed.emit("")

	for victim in [menu, w["rig"], w["s"]]:
		victim.queue_free()
	await frames(2)
