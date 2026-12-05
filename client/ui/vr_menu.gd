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
## to the head. 0.75 x 0.51 m. The numbers follow what Basis's headset menu is known to use; the
## code is ours.
##
## Pointer: a ray from each hand's aim pose, drawn as a thin line, with a dot where it meets the
## menu. The trigger is the click: pressed at 0.5, released at 0.4. It becomes mouse motion and the
## left button for the SubViewport (`push_input`), so every Control behaves as it does under a mouse,
## and a slider drags: while the trigger is held the pointer keeps following the ray (clamped to the
## panel's edge), as a mouse that is held down does. One hand owns the pointer from its press to
## its release (the other hand's trigger does nothing meanwhile); the release lands where the owning
## hand points, or is cancelled (pointer taken off the panel first) when that is off the menu or the
## ray points away. With no press held, the hand that points at the menu (right first) hovers.
##
## Menu against walls: the quad, the beam and the dot are drawn without a depth test, so a wall
## nearer than 0.6 m cannot hide a menu that the laser can still click.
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
const OUTSIDE := Vector2(-4096, -4096) # a pointer position off the panel

class Hand:
	extends RefCounted
	var side := ""
	var down := false # the trigger, with hysteresis
	var hit := false # the ray meets the menu's front (inside the panel)
	var px := Vector2.ZERO # where on the panel, in texture pixels
	var t := 0.0 # distance along the ray
	var captured := false # the trigger went down on the menu and is still down
	var tracked := false
	var valid := false # the ray meets the menu's plane in front of the hand (inside the panel or not)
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
var owner_side := "" # the hand holding a press (from press to release)
var _hovering := false
var summons := 0 # how many times it has been placed (tests)
var _last_px := Vector2(-1, -1)


func setup(r, p, owner_menu) -> void:
	rig = r
	panel = p
	menu_owner = owner_menu
	name = "VrMenu"
	var logical: Vector2 = panel.logical_size
	if logical.x <= 0.0:
		logical = Vector2(830, 564)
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
	# A viewport texture has no mip chain, so plain bilinear (a mip filter would sample nothing
	# extra). The panel is drawn at 2 texture pixels per logical unit to keep it near 1:1 or a little
	# above the headset's resolution at 0.6 m.
	m.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR
	# Drawn on top of the world: a wall closer than the menu would otherwise hide a quad that the
	# laser can still hit. The beam and the dot go on top of the quad.
	m.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA
	m.no_depth_test = true
	m.render_priority = 10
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
	m.no_depth_test = true
	m.render_priority = 11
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
		if owner_side != "":
			_cancel()
		_hovering = false
		for side in hands:
			var h: Hand = hands[side]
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
	# 1. each hand: trigger with hysteresis, and where its ray meets the menu
	var edges := {}
	for side in hands:
		var h: Hand = hands[side]
		var node := _node(side)
		var tracked := open and node != null and node.get_has_tracking_data()
		var trig := node.get_float("trigger") if node != null else 0.0
		var was := h.down
		if not h.down and trig >= PRESS:
			h.down = true
		elif h.down and trig <= RELEASE:
			h.down = false
		edges[side] = [h.down and not was, was and not h.down]
		h.tracked = tracked
		h.hit = false
		h.valid = false
		h.laser.visible = tracked
		h.dot.visible = false
		if not tracked:
			continue
		var tf := node.global_transform
		var dir := -tf.basis.z
		var r := ray_hit(tf.origin, dir)
		var length := STUB
		if not r.is_empty():
			h.valid = true
			h.hit = r["inside"]
			h.px = r["px"]
			h.t = r["t"]
			length = r["t"] if r["inside"] else minf(r["t"], STUB)
			if h.hit:
				h.dot.visible = true
				var n: Vector3 = quad.global_basis.z
				h.dot.global_position = r["point"] + n * 0.004
		_place_laser(h, tf.origin, dir, length)
	if not open:
		return
	# 2. one hand owns the pointer from its press to its release; the other's trigger is ignored
	if owner_side == "":
		for side in ["right", "left"]:
			if edges[side][0] and hands[side].hit:
				owner_side = side
				active = side
				hands[side].captured = true
				_send_motion(_clamped(hands[side]), false)
				_send_button(_clamped(hands[side]), true)
				break
	var own: Hand = hands.get(owner_side)
	if own != null:
		if not own.tracked or not own.valid:
			if edges[owner_side][1] or not own.down or not own.tracked:
				_cancel()
			# still held with the ray pointing away: the pointer stays where it was
			return
		var px := _clamped(own)
		_send_motion(px, true)
		if edges[owner_side][1] or not own.down:
			# released: the click lands where the owning hand points now, or is cancelled when
			# that is off the panel
			if own.hit:
				_send_button(px, false)
				_hovering = true
			else:
				_cancel()
			_end_hold()
		return
	# 3. no hold: hover follows the hand that points at the menu (the right one first)
	var pick := ""
	if active != "" and hands[active].hit:
		pick = active
	else:
		for side in ["right", "left"]:
			if hands[side].hit:
				pick = side
				break
	active = pick
	if pick == "":
		if _hovering:
			_send_motion(OUTSIDE, false) # nothing points at the menu: clear the hover
			_hovering = false
		return
	var hp := _clamped(hands[pick])
	if hp != _last_px or not _hovering:
		_send_motion(hp, false)
	_hovering = true


func _end_hold() -> void:
	owner_side = ""
	for side in hands:
		hands[side].captured = false


## The held press is abandoned: the pointer leaves the panel first (so a button does not take
## the release as a click), then the button goes up.
func _cancel() -> void:
	_send_motion(OUTSIDE, false)
	_send_button(OUTSIDE, false)
	_hovering = false
	_end_hold()


func _clamped(h: Hand) -> Vector2:
	var s := Vector2(viewport.size)
	return Vector2(clampf(h.px.x, 0.0, s.x - 1.0), clampf(h.px.y, 0.0, s.y - 1.0))


## The beam is a unit-long box along -Z, stretched to `length` and laid between the hand and
## the hit point (any direction).
func _place_laser(h: Hand, origin: Vector3, dir: Vector3, length: float) -> void:
	var up := Vector3.UP if absf(dir.y) < 0.99 else Vector3.RIGHT
	var b := Basis.looking_at(dir, up) * Basis.from_scale(Vector3(1, 1, length))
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
