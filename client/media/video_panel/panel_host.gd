extends Node3D
## Puts the video panel (video_panel.gd) in the room: a SubViewport drawn on a quad, placed by the world.
##
## One logical unit of the panel is one millimetre on the quad when `width_m` is 2.0 (the panel is 2000 units
## wide), so a world can scale it with its marker's `width`. Input:
##  - in the headset the quad is a "world surface" of the one pointer system (ui/vr_menu.gd `add_world_surface`):
##    the same lasers, trigger and keyboard as the menu, menu open or not;
##  - on the desktop the mouse cursor is cast through the camera onto the quad and becomes mouse events for the
##    panel's viewport; the wheel scrolls the queue; once the URL field has the focus the keys go to it (Esc or
##    clicking elsewhere gives them back), and Ctrl+V pastes.
## Right-drag look and the walking keys are DesktopMove's and are left alone.

const VideoPanel := preload("res://media/video_panel/video_panel.gd")
const PX_PER_M := 1000.0
const MAX_RANGE := 14.0 # metres: further than this the cursor does not reach the panel
const OUTSIDE := Vector2(-4096, -4096)

var panel # VideoPanel
var viewport: SubViewport
var quad: MeshInstance3D
var camera: Camera3D # the desktop camera; null in the headset
var vr_menu = null # VrMenu when in the headset
var width_m := 2.0
var _mat: StandardMaterial3D
var _hover := false
var _down := false
var _last := Vector2(-1, -1)
var _vr_surf
var _typing := false
var _debug := OS.get_environment("PRIM_PANEL_DEBUG") != ""


## `video` is RoomVideo (or a stand-in). `cam` is the desktop camera, `vr` the headset's VrMenu; at most one is given.
func setup(video, cam: Camera3D = null, vr = null) -> void:
	name = "VideoPanelHost"
	camera = cam
	vr_menu = vr
	viewport = SubViewport.new()
	viewport.name = "PanelViewport"
	viewport.size = Vector2i(int(VideoPanel.LOGICAL.x), int(VideoPanel.LOGICAL.y))
	viewport.transparent_bg = true
	viewport.disable_3d = true
	viewport.gui_embed_subwindows = true
	viewport.handle_input_locally = true
	viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	add_child(viewport)
	panel = VideoPanel.new()
	panel.vr_mode = vr != null
	viewport.add_child(panel)
	panel.setup(video)
	quad = MeshInstance3D.new()
	quad.name = "PanelQuad"
	var q := QuadMesh.new()
	quad.mesh = q
	_mat = StandardMaterial3D.new()
	_mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	_mat.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA
	_mat.albedo_texture = viewport.get_texture()
	_mat.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR
	_mat.cull_mode = BaseMaterial3D.CULL_DISABLED # readable from behind (it is a flat board in a room), mirrored
	quad.material_override = _mat
	quad.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	add_child(quad)
	_resize(2.0)
	if vr_menu != null:
		_vr_surf = vr_menu.add_world_surface(self, quad, viewport)
		panel.edit_requested.connect(func(id, label, text): vr_menu.request_text(self, id, label, text))
		tree_exiting.connect(func(): if is_instance_valid(vr_menu): vr_menu.remove_world_surface(self))
	add_to_group("prim_video_panel_host")


func _resize(w: float) -> void:
	width_m = w
	(quad.mesh as QuadMesh).size = Vector2(w, w * VideoPanel.LOGICAL.y / VideoPanel.LOGICAL.x)


## The panel's centre at `xf` (+Z toward the people using it), `w` metres wide.
func place(xf: Transform3D, w: float) -> void:
	_resize(w)
	global_transform = xf


# ---- where a world puts it --------------------------------------------------------------------------

## The placement for a world: its `video_panel` marker if it has one, else (it has a screen) behind the audience facing
## the screen, else {}. Returns {xf: Transform3D, width: float, source: "marker"|"default"} in the world's own coordinates.
static func placement_for(p: Dictionary) -> Dictionary:
	var m = p.get("video_panel")
	var width_default := 2.0
	if m != null:
		var w: float = float(m.width) if float(m.width) > 0.0 else width_default
		var z: Vector3 = (m.normal as Vector3).normalized()
		var x := Vector3.UP.cross(z)
		x = x.normalized() if x.length() > 0.001 else Vector3.RIGHT
		return {"xf": Transform3D(Basis(x, z.cross(x), z), m.pos), "width": w, "source": "marker"}
	var scr = p.get("screen")
	if scr == null:
		return {}
	var n: Vector3 = Vector3((scr.normal as Vector3).x, 0.0, (scr.normal as Vector3).z).normalized() # toward the audience
	if n.length() < 0.5:
		return {}
	var floor_y: float = scr.pos.y - scr.size.y / 2.0 - 1.0
	var spawn_d := 6.0
	var sp = p.get("spawn")
	if sp != null:
		floor_y = sp.pos.y
		spawn_d = Vector3(sp.pos.x - scr.pos.x, 0.0, sp.pos.z - scr.pos.z).dot(n)
	var d := maxf(spawn_d * 1.5, spawn_d + 2.0) # behind the audience, nearer the back wall than the seats
	var h := width_default * VideoPanel.LOGICAL.y / VideoPanel.LOGICAL.x
	var pos := Vector3(scr.pos.x, floor_y + 0.55 + h / 2.0, scr.pos.z) + n * d
	var zz := -n
	var xx := Vector3.UP.cross(zz).normalized()
	return {"xf": Transform3D(Basis(xx, zz.cross(xx), zz), pos), "width": width_default, "source": "default"}


# ---- the room's side of the mouse ----------------------------------------------------------------------

## Where a ray from `origin` along `dir` meets the panel: {} when it does not (behind, parallel, too far), else
## {inside: bool, px: Vector2 (panel pixels, may lie outside), t: float}.
func ray_px(origin: Vector3, dir: Vector3) -> Dictionary:
	var inv := quad.global_transform.affine_inverse()
	var o := inv * origin
	var d := inv.basis * dir
	if absf(d.z) < 0.000001:
		return {}
	var t := -o.z / d.z
	if t < 0.0 or t > MAX_RANGE:
		return {}
	var p := o + d * t
	var sz: Vector2 = (quad.mesh as QuadMesh).size
	var u := p.x / sz.x + 0.5
	var v := 0.5 - p.y / sz.y
	return {"t": t, "inside": u >= 0.0 and u <= 1.0 and v >= 0.0 and v <= 1.0,
		"px": Vector2(u * viewport.size.x, v * viewport.size.y)}


## Where panel pixel `px` appears in `cam`'s window (the inverse of the mouse mapping; tests and the film driver use it).
func screen_of_px(cam: Camera3D, px: Vector2) -> Vector2:
	var sz: Vector2 = (quad.mesh as QuadMesh).size
	var local := Vector3((px.x / viewport.size.x - 0.5) * sz.x, (0.5 - px.y / viewport.size.y) * sz.y, 0.0)
	return cam.unproject_position(quad.global_transform * local)


func _menu_open() -> bool:
	for n in get_tree().get_nodes_in_group("menu_open"):
		if n != self:
			return true
	return false


func _mouse_hit(pos: Vector2) -> Dictionary:
	if camera == null or not camera.is_inside_tree() or not quad.is_visible_in_tree():
		return {}
	var vp := camera.get_viewport()
	if vp == null:
		return {}
	return ray_px(camera.project_ray_origin(pos), camera.project_ray_normal(pos))


func _clamped(px: Vector2) -> Vector2:
	var s := Vector2(viewport.size)
	return Vector2(clampf(px.x, 0.0, s.x - 1.0), clampf(px.y, 0.0, s.y - 1.0))


func _motion(px: Vector2, held: bool) -> void:
	var ev := InputEventMouseMotion.new()
	ev.position = px
	ev.global_position = px
	ev.relative = px - _last if _last.x >= 0.0 else Vector2.ZERO
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if held else 0
	_last = px
	viewport.push_input(ev, true)


func _button(px: Vector2, idx: int, pressed: bool) -> void:
	var ev := InputEventMouseButton.new()
	ev.position = px
	ev.global_position = px
	ev.button_index = idx
	ev.pressed = pressed
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed and idx == MOUSE_BUTTON_LEFT else 0
	viewport.push_input(ev, true)


## Desktop mouse, as plain events (also what the oracle sends). `ev` is in main-window coordinates.
func desktop_event(ev: InputEvent) -> bool:
	if _debug and ev is InputEventMouseButton:
		print("panel-host: button %s pressed=%s at %s cam=%s menu_open=%s hit=%s" % [ev.button_index, ev.pressed, ev.position, camera != null, _menu_open(), _mouse_hit(ev.position)])
	if camera == null or _menu_open():
		return false
	if ev is InputEventMouseMotion:
		var r := _mouse_hit(ev.position)
		var inside: bool = not r.is_empty() and r.inside
		if _down:
			if not r.is_empty():
				_motion(_clamped(r.px), true)
			return true
		if inside:
			_motion(r.px, false)
			_hover = true
		elif _hover:
			_motion(OUTSIDE, false)
			_hover = false
		return false
	if ev is InputEventMouseButton:
		var r := _mouse_hit(ev.position)
		var inside: bool = not r.is_empty() and r.inside
		if ev.button_index == MOUSE_BUTTON_LEFT:
			if ev.pressed and inside:
				_down = true
				_motion(r.px, false)
				_button(r.px, MOUSE_BUTTON_LEFT, true)
				return true
			if not ev.pressed and _down:
				_down = false
				var px: Vector2 = _clamped(r.px) if not r.is_empty() else _last
				_button(px, MOUSE_BUTTON_LEFT, false)
				return true
			if ev.pressed and not inside and _typing:
				viewport.gui_release_focus() # a click elsewhere ends typing
			return false
		if inside and (ev.button_index == MOUSE_BUTTON_WHEEL_UP or ev.button_index == MOUSE_BUTTON_WHEEL_DOWN):
			if ev.pressed:
				_button(r.px, ev.button_index, true)
			else:
				_button(r.px, ev.button_index, false)
			return true
	return false


func _unhandled_input(ev: InputEvent) -> void:
	if desktop_event(ev):
		get_viewport().set_input_as_handled()


func _input(ev: InputEvent) -> void:
	if not _typing:
		return
	if ev is InputEventKey:
		if ev.pressed and ev.physical_keycode == KEY_ESCAPE:
			viewport.gui_release_focus()
		else:
			viewport.push_input(ev)
		get_viewport().set_input_as_handled()


func _process(_dt: float) -> void:
	var f := viewport.gui_get_focus_owner()
	var typing := f is LineEdit and (f as LineEdit).editable and camera != null
	if typing != _typing:
		_typing = typing
		if typing:
			add_to_group("menu_open") # DesktopMove: keys are for the text field now
		else:
			remove_from_group("menu_open")
	# no point redrawing a panel nobody is near
	var near := true
	var cam: Camera3D = camera if camera != null else (vr_menu.rig.xr_camera if vr_menu != null and vr_menu.rig != null else null)
	if cam != null and cam.is_inside_tree():
		near = cam.global_position.distance_to(global_position) < 20.0
	viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS if near and quad.is_visible_in_tree() else SubViewport.UPDATE_DISABLED
