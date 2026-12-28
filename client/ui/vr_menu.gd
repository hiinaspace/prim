extends Node3D
## The menu in the headset: the same VoicePanel Controls and pages as on the desktop, drawn into a
## SubViewport and shown on a quad in the room, with a laser pointer from either hand. It also owns
## the two controller buttons that are about the menu and the microphone.
##
## Two menus, as in VRChat and ChilloutVR (the tree says which is showing, `panel.mode`):
## - The Quick Menu: releasing B/Y on either controller opens it on THAT hand, 6 cm above it and turned
##   to face the head; it goes where the hand goes, and the other hand's laser presses its tiles (the
##   holding hand's own ray is ignored on it). 0.36 m wide (0.6 mm per unit: a tile is 78 mm tall, about
##   10 degrees at a forearm's 0.45 m). B/Y again (either hand) closes it.
## - The Main Menu (a Quick tile that names a page opens it): 0.65 m ahead of the head, facing the head,
##   no more than 30 degrees above or below the head's own height, then it stays where it is in the play
##   space (it is a child of the XR origin, so a turn or a walk with the sticks takes it along but a head
##   movement does not). If the head ends up further than 1.5 m away (walked away for real), it comes
##   back to the head. 0.9 x 0.63 m: a 40-unit row is 43 mm, 3.8 degrees.
## Releasing A/X on the left controller toggles the microphone, unless that hand's laser is on the menu
## (then the press is the menu's business and the microphone is left alone).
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
## Text entry: the text fields are read-only Controls here; pressing one opens the keyboard
## (ui/vr_keyboard.gd), a second panel just below the menu, tilted to face the head. It is another
## surface for the same pointer: one hand owns the pointer from press to release on whichever of
## the two surfaces it started on, hysteresis and cancel-on-no-hit are unchanged. Enter hands the
## text to the panel (`commit_field`), Cancel, closing the menu, or the field's page going away
## drops the edit.

const DIST := 0.65 # metres ahead of the head when the Main Menu opens
const QUICK_DIST := 0.5 # the Quick Menu with no hand to hold it (first run): this far ahead of the head
const QUICK_WIDTH_M := 0.36 # the Quick Menu's width (600 units: 0.6 mm per unit)
const QUICK_ABOVE := 0.06 # metres between the holding hand and the Quick Menu's lower edge
const MAX_PITCH := deg_to_rad(30.0) # how far above or below the head's height it may open
const RESUMMON := 1.5 # metres of head distance after which it comes back
const WIDTH_M := 0.9 # the Main Menu's width (830 units: 1.08 mm per unit)
const DOT_R := 0.011 # the pointer dot's radius (was 7 mm)
const LASER_W := 0.005 # the beam's thickness (was 4 mm)
const PX_PER_UNIT := 2.0 # texture pixels per logical unit of the panel (about 2140 px per metre)
const PRESS := 0.5
const RELEASE := 0.4
const MAX_RAY := 120.0
const TestHook := preload("res://avatar/test_hook.gd")
const FitScale := preload("res://avatar/fit_scale.gd")
var _fault_cut: bool = TestHook.get_hook("PRIM_FAULT", TestHook.native_debug()) == "pointer-cutoff-unscaled" # test fault (debug builds only)
var _fault_floor: bool = TestHook.get_hook("PRIM_FAULT", TestHook.native_debug()) == "k-floor-old" # test fault: the old second floor at 0.05
const STUB := 0.6 # the laser's length when it points at nothing
const OUTSIDE := Vector2(-4096, -4096) # a pointer position off the panel
const KB_GAP := 0.02 # metres between the menu's lower edge and the keyboard's upper edge
const FLOOR_CLEAR := 0.05 # the keyboard's bottom corners stay at least this far above the floor

const Keyboard := preload("res://ui/vr_keyboard.gd")
const Body := preload("res://avatar/body.gd")


## A panel in the room that takes the pointer: its quad, its SubViewport, and what was last sent.
class Surf:
	extends RefCounted
	var quad: MeshInstance3D
	var viewport: SubViewport
	var last_px := Vector2(-1, -1)


class Hand:
	extends RefCounted
	var side := ""
	var down := false # the trigger, with hysteresis
	var hit := false # the ray meets the menu's front (inside the panel)
	var px := Vector2.ZERO # where on the panel, in texture pixels
	var t := 0.0 # distance along the ray
	var captured := false # the trigger went down on the menu and is still down
	var tracked := false
	var valid := false # the ray meets a surface's plane in front of the hand (inside it or not)
	var surf: Surf # the surface that `hit` is on
	var res := {} # surface -> ray_hit result, for every surface the ray meets in front of the hand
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
var owner_surf: Surf # the surface that press went down on
var kb # VrKeyboard
var menu_surf := Surf.new()
var kb_surf := Surf.new()
## World panels (the video panel, media/video_panel/panel_host.gd): quads in the room with a SubViewport behind them,
## pointed at by the same lasers with or without the menu open. Hosts register through `add_world_surface`.
var panels: Array = [] # [{host, surf}]
var kb_target = null # the panel host whose field the keyboard is editing (null: the menu's own)
var _hovering := false
var _hover_surf: Surf
var summons := 0 # how many times it has been placed (tests)
## The hand holding the Quick Menu ("left" or "right"; "" with the Quick Menu ahead of the head). Set before it opens.
var quick_side := ""
var _mode := "" # the panel's mode the quad was last sized for
var _k := 1.0 # the world scale of the tracked space now (the origin's): the menu, keyboard and laser are drawn k times as big and as far, so they look the same to the person whatever the avatar's size
## The Avatars page's turntable: a second quad beside the menu quad (a child of it, so it goes where the menu goes). Plain
## geometry in the room like the menu, not a composition layer; it takes no pointer.
var preview_quad: MeshInstance3D
const PREVIEW_SHARE := 0.42 # of the menu's width
const PREVIEW_GAP := 0.012


func setup(r, p, owner_menu) -> void:
	rig = r
	panel = p
	menu_owner = owner_menu
	name = "VrMenu"
	var logical: Vector2 = panel.logical_size
	if logical.x <= 0.0:
		logical = Vector2(830, 580)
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
	q.size = _quad_size(logical, str(panel.get("mode")))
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
	quad.layers = Body.NO_MIRROR # the menu is for the player, not for a mirror
	quad.visible = false
	add_child(quad)
	menu_surf.quad = quad
	menu_surf.viewport = viewport
	kb = Keyboard.new()
	add_child(kb)
	kb.setup()
	kb_surf.quad = kb.quad
	kb_surf.viewport = kb.viewport
	kb.committed.connect(_kb_committed)
	panel.field_edit_requested.connect(_field_requested)
	for side in hands:
		var h: Hand = hands[side]
		h.side = side
		h.laser = _glow_mesh(BoxMesh.new(), Color(0.55, 0.8, 1.0, 0.85))
		(h.laser.mesh as BoxMesh).size = Vector3(LASER_W, LASER_W, 1.0)
		h.laser.name = "Laser_" + side
		h.dot = _glow_mesh(SphereMesh.new(), Color(1, 1, 1, 0.95))
		(h.dot.mesh as SphereMesh).radius = DOT_R
		(h.dot.mesh as SphereMesh).height = DOT_R * 2.0
		h.dot.name = "Dot_" + side
		add_child(h.laser)
		add_child(h.dot)


## A panel in the room joins the pointer: its quad and SubViewport take the laser from now on, menu open or not.
## The quad must stay where it is (world-space transform is read each frame) and the viewport must be a plain
## SubViewport whose size is the panel's pixels. Returns the Surf (tests use it to aim).
func add_world_surface(host: Node, panel_quad: MeshInstance3D, panel_viewport: SubViewport) -> Surf:
	var sf := Surf.new()
	sf.quad = panel_quad
	sf.viewport = panel_viewport
	panels.append({"host": host, "surf": sf})
	return sf


func remove_world_surface(host: Node) -> void:
	for i in range(panels.size() - 1, -1, -1):
		if panels[i].host == host:
			var sf: Surf = panels[i].surf
			if owner_surf == sf:
				_cancel()
			if _hover_surf == sf:
				_hovering = false
				_hover_surf = null
			panels.remove_at(i)
	if kb_target == host:
		kb_target = null
		kb.close()


## The keyboard for a field on a world panel: the text comes back through `host.commit_field(id, text)`.
func request_text(host: Node, id: String, label: String, text: String) -> void:
	kb_target = host
	kb.open_for("panel:" + id, label, text)
	_place_keyboard()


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
	mi.layers = Body.NO_MIRROR # lasers and dots: not in a mirror
	mi.visible = false
	return mi


func set_open(on: bool) -> void:
	if on == open:
		return
	open = on
	quad.visible = on
	viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS if on else SubViewport.UPDATE_DISABLED
	if on:
		_sync_size(false)
		summon()
	else:
		if owner_side != "":
			_cancel()
		if kb_target == null:
			kb.close() # the edit in it is dropped
		_hovering = false
		for side in hands:
			var h: Hand = hands[side]
			h.captured = false
			h.hit = false
			h.laser.visible = false
			h.dot.visible = false
		active = ""


## The origin's world scale. A short avatar has k < 1: the person is shrunk into the world, so the menu is shrunk with them.
func world_k() -> float:
	var o = rig.get("xr_origin") if rig != null else null
	if not o is XROrigin3D:
		return 1.0
	return maxf((o as XROrigin3D).world_scale, 0.05) if _fault_floor else FitScale.scene_k((o as XROrigin3D).world_scale) # one limit, fit_scale.gd's


## Follow a change of world scale: sizes that are fixed metres on the person's own scale.
func _follow_scale() -> void:
	var k := world_k()
	if k == _k:
		return
	_k = k
	if panel != null and panel.get("hud") != null:
		panel.hud.head_k = k
	quad.scale = Vector3.ONE * k
	kb.quad.scale = Vector3.ONE * k
	for side in hands:
		var h: Hand = hands[side]
		(h.laser.mesh as BoxMesh).size = Vector3(LASER_W * k, LASER_W * k, 1.0)
		(h.dot.mesh as SphereMesh).radius = DOT_R * k
		(h.dot.mesh as SphereMesh).height = DOT_R * 2.0 * k
	if open:
		summon()


func toggle() -> void:
	menu_owner.set_open(not open)


## The quad's size in metres for a panel of `logical` units in `mode`.
func _quad_size(logical: Vector2, mode: String) -> Vector2:
	var w := QUICK_WIDTH_M if mode == "quick" else WIDTH_M
	return Vector2(w, w * logical.y / maxf(logical.x, 1.0))


func is_quick() -> bool:
	return str(panel.get("mode")) == "quick"


## The panel changed menus (or size): the texture and the quad follow it, and the menu goes where that menu goes
## (the Quick Menu to its hand, the Main Menu ahead of the head).
func _sync_size(place := true) -> void:
	var lg: Vector2 = panel.logical_size
	if lg.x <= 0.0:
		return
	var mode := str(panel.get("mode"))
	var want := Vector2i(roundi(lg.x * PX_PER_UNIT), roundi(lg.y * PX_PER_UNIT))
	var changed := mode != _mode
	if viewport.size != want:
		viewport.size = want
		panel.size = Vector2(want)
		changed = true
	if changed:
		(quad.mesh as QuadMesh).size = _quad_size(lg, mode)
		var first := _mode == ""
		_mode = mode
		if open and not first and place:
			if owner_side != "":
				_cancel()
			summon()


## The Quick Menu on its hand: its lower edge QUICK_ABOVE over the hand, turned to face the head.
func _place_quick() -> bool:
	var node := _node(quick_side)
	if node == null or not node.get_has_tracking_data():
		return false
	var origin: Node3D = get_parent()
	var inv := origin.global_transform.affine_inverse()
	var hand: Vector3 = inv * node.global_position
	var head: Vector3 = inv * rig.xr_camera.global_position
	var qh: float = (quad.mesh as QuadMesh).size.y * _k
	var pos := hand + Vector3.UP * (qh / 2.0 + QUICK_ABOVE * _k)
	var z := head - pos
	if z.length() < 0.01:
		return false
	z = z.normalized()
	var x := Vector3.UP.cross(z)
	x = x.normalized() if x.length() > 0.001 else Vector3.RIGHT
	var y := z.cross(x)
	quad.transform = Transform3D(Basis(x, y, z).scaled(Vector3.ONE * _k), pos)
	return true


## Put the menu where it goes: the Quick Menu on its hand; the Main Menu (or a Quick Menu with no hand) ahead of
## the head, facing it (in the play space's own coordinates), at most 30 degrees above or below the head's height.
func summon() -> void:
	if is_quick() and quick_side != "" and _place_quick():
		summons += 1
		return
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
	var pos := head + dir * (QUICK_DIST if is_quick() else DIST) * _k
	var z := (head - pos).normalized()
	var x := Vector3.UP.cross(z).normalized()
	var y := z.cross(x)
	quad.transform = Transform3D(Basis(x, y, z).scaled(Vector3.ONE * _k), pos)
	# Crouched or looking down, the keyboard under the menu would hang below the floor: the menu
	# and the keyboard go up together (the keyboard's place is kept for it even while closed).
	# (lifting it tilts the keyboard a little differently toward the head, so settle it in a few steps)
	for _i in 4:
		var low := _kb_low(_kb_transform(quad.transform, head))
		if low >= FLOOR_CLEAR * _k - 0.001:
			break
		quad.position.y += FLOOR_CLEAR * _k - low
	summons += 1
	if kb.open:
		_place_keyboard()


## Where the keyboard sits for a menu at `mq`: right under its lower edge, centred, turned to
## face the head (so it is tilted toward you from the menu's plane).
func _kb_transform(mq: Transform3D, head: Vector3) -> Transform3D:
	var mh: float = (quad.mesh as QuadMesh).size.y * _k
	var kh: float = (kb.quad.mesh as QuadMesh).size.y * _k
	var pos: Vector3 = mq.origin - mq.basis.y.normalized() * (mh / 2.0 + KB_GAP * _k + kh / 2.0)
	var z := (head - pos).normalized()
	var x := Vector3.UP.cross(z)
	x = x.normalized() if x.length() > 0.001 else mq.basis.x.normalized()
	var y := z.cross(x)
	return Transform3D(Basis(x, y, z), pos)


## The lowest height (in the play space, whose floor is 0) of the keyboard's bottom corners.
func _kb_low(kt: Transform3D) -> float:
	var ks: Vector2 = (kb.quad.mesh as QuadMesh).size * _k
	return minf((kt * Vector3(-ks.x / 2.0, -ks.y / 2.0, 0.0)).y, (kt * Vector3(ks.x / 2.0, -ks.y / 2.0, 0.0)).y)


func _place_keyboard() -> void:
	var origin: Node3D = get_parent()
	var head: Vector3 = origin.global_transform.affine_inverse() * rig.xr_camera.global_position
	if kb_target != null:
		# a world panel's field: the keyboard comes to the hands, 0.5 m ahead of the head and 0.35 m down, tilted at the head
		# (the panel itself stays where the world put it; its lower edge may be near the floor)
		var f: Vector3 = origin.global_transform.affine_inverse().basis * (-rig.xr_camera.global_basis.z)
		var flat := Vector3(f.x, 0.0, f.z)
		flat = flat.normalized() if flat.length() > 0.001 else Vector3.FORWARD
		var pos := head + flat * 0.5 * _k + Vector3.DOWN * 0.35 * _k
		var z := (head - pos).normalized()
		var x := Vector3.UP.cross(z).normalized()
		var y := z.cross(x)
		var low := (kb.quad.mesh as QuadMesh).size.y * _k * 0.5
		pos.y = maxf(pos.y, FLOOR_CLEAR * _k + low)
		kb.quad.transform = Transform3D(Basis(x, y, z).scaled(Vector3.ONE * _k), pos)
		return
	kb.quad.transform = _kb_transform(quad.transform, head)
	kb.quad.scale = Vector3.ONE * _k


func _field_requested(id: String, label: String, text: String) -> void:
	if not open:
		return
	kb_target = null
	kb.open_for(id, label, text)
	_place_keyboard()


func _kb_committed(id: String, text: String) -> void:
	if id.begins_with("panel:"):
		if kb_target != null and is_instance_valid(kb_target):
			kb_target.panel.commit_field(id.substr(6), text)
		kb_target = null
		return
	panel.commit_field(id, text)


## Where a ray from `origin` along `dir` (world space) meets a surface's front (the menu by
## default): {} when it does not (parallel, from behind, or the quad is off), else
## {t, inside, px, point}. `px` is in the texture's pixels (and may lie outside it when `inside` is
## false).
func ray_hit(origin: Vector3, dir: Vector3, surf: Surf = null) -> Dictionary:
	var sf: Surf = surf if surf != null else menu_surf
	var inv := sf.quad.global_transform.affine_inverse()
	var o := inv * origin
	var d := inv.basis * dir
	if d.z >= -0.000001:
		return {}
	var t := -o.z / d.z
	if t < 0.0 or t > MAX_RAY * (1.0 if _fault_cut else world_k()): # the cutoff is on the person's own scale, like the visible stub
		return {}
	var p := o + d * t
	var size: Vector2 = (sf.quad.mesh as QuadMesh).size
	var u := p.x / size.x + 0.5
	var v := 0.5 - p.y / size.y
	return {"t": t, "inside": u >= 0.0 and u <= 1.0 and v >= 0.0 and v <= 1.0,
		"px": Vector2(u * sf.viewport.size.x, v * sf.viewport.size.y), "point": origin + dir * t}


## The surfaces that take the pointer now.
func _live() -> Array:
	var out := []
	if open:
		out.append(menu_surf)
	if kb.open:
		out.append(kb_surf)
	for p in panels:
		if is_instance_valid(p.host) and p.surf.quad.is_visible_in_tree():
			out.append(p.surf)
	return out


func _process(_dt: float) -> void:
	_sync_preview()
	if rig == null or rig.xr_camera == null:
		return
	_follow_scale()
	if open:
		_sync_size()
		var origin: Node3D = get_parent()
		var head: Vector3 = origin.global_transform.affine_inverse() * rig.xr_camera.global_position
		if is_quick() and quick_side != "":
			_place_quick() # it goes where the hand goes
		elif head.distance_to(quad.position) > RESUMMON * _k:
			summon()
		if kb.open and kb_target == null and not _field_present(kb.field_id):
			kb.close() # the page changed under it
	if kb.open and kb_target != null and not is_instance_valid(kb_target):
		kb_target = null
		kb.close()
	_pointers()
	_buttons()


## The turntable's quad exists only while the Avatars page has a preview and the menu is open: made when it is wanted (a mesh and a
## material), freed when it is not. It is a child of the menu quad, so it goes where the menu goes.
func _sync_preview() -> void:
	var a = panel.avatars if panel != null else null
	var on: bool = open and a != null and a.preview != null and quad != null
	if not on:
		if preview_quad != null:
			preview_quad.free()
			preview_quad = null
		return
	if preview_quad == null:
		preview_quad = MeshInstance3D.new()
		preview_quad.name = "AvatarPreviewQuad"
		var pq := QuadMesh.new()
		pq.size = Vector2(WIDTH_M * PREVIEW_SHARE, (quad.mesh as QuadMesh).size.y)
		preview_quad.mesh = pq
		var pm := StandardMaterial3D.new()
		pm.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
		pm.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR
		pm.no_depth_test = true
		pm.render_priority = 10
		preview_quad.material_override = pm
		preview_quad.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
		preview_quad.position = Vector3(WIDTH_M * (0.5 + PREVIEW_GAP + PREVIEW_SHARE * 0.5), 0.0, 0.0)
		quad.add_child(preview_quad)
	var m := preview_quad.material_override as StandardMaterial3D
	var t: Texture2D = a.preview.texture()
	if m.albedo_texture != t:
		m.albedo_texture = t


func _field_present(id: String) -> bool:
	var c = panel._controls.get(id)
	return c is LineEdit and c.is_inside_tree() and bool(c.get_meta("tree_editable", false))


func _node(side: String) -> XRController3D:
	return rig.hand_nodes.get(side)


func _pointers() -> void:
	# 1. each hand: trigger with hysteresis, and where its ray meets the menu
	var edges := {}
	for side in hands:
		var h: Hand = hands[side]
		var node := _node(side)
		var tracked := (open or not panels.is_empty()) and node != null and node.get_has_tracking_data()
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
		h.res = {}
		h.surf = null
		h.laser.visible = tracked
		h.dot.visible = false
		if not tracked:
			continue
		var tf := node.global_transform
		var dir := -tf.basis.z
		h.res = {}
		h.surf = null
		var length := STUB * _k
		var best := INF
		var nearest := INF
		for sf in _live():
			if sf == menu_surf and side == quick_side and is_quick():
				continue # the hand holding the Quick Menu does not point at it: the other hand presses
			var r := ray_hit(tf.origin, dir, sf)
			if r.is_empty():
				continue
			h.res[sf] = r
			h.valid = true
			nearest = minf(nearest, r["t"])
			if r["inside"] and r["t"] < best:
				best = r["t"]
				h.hit = true
				h.surf = sf
				h.px = r["px"]
				h.t = r["t"]
				h.dot.visible = true
				var n: Vector3 = sf.quad.global_basis.z
				h.dot.global_position = r["point"] + n * 0.004
		# with the menu closed a laser shows only while it is on a panel; the hand holding the Quick Menu shows none
		# unless it is on a panel (its beam would only cut through the menu it holds)
		var holding: bool = side == quick_side and is_quick()
		h.laser.visible = tracked and ((open and not holding) or h.hit)
		if h.hit:
			length = best
		elif h.valid:
			length = minf(nearest, STUB * _k)
		_place_laser(h, tf.origin, dir, length)
	if not open and panels.is_empty():
		return
	# 2. one hand owns the pointer from its press to its release; the other's trigger is ignored
	if owner_side == "":
		for side in ["right", "left"]:
			if edges[side][0] and hands[side].hit:
				owner_side = side
				owner_surf = hands[side].surf
				active = side
				hands[side].captured = true
				var p0 := _clamped(hands[side].px, owner_surf)
				_send_motion(owner_surf, p0, false)
				_send_button(owner_surf, p0, true)
				break
	var own: Hand = hands.get(owner_side)
	if own != null:
		var r: Dictionary = own.res.get(owner_surf, {})
		if owner_surf == kb_surf and not r.is_empty() and r["inside"]:
			kb.hold_check(_clamped(r["px"], kb_surf))
		else:
			kb.hold_check(OUTSIDE) # the ray is off the keyboard: a held Del lets go
		if not own.tracked or r.is_empty():
			if edges[owner_side][1] or not own.down or not own.tracked:
				_cancel()
			# still held with the ray pointing away: the pointer stays where it was
			return
		var px := _clamped(r["px"], owner_surf)
		_send_motion(owner_surf, px, true)
		if edges[owner_side][1] or not own.down:
			# released: the click lands where the owning hand points now, or is cancelled when
			# that is off the panel
			var sf := owner_surf
			var inside: bool = r["inside"]
			if inside:
				_send_button(sf, px, false)
				_hovering = true
				_hover_surf = sf
			else:
				_cancel()
			_end_hold()
		return
	kb.hold_check(OUTSIDE)
	# 3. no hold: hover follows the hand that points at a surface (the right one first)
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
			_send_motion(_hover_surf if _hover_surf != null else menu_surf, OUTSIDE, false) # nothing points at a panel: clear the hover
			_hovering = false
		return
	var ph: Hand = hands[pick]
	if _hovering and _hover_surf != ph.surf:
		_send_motion(_hover_surf, OUTSIDE, false) # moved from one panel to the other
		_hovering = false
	var hp := _clamped(ph.px, ph.surf)
	if hp != ph.surf.last_px or not _hovering:
		_send_motion(ph.surf, hp, false)
	_hovering = true
	_hover_surf = ph.surf


func _end_hold() -> void:
	owner_side = ""
	for side in hands:
		hands[side].captured = false


## The held press is abandoned: the pointer leaves the panel first (so a button does not take
## the release as a click), then the button goes up.
func _cancel() -> void:
	var sf: Surf = owner_surf if owner_surf != null else menu_surf
	_send_motion(sf, OUTSIDE, false)
	_send_button(sf, OUTSIDE, false)
	_hovering = false
	_end_hold()


func _clamped(px: Vector2, sf: Surf) -> Vector2:
	var s := Vector2(sf.viewport.size)
	return Vector2(clampf(px.x, 0.0, s.x - 1.0), clampf(px.y, 0.0, s.y - 1.0))


## The beam is a unit-long box along -Z, stretched to `length` and laid between the hand and
## the hit point (any direction).
func _place_laser(h: Hand, origin: Vector3, dir: Vector3, length: float) -> void:
	var up := Vector3.UP if absf(dir.y) < 0.99 else Vector3.RIGHT
	var b := Basis.looking_at(dir, up) * Basis.from_scale(Vector3(1, 1, length))
	h.laser.global_transform = Transform3D(b, origin + dir * length * 0.5)


func _send_motion(sf: Surf, px: Vector2, held: bool) -> void:
	var ev := InputEventMouseMotion.new()
	ev.position = px
	ev.global_position = px
	ev.relative = px - sf.last_px if sf.last_px.x >= 0.0 else Vector2.ZERO
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if held else 0
	sf.last_px = px
	if sf.viewport.is_inside_tree():
		sf.viewport.push_input(ev, true)


func _send_button(sf: Surf, px: Vector2, pressed: bool) -> void:
	var ev := InputEventMouseButton.new()
	ev.position = px
	ev.global_position = px
	ev.button_index = MOUSE_BUTTON_LEFT
	ev.pressed = pressed
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
	if sf.viewport.is_inside_tree():
		sf.viewport.push_input(ev, true)


## The controllers' buttons: B/Y on either hand opens the Quick Menu on that hand (or closes the menu); A/X on the left
## toggles the microphone.
func _buttons() -> void:
	for side in ["left", "right"]:
		var n := _node(side)
		var hb: Hand = hands[side]
		if n == null:
			continue
		var b := n.is_button_pressed("by_button")
		if hb.by_prev and not b:
			if open:
				menu_owner.set_open(false)
			else:
				menu_owner.set_open(true, "quick", side)
		hb.by_prev = b
	var node := _node("left")
	var h: Hand = hands["left"]
	if node == null:
		return
	var ax := node.is_button_pressed("ax_button")
	if ax and not h.ax_prev:
		h.ax_blocked = open and h.hit # pressed while pointing at the menu: not the microphone's
	if h.ax_prev and not ax:
		if not h.ax_blocked and not (open and h.hit):
			panel.toggle_mic()
		h.ax_blocked = false
	h.ax_prev = ax
