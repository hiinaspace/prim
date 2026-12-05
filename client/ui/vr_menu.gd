extends Node3D
## The menu in the headset: the same VoicePanel Controls and pages as on the desktop, drawn into a
## SubViewport and shown on a quad in the room, with a laser pointer from either hand. It also owns
## the two controller buttons that are about the menu and the microphone.
##
## Buttons (left controller): releasing B/Y toggles the menu; releasing A/X toggles the microphone,
## unless that hand's laser is on the menu (then the press is the menu's business and the
## microphone is left alone).
##
## Where it sits: when it opens it appears 0.6 m ahead of the head, facing the head, no more than 30
## degrees above or below the head's own height, then stays where it is in the play space (it is a
## child of the XR origin, so a turn or a walk with the sticks takes it along but a head movement
## does not). If the head ends up further than 1.5 m away (walked away for real), it comes back
## to the head. 0.75 x 0.51 m. The numbers are Basis's (reports/prim-architecture-2026-11/tactical/
## basis-ui-conventions.md), the code is ours.
##
## Pointer: a ray from each hand's aim pose, drawn as a thin line, with a dot where it meets the
## menu. The trigger is the click: pressed at 0.5, released at 0.4. It becomes mouse motion and the
## left button for the SubViewport (`push_input`), so every Control behaves as it does under a mouse,
## and a slider drags: while the trigger is held the pointer keeps following the ray (clamped to the
## panel's edge), as a mouse that is held down does. One hand is in charge at a time: the one holding
## the trigger, else the one that was, else whichever points at the menu.
##
## Text entry: there is no keyboard in the headset yet. The text fields are read-only here and say
## so when pressed (voice_panel.gd, `vr_mode`).

const DIST := 0.6 # metres ahead of the head when it opens
const MAX_PITCH := deg_to_rad(30.0) # how far above or below the head's height it may open
const RESUMMON := 1.5 # metres of head distance after which it comes back
const WIDTH_M := 0.75
const PX_PER_UNIT := 2.0 # texture pixels per logical unit of the panel (about 2140 px per metre)
const PRESS := 0.5
const RELEASE := 0.4
const MAX_RAY := 120.0
const STUB := 0.6 # the laser's length when it points at nothing

class Hand:
	extends RefCounted
	var side := ""
	var down := false # the trigger, with hysteresis
	var hit := false # the ray meets the menu's front (inside the panel)
	var px := Vector2.ZERO # where on the panel, in texture pixels
	var t := 0.0 # distance along the ray
	var captured := false # the trigger went down on the menu and is still down
	var by_prev := false
	var ax_prev := false
	var ax_blocked := false
	var laser: MeshInstance3D
	var dot: MeshInstance3D

var rig # main.gd (or a test's stand-in): xr_origin, xr_camera, hand_nodes
var panel # VoicePanel
var menu_owner # RoomMenu
var viewport: SubViewport
var quad: MeshInstance3D
var open := false
var hands := {"left": Hand.new(), "right": Hand.new()}
var active := "" # the hand whose pointer drives the Controls
var summons := 0 # how many times it has been placed (tests)
var _last_px := Vector2(-1, -1)


func setup(r, p, owner_menu) -> void:
	rig = r
	panel = p
	menu_owner = owner_menu
	name = "VrMenu"
	var logical: Vector2 = panel.logical_size
	if logical.x <= 0.0:
		logical = Vector2(804, 546)
	viewport = SubViewport.new()
	viewport.name = "MenuViewport"
	viewport.size = Vector2i(roundi(logical.x * PX_PER_UNIT), roundi(logical.y * PX_PER_UNIT))
	viewport.transparent_bg = false
	viewport.disable_3d = true
	viewport.gui_embed_subwindows = true
	viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	add_child(viewport)
	panel.vr_mode = true
	panel.position = Vector2.ZERO
	viewport.add_child(panel)
	panel.set_ui_scale(PX_PER_UNIT)
	var q := QuadMesh.new()
	q.size = Vector2(WIDTH_M, WIDTH_M * logical.y / logical.x)
	quad = MeshInstance3D.new()
	quad.name = "MenuQuad"
	quad.mesh = q
	var m := StandardMaterial3D.new()
	m.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	m.albedo_texture = viewport.get_texture()
	m.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR_WITH_MIPMAPS_ANISOTROPIC
	quad.material_override = m
	quad.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	quad.visible = false
	add_child(quad)
	for side in hands:
		var h: Hand = hands[side]
		h.side = side
		h.laser = _glow_mesh(BoxMesh.new(), Color(0.55, 0.8, 1.0, 0.85))
		(h.laser.mesh as BoxMesh).size = Vector3(0.004, 0.004, 1.0)
		h.laser.name = "Laser_" + side
		h.dot = _glow_mesh(SphereMesh.new(), Color(1, 1, 1, 0.95))
		(h.dot.mesh as SphereMesh).radius = 0.007
		(h.dot.mesh as SphereMesh).height = 0.014
		h.dot.name = "Dot_" + side
		add_child(h.laser)
		add_child(h.dot)


func _glow_mesh(mesh: Mesh, color: Color) -> MeshInstance3D:
	var mi := MeshInstance3D.new()
	mi.mesh = mesh
	var m := StandardMaterial3D.new()
	m.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	m.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA
	m.albedo_color = color
	mi.material_override = m
	mi.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	mi.visible = false
	return mi


func set_open(on: bool) -> void:
	if on == open:
		return
	open = on
	quad.visible = on
	viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS if on else SubViewport.UPDATE_DISABLED
	if on:
		summon()
	else:
		for side in hands:
			var h: Hand = hands[side]
			if h.captured:
				_send_button(_last_px, false)
			h.captured = false
			h.hit = false
			h.laser.visible = false
			h.dot.visible = false
		active = ""


func toggle() -> void:
	menu_owner.set_open(not open)


## Put the menu 0.6 m ahead of the head (in the play space's own coordinates), facing it, at most
## 30 degrees above or below the head's height.
func summon() -> void:
	var origin: Node3D = get_parent()
	var inv := origin.global_transform.affine_inverse()
	var cam: Node3D = rig.xr_camera
	var head: Vector3 = inv * cam.global_position
	var f: Vector3 = inv.basis * (-cam.global_basis.z)
	var flat := Vector3(f.x, 0.0, f.z)
	if flat.length() < 0.2:
		# looking nearly straight up or down: "ahead" is where the top of the head points
		var u: Vector3 = inv.basis * cam.global_basis.y
		flat = Vector3(u.x, 0.0, u.z) * (1.0 if f.y < 0.0 else -1.0)
	flat = flat.normalized() if flat.length() > 0.001 else Vector3.FORWARD
	var pitch := clampf(asin(clampf(f.normalized().y, -1.0, 1.0)), -MAX_PITCH, MAX_PITCH)
	var dir := flat * cos(pitch) + Vector3.UP * sin(pitch)
	var pos := head + dir * DIST
	var z := (head - pos).normalized()
	var x := Vector3.UP.cross(z).normalized()
	var y := z.cross(x)
	quad.transform = Transform3D(Basis(x, y, z), pos)
	summons += 1


## Where a ray from `origin` along `dir` (world space) meets the menu's front: {} when it does not
## (parallel, from behind, or the quad is off), else {t, inside, px, point}. `px` is in the
## texture's pixels (and may lie outside it when `inside` is false).
func ray_hit(origin: Vector3, dir: Vector3) -> Dictionary:
	var inv := quad.global_transform.affine_inverse()
	var o := inv * origin
	var d := inv.basis * dir
	if d.z >= -0.000001:
		return {}
	var t := -o.z / d.z
	if t < 0.0 or t > MAX_RAY:
		return {}
	var p := o + d * t
	var size: Vector2 = (quad.mesh as QuadMesh).size
	var u := p.x / size.x + 0.5
	var v := 0.5 - p.y / size.y
	return {"t": t, "inside": u >= 0.0 and u <= 1.0 and v >= 0.0 and v <= 1.0,
		"px": Vector2(u * viewport.size.x, v * viewport.size.y), "point": origin + dir * t}


func _process(_dt: float) -> void:
	if rig == null or rig.xr_camera == null:
		return
	if open:
		var origin: Node3D = get_parent()
		var head: Vector3 = origin.global_transform.affine_inverse() * rig.xr_camera.global_position
		if head.distance_to(quad.position) > RESUMMON:
			summon()
	_pointers()
	_buttons()


func _node(side: String) -> XRController3D:
	return rig.hand_nodes.get(side)


func _pointers() -> void:
	var pressed_now := []
	var released_now := []
	for side in hands:
		var h: Hand = hands[side]
		var node := _node(side)
		h.hit = false
		var tracked := open and node != null and node.get_has_tracking_data()
		var trig := node.get_float("trigger") if node != null else 0.0
		var was := h.down
		if not h.down and trig >= PRESS:
			h.down = true
		elif h.down and trig <= RELEASE:
			h.down = false
		h.laser.visible = tracked
		h.dot.visible = false
		if not tracked:
			if was and not h.down and h.captured:
				released_now.append(side)
			continue
		var tf := node.global_transform
		var dir := -tf.basis.z
		var r := ray_hit(tf.origin, dir)
		var length := STUB
		if not r.is_empty():
			h.hit = r["inside"]
			h.px = r["px"]
			h.t = r["t"]
			length = r["t"] if r["inside"] else minf(r["t"], STUB)
			if h.hit:
				h.dot.visible = true
				var n: Vector3 = quad.global_basis.z
				h.dot.global_position = r["point"] + n * 0.004
		_place_laser(h, tf.origin, dir, length)
		if h.down and not was and h.hit:
			pressed_now.append(side)
		if was and not h.down and h.captured:
			released_now.append(side)
	if not open:
		return
	# who is in charge: a hand holding the trigger on the menu, else the last one, else a pointing one
	for side in pressed_now:
		active = side
		hands[side].captured = true
	var cur: Hand = hands.get(active)
	if cur == null or not (cur.captured or cur.hit):
		active = ""
		for side in ["right", "left"]:
			if hands[side].hit:
				active = side
				break
		cur = hands.get(active)
	if cur == null:
		return
	var px := _clamped(cur)
	if px != _last_px or cur.captured:
		_send_motion(px, cur.captured)
	if pressed_now.has(active):
		_send_button(px, true)
	for side in released_now:
		if side == active or hands[side].captured:
			_send_button(px, false)
		hands[side].captured = false


func _clamped(h: Hand) -> Vector2:
	var s := Vector2(viewport.size)
	return Vector2(clampf(h.px.x, 0.0, s.x - 1.0), clampf(h.px.y, 0.0, s.y - 1.0))


func _place_laser(h: Hand, origin: Vector3, dir: Vector3, length: float) -> void:
	var up := Vector3.UP if absf(dir.y) < 0.99 else Vector3.RIGHT
	var b := Basis.looking_at(dir, up).scaled(Vector3(1, 1, length))
	h.laser.global_transform = Transform3D(b, origin + dir * length * 0.5)


func _send_motion(px: Vector2, held: bool) -> void:
	var ev := InputEventMouseMotion.new()
	ev.position = px
	ev.global_position = px
	ev.relative = px - _last_px if _last_px.x >= 0.0 else Vector2.ZERO
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if held else 0
	_last_px = px
	viewport.push_input(ev, true)


func _send_button(px: Vector2, pressed: bool) -> void:
	var ev := InputEventMouseButton.new()
	ev.position = px
	ev.global_position = px
	ev.button_index = MOUSE_BUTTON_LEFT
	ev.pressed = pressed
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
	viewport.push_input(ev, true)


## The left controller's two buttons.
func _buttons() -> void:
	var node := _node("left")
	var h: Hand = hands["left"]
	if node == null:
		return
	var by := node.is_button_pressed("by_button")
	if h.by_prev and not by:
		toggle()
	h.by_prev = by
	var ax := node.is_button_pressed("ax_button")
	if ax and not h.ax_prev:
		h.ax_blocked = open and h.hit # pressed while pointing at the menu: not the microphone's
	if h.ax_prev and not ax:
		if not h.ax_blocked and not (open and h.hit):
			panel.toggle_mic()
		h.ax_blocked = false
	h.ax_prev = ax
