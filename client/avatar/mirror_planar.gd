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
const Body := preload("res://avatar/body.gd")

const SHADER := "shader_type spatial;
render_mode unshaded, cull_back, fog_disabled, depth_draw_opaque;
// The eye's own pixel: the texture holds the picture flipped left to right (see mirror_planar.gd), so flip it back.
uniform sampler2D tex_left : filter_linear, repeat_disable;
uniform sampler2D tex_right : filter_linear, repeat_disable;
// 1.0 while that eye's view rendered this frame; 0.0 for an eye that is not drawn (too close to the glass, or looking away):
// its texture is then stale, so the glass shows a neutral dark fill for it instead.
uniform float live_left = 1.0;
uniform float live_right = 1.0;
void fragment() {
	vec2 uv = vec2(1.0 - SCREEN_UV.x, SCREEN_UV.y);
	vec3 c = (VIEW_INDEX == 0) ? texture(tex_left, uv).rgb : texture(tex_right, uv).rgb;
	float live = (VIEW_INDEX == 0) ? live_left : live_right;
	c = mix(vec3(0.02), c, live);
	ALBEDO = c;
}
"

const MIN_SCALE := 0.5
const MAX_SCALE := 1.0
## The clip plane sits this far behind the glass as the eye sees it: things on the room side closer than this to the
## glass are not drawn (a thin gap nobody sees), and the plane never passes through the eye, whatever the eye does.
const PLANE_OFFSET := 0.004
## An eye closer than this to the glass plane (or behind it) does not render the mirror: it sees the glass edge-on or not at all.
const CLEARANCE := 0.02

var size := Vector2(1.2, 2.0): set = set_size # metres, the glass (resized in place while active)
## What the reflection draws: avatars and the room. Never the first-person body, the menus, keyboard, lasers, dots, HUD
## and status text (Body.NO_MIRROR); the owner also leaves out the mirror's own layer.
var cull_mask := 0xFFFFF & ~(Body.LOCAL_FIRST | Body.NO_MIRROR)
var glass_layer := 1 << 16 # the glass quad's layer (drawn by the player's own camera only)
var msaa := Viewport.MSAA_4X
var source_camera: Camera3D # the player's camera: environment, near/far, and the eye in desktop mode
var use_xr: Callable = func(): return false # true when a headset session is running

var quad: MeshInstance3D # null until active
var views: Array = [] # [{"vp": SubViewport, "cam": Camera3D}] while active
var resolution_scale := 1.0: set = set_resolution_scale
var visible_now := false # was the glass potentially visible at the last update
var last := [] # per view of the last update: {"visible": bool} and, when it rendered, "transform", "override", "size"
var override_supported := true

var _active := false
var _material: ShaderMaterial
var _env_src: Environment
var _env_copy: Environment
var _env_props: PackedStringArray = []
var _eye_sizes: Array = [] # per view: the eye's own size, before resolution_scale
var _warned := false
## Test-only (PRIM_FAULT, gated): "mirror-msaa-off", "mirror-no-oblique", "mirror-no-flip", "mirror-srgb-twice", "mirror-upside-down",
## "mirror-no-offset" (no plane offset, no clearance), "mirror-no-eye-gating", "mirror-ignore-visibility", "mirror-scale-3d",
## "mirror-ui-visible", "mirror-env-frozen", "mirror-symmetric-projection", "mirror-swap-eyes", "mirror-light-scale", "mirror-early-eyes" (reads the eyes at frame_pre_draw),
## "mirror-stale-eye" (a dead eye still shows its last texture), "mirror-fallback-env" (the world's fallback environment is not resolved),
## "mirror-thread-signal" (subscribes to the signal even with a render thread)
var fault := ""
## Test-only: eyes from here instead of the camera or the headset ([{"transform", "projection", "size"}]).
var eyes_source: Callable
## The engine point after the XR views are located (engine patch 0009). Camera state is set from it with RenderingServer
## calls, which the draw of the same frame uses; nodes set from `frame_pre_draw` land a frame later.
const LOCATED := &"frame_views_located"
var _quiet := 0 # frames without the signal while a headset is in use
var _signal_mode := false
var thread_refused := false # a headset with a render thread of its own: this mirror draws nothing, one warning


func set_size(s: Vector2) -> void:
	size = s
	if quad != null:
		(quad.mesh as QuadMesh).size = s


func is_active() -> bool:
	return _active


func set_resolution_scale(s: float) -> void:
	resolution_scale = clampf(s, MIN_SCALE, MAX_SCALE)
	for i in views.size():
		_apply_scale(views[i]["vp"], _eye_sizes[i] if i < _eye_sizes.size() and _eye_sizes[i] is Vector2i else Vector2i.ZERO)


# ---- on / off -------------------------------------------------------------------------------------

func set_active(on: bool) -> void:
	if on == _active:
		return
	_active = on
	if on:
		_build_quad()
		resume_updates()
		if not RenderingServer.frame_pre_draw.is_connected(_watch):
			RenderingServer.frame_pre_draw.connect(_watch)
	else:
		pause_updates()
		if RenderingServer.frame_pre_draw.is_connected(_watch):
			RenderingServer.frame_pre_draw.disconnect(_watch)
		_free_views()
		if quad != null:
			quad.queue_free()
			quad = null
		_material = null
		_env_src = null
		_env_copy = null
		_eye_sizes = []
		last = []
		visible_now = false


## Whether this engine has the point after the XR views are located (engine patch 0009).
static func views_signal_available() -> bool:
	return RenderingServer.has_signal(LOCATED)


## True when the renderer has a thread of its own (project setting). The located-views signal is not emitted then.
static func thread_separate() -> bool:
	return int(ProjectSettings.get_setting("rendering/driver/threads/thread_model", 1)) == 2


## Where the mirror updates: the located-views signal when the engine has it and it is emitted (a renderer without a
## thread of its own), else `frame_pre_draw`. A desktop session does not mind the one-period-old pose there, so it keeps
## drawing; a headset session with a render thread is refused in `_watch`.
static func update_point(has_signal: bool, separate: bool, flt := "") -> StringName:
	if flt == "mirror-thread-signal": # the fault: subscribe to the signal whenever it exists, though it is not emitted with a render thread
		return LOCATED if has_signal else &"frame_pre_draw"
	return LOCATED if has_signal and not separate else &"frame_pre_draw"


## The mirror updates from the located-views signal when the engine has it, else from `frame_pre_draw` (which reads
## the previous frame's headset poses). The fault "mirror-early-eyes" takes the early point on purpose.
func resume_updates() -> void:
	pause_updates()
	_signal_mode = update_point(views_signal_available(), thread_separate(), fault) == LOCATED and fault != "mirror-early-eyes"
	RenderingServer.connect(LOCATED if _signal_mode else &"frame_pre_draw", update_views)


func pause_updates() -> void:
	for nm in [&"frame_pre_draw", LOCATED]:
		if RenderingServer.has_signal(nm) and RenderingServer.is_connected(nm, update_views):
			RenderingServer.disconnect(nm, update_views)


func updates_connected() -> bool:
	for nm in [&"frame_pre_draw", LOCATED]:
		if RenderingServer.has_signal(nm) and RenderingServer.is_connected(nm, update_views):
			return true
	return false


## Every frame, early: with a headset, the engine must either give the located-views signal or run the renderer on the
## main thread; otherwise the poses are not readable and the mirror hides itself (one warning) instead of guessing.
func _watch() -> void:
	if not _active or not use_xr.call():
		_quiet = 0
		return
	var separate := thread_separate()
	if _signal_mode:
		_quiet += 1
	if (_signal_mode and _quiet > 3) or (not _signal_mode and separate and fault != "mirror-early-eyes"):
		if not thread_refused:
			thread_refused = true
			push_warning("mirror_planar: the headset's eye poses cannot be read here (the renderer has a thread of its own): the mirror is off")
		if quad != null:
			quad.visible = false
		_set_updates([])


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
	var first := (i == 0) != (fault == "mirror-swap-eyes")
	_material.set_shader_parameter("tex_left" if first else "tex_right", vp.get_texture())
	return {"vp": vp, "cam": cam}


## The viewport is `resolution_scale` times the eye's size (its own pixels, so the texture is that size); the glass
## samples it by screen position, bilinear, whatever its size.
func _apply_scale(vp: SubViewport, eye_size: Vector2i) -> void:
	if fault == "mirror-scale-3d":
		vp.scaling_3d_mode = Viewport.SCALING_3D_MODE_BILINEAR
		vp.scaling_3d_scale = resolution_scale
		if eye_size != Vector2i.ZERO and vp.size != eye_size:
			vp.size = eye_size
		return
	vp.scaling_3d_scale = 1.0
	if eye_size == Vector2i.ZERO:
		return
	var sz := Vector2i(maxi(1, roundi(eye_size.x * resolution_scale)), maxi(1, roundi(eye_size.y * resolution_scale)))
	if vp.size != sz:
		vp.size = sz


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
static func reflected_view(eye: Transform3D, proj: Projection, p: Vector3, n: Vector3, aspect: float, use_oblique := true, margin := 1.15, upside_down := false, offset := PLANE_OFFSET, guard := true) -> Dictionary:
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
	var clip := Vector4(-n_e.x, -n_e.y, -n_e.z, n_e.dot(p_e) - offset)
	var o := proj
	if use_oblique:
		var q := Vector4((signf(clip.x) + proj.z.x) / proj.x.x, (signf(clip.y) + proj.z.y) / proj.y.y, -1.0, (1.0 + proj.z.z) / proj.w.z)
		if guard and (not is_finite(q.x) or not is_finite(q.y) or not is_finite(q.w) or absf(clip.dot(q)) < 1e-6 or clip.w > -1e-6):
			return {"valid": false}
		o = oblique(proj, clip)
	var ov := flip_x() * o * flip_x()
	if guard and (not _finite_projection(ov) or absf(ov.determinant()) < 1e-12):
		return {"valid": false}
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
	return {"valid": true, "transform": xf, "override": ov, "frustum": {"size": h, "offset": Vector2(-(l + r) * 0.5, (b + t) * 0.5), "near": near, "far": far}}


static func _finite_projection(m: Projection) -> bool:
	for c in [m.x, m.y, m.z, m.w]:
		if not (is_finite(c.x) and is_finite(c.y) and is_finite(c.z) and is_finite(c.w)):
			return false
	return true


## Is the glass (a rectangle of corners `corners`, plane normal `n`) in front of the eye (at least `clearance` from
## its plane) and inside its frustum?
static func glass_visible(eye: Transform3D, proj: Projection, corners: Array, p: Vector3, n: Vector3, clearance := CLEARANCE) -> bool:
	if (eye.origin - p).dot(n) <= clearance:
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
	if eyes_source.is_valid():
		return eyes_source.call()
	if source_camera == null or not source_camera.is_inside_tree():
		return []
	var out := []
	var iface := XRServer.primary_interface
	if use_xr.call() and iface != null and iface.is_initialized(): # a lost track keeps the headset's two views (their last poses)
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
	_quiet = 0
	if thread_refused:
		return
	apply_eyes(current_eyes())


## Drive the views from `eyes` (the tests give two explicit eyes without a headset). Each eye is judged alone: an eye
## that does not see the glass (or sees it from closer than CLEARANCE, or whose reflected view would be degenerate)
## gets no matrix, no render, and does not hold the other eye back.
func apply_eyes(eyes: Array) -> void:
	if not _active or quad == null:
		return
	while views.size() < eyes.size():
		views.append(_new_view(views.size()))
	while views.size() > eyes.size() and not views.is_empty():
		(views.pop_back()["vp"] as SubViewport).queue_free()
	_eye_sizes.resize(eyes.size())
	for k in _eye_sizes.size():
		if not (_eye_sizes[k] is Vector2i):
			_eye_sizes[k] = Vector2i.ZERO
	visible_now = false
	last = []
	var render: Array = []
	render.resize(eyes.size())
	render.fill(false)
	if not views.is_empty() and not ("override_projection" in (views[0]["cam"] as Camera3D)):
		# A stock engine (no patch 0008): a mirror drawn without the override would show the wrong picture, so draw none.
		if not _warned:
			_warned = true
			push_warning("mirror_planar: this engine has no Camera3D.override_projection (engine patch 0008): the mirror is off")
		override_supported = false
		quad.visible = false
		_set_updates(render)
		return
	if not is_visible_in_tree() and fault != "mirror-ignore-visibility":
		for i in eyes.size():
			last.append({"visible": false})
		_set_updates(render)
		return
	var p := global_position
	var n := plane_normal()
	var half := size * 0.5
	var corners := []
	for sx in [-1.0, 1.0]:
		for sy in [-1.0, 1.0]:
			corners.append(global_transform * Vector3(half.x * sx, half.y * sy, 0.0))
	var env := _view_environment()
	var no_offset := fault == "mirror-no-offset"
	for i in eyes.size():
		var e: Dictionary = eyes[i]
		var vp: SubViewport = views[i]["vp"]
		var cam: Camera3D = views[i]["cam"]
		var sz: Vector2i = e["size"]
		_eye_sizes[i] = sz
		_apply_scale(vp, sz)
		var proj: Projection = e["projection"]
		if fault == "mirror-symmetric-projection": # the fault: a symmetric frustum of the same height
			proj = Projection.create_perspective(rad_to_deg(proj.get_fov()), float(sz.x) / maxf(sz.y, 1), proj.get_z_near(), proj.get_z_far())
		var seen := fault == "mirror-no-eye-gating" or glass_visible(e["transform"], proj, corners, p, n, -1e9 if no_offset else CLEARANCE)
		if not seen:
			cam.set("override_projection", Projection(Vector4(), Vector4(), Vector4(), Vector4())) # no matrix for an eye that renders nothing
			last.append({"visible": false})
			continue
		var rv := reflected_view(e["transform"], proj, p, n, float(sz.x) / maxf(sz.y, 1), fault != "mirror-no-oblique", 1.15, fault == "mirror-upside-down", 0.0 if no_offset else PLANE_OFFSET, not no_offset)
		if not rv["valid"]:
			cam.set("override_projection", Projection(Vector4(), Vector4(), Vector4(), Vector4()))
			last.append({"visible": false, "valid": false})
			continue
		var fr: Dictionary = rv["frustum"]
		var ov: Projection = rv["override"]
		if fault == "mirror-light-scale": # the fault: the picture is drawn with a stretched x, the culling frustum is not
			ov.x.x *= 1.12
		cam.cull_mask = cull_mask | (Body.NO_MIRROR if fault == "mirror-ui-visible" else 0)
		cam.environment = env
		if source_camera != null:
			cam.attributes = source_camera.attributes
			cam.compositor = source_camera.compositor
		cam.set_frustum(fr["size"], fr["offset"], fr["near"], fr["far"])
		cam.global_transform = rv["transform"]
		RenderingServer.camera_set_transform(cam.get_camera_rid(), rv["transform"]) # now, not at the next scene-tree update
		cam.set("override_projection", ov)
		render[i] = true
		visible_now = true
		last.append({"visible": true, "transform": rv["transform"], "override": ov, "size": sz})
	_set_updates(render)


func _set_updates(render: Array) -> void:
	for i in views.size():
		var on: bool = i < render.size() and render[i]
		(views[i]["vp"] as SubViewport).render_target_update_mode = SubViewport.UPDATE_ALWAYS if on else SubViewport.UPDATE_DISABLED
		if _material != null:
			var first := (i == 0) != (fault == "mirror-swap-eyes")
			_material.set_shader_parameter("live_left" if first else "live_right", 1.0 if (on or fault == "mirror-stale-eye") else 0.0)


## The environment the mirror cameras draw with: the main view's, with what the main view applies to the glass left
## off (tonemap, exposure, glow, colour adjustments), so those are applied once, to the picture of the glass. A copy
## made when the source changes and brought up to date each frame, so an edit of the source in place (ambient light,
## fog, the sky) shows in the reflection at once.
func _view_environment() -> Environment:
	var src: Environment = null
	if source_camera != null:
		src = source_camera.environment
		var world := source_camera.get_world_3d()
		if src == null and world != null:
			src = world.environment
		if src == null and world != null and fault != "mirror-fallback-env":
			src = world.fallback_environment # the renderer resolves this one when the camera and the world have none
	if src != _env_src:
		_env_src = src
		_env_copy = null
		_env_props = []
		if src != null:
			_env_copy = src.duplicate() as Environment
			for pr in src.get_property_list():
				var nm: String = pr["name"]
				if (int(pr["usage"]) & PROPERTY_USAGE_STORAGE) != 0 and not nm.begins_with("resource_") and nm != "script" and not nm.begins_with("tonemap_") and nm != "glow_enabled" and nm != "adjustment_enabled":
					_env_props.append(nm)
			_force_linear(_env_copy)
	elif _env_copy != null and fault != "mirror-env-frozen":
		for nm in _env_props:
			var v = src.get(nm)
			if _env_copy.get(nm) != v:
				_env_copy.set(nm, v)
	return _env_copy


func _force_linear(e: Environment) -> void:
	e.tonemap_mode = Environment.TONE_MAPPER_LINEAR
	e.tonemap_exposure = 1.0
	e.tonemap_white = 1.0
	e.glow_enabled = false
	e.adjustment_enabled = false
