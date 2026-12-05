# Headless checks for the VR basics round: the menu in the headset (laser, trigger, B/Y, sliders,
# fields, mute on A/X), the mute icon (desktop and head), the sticks (walk, snap turn about the
# head), and the desktop menu's size.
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
		check(absf(r.size.x / sz.x - 0.63) < 0.012, "%dx%d: and about 63%% of the width: %.3f" % [sz.x, sz.y, r.size.x / sz.x])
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
		check(absf(row.size.y - 48.0 * h1080) <= 3.0 * h1080, "%dx%d: a row is about Basis's 48 px at 1080 (%.1f px)" % [sz.x, sz.y, row.size.y])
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

	# -- B/Y on the left controller toggles it, on release
	put("left", "by_button", true)
	await frames()
	check(not menu.open, "the left B/Y button pressed: not yet (it toggles on release)")
	put("left", "by_button", false)
	await frames()
	check(menu.open and vr.quad.visible, "released: the menu opens")
	await tap("right", "by_button")
	await frames()
	check(menu.open, "the right controller's B button does nothing")
	# -- where it opens: 0.6 m ahead, facing the head, fixed
	var head: Vector3 = cam.global_position
	var qpos: Vector3 = vr.quad.global_position
	check(absf(qpos.distance_to(head) - 0.6) < 0.01, "opens 0.6 m from the head: %.3f" % qpos.distance_to(head))
	var fwd: Vector3 = -cam.global_basis.z
	check(((qpos - head).normalized()).dot(fwd) > 0.99, "straight ahead of a level head")
	check(vr.quad.global_basis.z.dot((head - qpos).normalized()) > 0.99, "facing the head")
	var qs: Vector2 = (vr.quad.mesh as QuadMesh).size
	check(absf(qs.x - 0.75) < 0.001 and absf(qs.y - 0.509) < 0.003, "0.75 x 0.51 m: %s" % qs)
	check(vr.viewport.size.x >= 1500, "the texture is sharp enough: %s" % vr.viewport.size)
	cam.position = Vector3(0.3, 1.6, 0.2)
	await frames()
	check(vr.quad.global_position.is_equal_approx(qpos), "a head movement of half a metre does not move it (it is fixed in the room)")
	cam.position = Vector3(2.0, 1.6, 0.0)
	await frames()
	check(absf(vr.quad.global_position.distance_to(cam.global_position) - 0.6) < 0.01, "a head 2 m away: it comes back to 0.6 m")
	cam.position = Vector3(0, 1.6, 0)
	await frames()
	# -- the pitch cap, looking steeply down and up
	await tap("left", "by_button")
	await frames()
	check(not menu.open and not vr.quad.visible, "B/Y again closes it")
	cam.rotation = Vector3(deg_to_rad(-70.0), 0, 0)
	put("left", "by_button", true)
	await frames()
	put("left", "by_button", false)
	await frames()
	var dirv: Vector3 = (vr.quad.global_position - cam.global_position).normalized()
	check(absf(rad_to_deg(asin(dirv.y)) + 30.0) < 0.6, "head looking 70 degrees down: it opens only 30 degrees down (%.1f)" % rad_to_deg(asin(dirv.y)))
	cam.rotation = Vector3(deg_to_rad(-10.0), deg_to_rad(90.0), 0)
	await tap("left", "by_button")
	await frames()
	await tap("left", "by_button")
	await frames()
	dirv = (vr.quad.global_position - cam.global_position).normalized()
	check(absf(rad_to_deg(asin(dirv.y)) + 10.0) < 0.6 and dirv.dot(-cam.global_basis.z) > 0.99, "a head turned 90 degrees and tilted 10 down: it opens where the head looks")
	cam.rotation = Vector3.ZERO
	await tap("left", "by_button")
	await frames()
	await tap("left", "by_button")
	await frames()

	# -- the laser: it hits the right Control, and the trigger clicks it
	check(menu.open and tab_of(menu) == "room", "open on the Room page")
	var want := point_at(menu, "right", "tab.volumes")
	await frames()
	var rh = vr.hands["right"]
	check(rh.hit and rh.px.distance_to(want) < 1.5, "the ray's hit maps to the Volumes tab: %s vs %s" % [rh.px, want])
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
	check(not rh.down and tab_of(menu) == "volumes", "below 0.4: released, and the Volumes tab opened (page: %s)" % tab_of(menu))
	# either hand: the left hand clicks the Your voice tab
	point_at(menu, "left", "tab.own")
	await frames()
	pull("left", 1.0)
	await frames()
	pull("left", 0.0)
	await frames()
	check(tab_of(menu) == "own", "the left hand's laser clicks too: %s" % tab_of(menu))
	# a press that starts off the menu does not click what it is dragged onto
	aim("right", Vector3(0.5, 1.4, -0.2), Vector3(2, 1.4, -3))
	await frames()
	pull("right", 1.0)
	await frames()
	point_at(menu, "right", "tab.room")
	await frames()
	pull("right", 0.0)
	await frames()
	check(tab_of(menu) == "own", "a trigger pulled off the menu and released on a tab does not click it")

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

	# -- text fields are not usable, and say so
	point_at(menu, "right", "tab.room")
	await frames()
	pull("right", 1.0)
	await frames()
	pull("right", 0.0)
	await frames()
	var ne: LineEdit = menu.voice_panel._controls["room.name"]
	check(not ne.editable and ne.focus_mode == Control.FOCUS_NONE, "the name field is not editable in the headset")
	point_at(menu, "right", "room.name")
	await frames()
	pull("right", 1.0)
	await frames()
	pull("right", 0.0)
	await frames()
	await frames()
	var note := ""
	for l in menu.voice_panel.dump():
		if l.begins_with("notice.action|") or l.begins_with("notice.voice|"):
			note += l
	check("not available in VR" in note, "pressing it says so in the notice slot: %s" % note.substr(0, 120))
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
	check(icon.position.is_equal_approx(Vector3(-0.175, -0.17, -0.5)), "17.5 cm left, 17 cm down, 50 cm ahead: %s" % icon.position)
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
	check(absf(qd - 0.6) < 0.02, "and the menu came along with the play space (still %.2f m away)" % qd)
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
