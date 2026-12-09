extends Node3D
## A planar mirror: the scene reflected about the glass, drawn for each of the viewer's eyes at the eye's own
## resolution and sampled so that every mirror pixel lands on the display pixel it came from.
##
## How, in one paragraph. For an eye with pose E (eye -> world) and projection P, the picture a mirror shows is what
## that eye would see of the scene reflected about the glass plane: clip = P * E^-1 * R(x). A camera cannot have a
## reflecting transform, so each eye gets a rigid reflected camera T = R * E * X (X flips the camera's x axis) and an
## override projection O = X * oblique(P) * X (X again flips clip x): O * T^-1 == X * P * E^-1 * R, the wanted picture
## flipped left to right, which the shader flips back by sampling at 1 - SCREEN_UV.x. Because both flips are exact
## mirror images about the middle of a pixel row, the sampled texel is the very pixel the eye's own view has there:
## nothing is resampled, so the glass is as sharp as the headset's own view. `oblique` is Lengyel's oblique near
## plane (Journal of Game Development 1(2), 2005): the near clip plane is the glass itself, so nothing behind the
## glass shows up in the reflection. The renderer draws with O (Camera3D.override_projection, engine patch 0008)
## while culling keeps the camera's own frustum, which `cull_frustum` widens to hold O's.
##
## Per view (two in a headset, one on the desktop): one SubViewport, the size of the headset's render target for
## that eye (or of the window), MSAA, HDR linear output with the tonemap, glow and adjustments of the main view left
## off (the main view applies them to the glass, so they are applied once, not twice), one Camera3D.
##
## Nothing exists until `set_active(true)`; `set_active(false)` frees every viewport and camera. While active, the
## viewports render only when the glass is potentially visible (in the frustum of an eye, eye in front of it).
##
## Written from the technique (reflection, oblique clip, per-eye screen-space sampling), not from the V-Sekai
## planar-reflection addon: no code from it is used here.

const TestHook := preload("res://avatar/test_hook.gd")

const SHADER := "shader_type spatial;
render_mode unshaded, cull_back, fog_disabled, depth_draw_opaque;
// The eye's own pixel: the texture holds the picture flipped left to right (see mirror_planar.gd), so flip it back.
uniform sampler2D tex_left : filter_linear, repeat_disable;
uniform sampler2D tex_right : filter_linear, repeat_disable;
void fragment() {
	vec2 uv = vec2(1.0 - SCREEN_UV.x, SCREEN_UV.y);
	vec3 c = (VIEW_INDEX == 0) ? texture(tex_left, uv).rgb : texture(tex_right, uv).rgb;
	ALBEDO = c;
}
"

const MIN_SCALE := 0.5
const MAX_SCALE := 1.0

var size := Vector2(1.2, 2.0) # metres, the glass
var cull_mask := 0xFFFFF # what the reflection draws (the owner leaves out the mirror's own layer and the first-person body)
var glass_layer := 1 << 16 # the glass quad's layer (drawn by the player's own camera only)
var msaa := Viewport.MSAA_4X
var source_camera: Camera3D # the player's camera: environment, near/far, and the eye in desktop mode
var use_xr: Callable = func(): return false # true when a headset session is running

var quad: MeshInstance3D # null until active
var views: Array = [] # [{"vp": SubViewport, "cam": Camera3D}] while active
var resolution_scale := 1.0: set = set_resolution_scale
var visible_now := false # was the glass potentially visible at the last update
var last := [] # per view of the last update: {"transform": Transform3D, "override": Projection, "size": Vector2i}
var override_supported := true

var _active := false
var _material: ShaderMaterial
var _env_src: Environment
var _env_copy: Environment
var _warned := false
## Test-only (PRIM_FAULT, gated): "mirror-msaa-off", "mirror-no-oblique", "mirror-no-flip", "mirror-srgb-twice", "mirror-upside-down"
var fault := ""


func is_active() -> bool:
	return _active


func set_resolution_scale(s: float) -> void:
	resolution_scale = clampf(s, MIN_SCALE, MAX_SCALE)
	for v in views:
		_apply_scale(v["vp"])


# ---- on / off -------------------------------------------------------------------------------------

func set_active(on: bool) -> void:
	if on == _active:
		return
	_active = on
	if on:
		_build_quad()
		if not RenderingServer.frame_pre_draw.is_connected(update_views):
			RenderingServer.frame_pre_draw.connect(update_views)
	else:
		if RenderingServer.frame_pre_draw.is_connected(update_views):
			RenderingServer.frame_pre_draw.disconnect(update_views)
		_free_views()
		if quad != null:
			quad.queue_free()
			quad = null
		_material = null
		_env_src = null
		_env_copy = null
		last = []
		visible_now = false


## Glass centre `at`, facing `toward` (a direction from the glass out to the viewer's side), upright.
func place(at: Vector3, toward: Vector3) -> void:
	var f := -toward
	f.y = 0.0
	f = f.normalized() if f.length_squared() > 0.0001 else Vector3.FORWARD
	global_transform = Transform3D(Basis.looking_at(f, Vector3.UP), at) # +Z faces the viewer


func plane_normal() -> Vector3:
	return global_transform.basis.z.normalized()


func _build_quad() -> void:
	quad = MeshInstance3D.new()
	quad.name = "MirrorGlass"
	var q := QuadMesh.new()
	q.size = size
	quad.mesh = q
	var sh := Shader.new()
	var code := SHADER
	if fault == "mirror-no-flip":
		code = code.replace("1.0 - SCREEN_UV.x", "SCREEN_UV.x")
	if fault == "mirror-srgb-twice":
		code = code.replace("ALBEDO = c;", "ALBEDO = pow(c, vec3(2.2)); // the fault: a second colour-space conversion")
	sh.code = code
	_material = ShaderMaterial.new()
	_material.shader = sh
	quad.material_override = _material
	quad.layers = glass_layer
	quad.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	add_child(quad)


func _new_view(i: int) -> Dictionary:
	var vp := SubViewport.new()
	vp.name = "MirrorView%d" % i
	vp.gui_disable_input = true
	vp.audio_listener_enable_3d = false
	vp.use_hdr_2d = true # linear output: the glass is then tonemapped once, by the main view
	vp.msaa_3d = Viewport.MSAA_DISABLED if fault == "mirror-msaa-off" else msaa
	vp.screen_space_aa = Viewport.SCREEN_SPACE_AA_DISABLED
	vp.use_taa = false
	vp.render_target_update_mode = SubViewport.UPDATE_DISABLED
	vp.size = Vector2i(64, 64)
	add_child(vp)
	var cam := Camera3D.new()
	cam.name = "MirrorCamera%d" % i
	cam.cull_mask = cull_mask
	cam.doppler_tracking = Camera3D.DOPPLER_TRACKING_DISABLED
	vp.add_child(cam)
	cam.current = true
	_apply_scale(vp)
	_material.set_shader_parameter("tex_left" if i == 0 else "tex_right", vp.get_texture())
	return {"vp": vp, "cam": cam}


func _apply_scale(vp: SubViewport) -> void:
	vp.scaling_3d_mode = Viewport.SCALING_3D_MODE_BILINEAR
	vp.scaling_3d_scale = resolution_scale


func _free_views() -> void:
	for v in views:
		(v["vp"] as SubViewport).queue_free()
	views = []


# ---- the maths (static: the tests call these) ---------------------------------------------------------

## Lengyel's oblique near plane: `m` (a perspective projection) with its near plane replaced by `clip`, a plane
## in the camera's space (`clip` is a, b, c, d with a*x + b*y + c*z + d = 0), whose positive side is what is kept
## and which has the camera on its negative side (d < 0).
static func oblique(m: Projection, clip: Vector4) -> Projection:
	var q := Vector4(
		(signf(clip.x) + m.z.x) / m.x.x,
		(signf(clip.y) + m.z.y) / m.y.y,
		-1.0,
		(1.0 + m.z.z) / m.w.z)
	var c := clip * (2.0 / clip.dot(q))
	m.x.z = c.x - m.x.w
	m.y.z = c.y - m.y.w
	m.z.z = c.z - m.z.w
	m.w.z = c.w - m.w.w
	return m


## The reflection of the world about the plane through `p` with unit normal `n`.
static func reflect_point(x: Vector3, p: Vector3, n: Vector3) -> Vector3:
	return x - 2.0 * (x - p).dot(n) * n


static func flip_x() -> Projection:
	return Projection(Transform3D.FLIP_X)


## For an eye (pose `eye`, projection `proj`) and the glass (point `p`, unit normal `n` toward the viewer): the
## reflected camera's transform, the override projection, and the culling frustum for Camera3D.set_frustum
## (size = height at the near plane for KEEP_HEIGHT, offset, near, far), widened by `margin` and fitted to an
## image of aspect `aspect`.
static func reflected_view(eye: Transform3D, proj: Projection, p: Vector3, n: Vector3, aspect: float, use_oblique := true, margin := 1.15, upside_down := false) -> Dictionary:
	# The camera: at the reflected eye, the eye's axes reflected, then x flipped to make them a right-handed rotation.
	var refl := Basis(
		Vector3(1.0 - 2.0 * n.x * n.x, -2.0 * n.x * n.y, -2.0 * n.x * n.z),
		Vector3(-2.0 * n.y * n.x, 1.0 - 2.0 * n.y * n.y, -2.0 * n.y * n.z),
		Vector3(-2.0 * n.z * n.x, -2.0 * n.z * n.y, 1.0 - 2.0 * n.z * n.z))
	var basis_t := refl * eye.basis * Basis.from_scale(Vector3(-1, 1, 1))
	if upside_down:
		basis_t = basis_t * Basis(Vector3(0, 0, 1), PI)
	var xf := Transform3D(basis_t, reflect_point(eye.origin, p, n))
	# The plane in the eye's own (unreflected) space, kept side = behind the glass as the eye sees it.
	var inv := eye.affine_inverse()
	var p_e: Vector3 = inv * p
	var n_e: Vector3 = (inv.basis * n).normalized()
	var clip := Vector4(-n_e.x, -n_e.y, -n_e.z, n_e.dot(p_e))
	var o := oblique(proj, clip) if use_oblique else proj
	var ov := flip_x() * o * flip_x()
	# Culling frustum: the eye frustum's extents at its near plane, x mirrored (the camera's x axis is flipped).
	var near := proj.get_z_near()
	var far := proj.get_z_far()
	var l := near * (proj.z.x - 1.0) / proj.x.x
	var r := near * (proj.z.x + 1.0) / proj.x.x
	var b := near * (proj.z.y - 1.0) / proj.y.y
	var t := near * (proj.z.y + 1.0) / proj.y.y
	var height := t - b
	var width := r - l
	var h := maxf(height, width / maxf(aspect, 0.01)) * margin
	return {"transform": xf, "override": ov, "frustum": {"size": h, "offset": Vector2(-(l + r) * 0.5, (b + t) * 0.5), "near": near, "far": far}}


## Is the glass (a rectangle of corners `corners`, plane normal `n`) in front of the eye and inside its frustum?
static func glass_visible(eye: Transform3D, proj: Projection, corners: Array, p: Vector3, n: Vector3) -> bool:
	if (eye.origin - p).dot(n) <= 0.0:
		return false
	var inv := eye.affine_inverse()
	var clips := []
	for c in corners:
		var v: Vector3 = inv * c
		clips.append(proj * Vector4(v.x, v.y, v.z, 1.0))
	# the glass is out of sight if all four corners are outside the same clip plane (left, right, bottom, top, behind)
	var tests := [
		func(k: Vector4): return k.x < -k.w, func(k: Vector4): return k.x > k.w,
		func(k: Vector4): return k.y < -k.w, func(k: Vector4): return k.y > k.w,
		func(k: Vector4): return k.w <= 0.0]
	for t in tests:
		if clips.all(t):
			return false
	return true


# ---- every frame ----------------------------------------------------------------------------------

## The eyes now: [{"transform", "projection", "size"}] (two in a headset, one on the desktop, none when there is no
## camera to look through).
func current_eyes() -> Array:
	if source_camera == null or not source_camera.is_inside_tree():
		return []
	var out := []
	var iface := XRServer.primary_interface
	if use_xr.call() and iface != null and iface.get_tracking_status() != XRInterface.XR_NOT_TRACKING:
		var sz := Vector2i(iface.get_render_target_size())
		var aspect := float(sz.x) / maxf(sz.y, 1)
		for v in mini(iface.get_view_count(), 2):
			out.append({"transform": iface.get_transform_for_view(v, XRServer.world_origin), "projection": iface.get_projection_for_view(v, aspect, source_camera.near, source_camera.far), "size": sz})
	else:
		var vp := source_camera.get_viewport()
		out.append({"transform": source_camera.global_transform, "projection": source_camera.get_camera_projection(), "size": Vector2i(vp.get_visible_rect().size)})
	return out


func update_views() -> void:
	if not _active:
		return
	apply_eyes(current_eyes())


## Drive the views from `eyes` (the tests give two explicit eyes without a headset).
func apply_eyes(eyes: Array) -> void:
	if not _active or quad == null:
		return
	while views.size() < eyes.size():
		views.append(_new_view(views.size()))
	while views.size() > eyes.size() and not views.is_empty():
		(views.pop_back()["vp"] as SubViewport).queue_free()
	var p := global_position
	var n := plane_normal()
	var half := size * 0.5
	var corners := []
	for sx in [-1.0, 1.0]:
		for sy in [-1.0, 1.0]:
			corners.append(global_transform * Vector3(half.x * sx, half.y * sy, 0.0))
	visible_now = false
	last = []
	var env := _view_environment()
	for i in eyes.size():
		var e: Dictionary = eyes[i]
		var vp: SubViewport = views[i]["vp"]
		var cam: Camera3D = views[i]["cam"]
		var sz: Vector2i = e["size"]
		if vp.size != sz:
			vp.size = sz
		var seen := glass_visible(e["transform"], e["projection"], corners, p, n)
		visible_now = visible_now or seen
		var rv := reflected_view(e["transform"], e["projection"], p, n, float(sz.x) / maxf(sz.y, 1), fault != "mirror-no-oblique", 1.15, fault == "mirror-upside-down")
		var fr: Dictionary = rv["frustum"]
		cam.cull_mask = cull_mask
		cam.environment = env
		if source_camera != null:
			cam.attributes = source_camera.attributes
			cam.compositor = source_camera.compositor
		cam.set_frustum(fr["size"], fr["offset"], fr["near"], fr["far"])
		cam.global_transform = rv["transform"]
		if not ("override_projection" in cam):
			# A stock engine (no patch 0008): a mirror drawn without the override would show the wrong picture, so draw none.
			if not _warned:
				_warned = true
				push_warning("mirror_planar: this engine has no Camera3D.override_projection (engine patch 0008): the mirror is off")
			override_supported = false
			quad.visible = false
			for v in views:
				(v["vp"] as SubViewport).render_target_update_mode = SubViewport.UPDATE_DISABLED
			visible_now = false
			return
		cam.set("override_projection", rv["override"])
		last.append({"transform": rv["transform"], "override": rv["override"], "size": sz, "visible": seen})
	for i in views.size():
		(views[i]["vp"] as SubViewport).render_target_update_mode = SubViewport.UPDATE_ALWAYS if visible_now else SubViewport.UPDATE_DISABLED


## The environment the mirror cameras draw with: the main view's, with what the main view applies to the glass left
## off (tonemap, exposure, glow, colour adjustments), so those are applied once, to the picture of the glass.
func _view_environment() -> Environment:
	var src: Environment = null
	if source_camera != null:
		src = source_camera.environment
		if src == null and source_camera.get_world_3d() != null:
			src = source_camera.get_world_3d().environment
	if src != _env_src:
		_env_src = src
		_env_copy = null
		if src != null:
			_env_copy = src.duplicate() as Environment
			_env_copy.tonemap_mode = Environment.TONE_MAPPER_LINEAR
			_env_copy.tonemap_exposure = 1.0
			_env_copy.tonemap_white = 1.0
			_env_copy.glow_enabled = false
			_env_copy.adjustment_enabled = false
	return _env_copy
