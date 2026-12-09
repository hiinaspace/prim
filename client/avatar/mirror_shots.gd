extends Node
## The mirror's own oracles, in pixels (run from fit_shots.gd, with the Fit mirror on; `tools/test-fit-shots.py`). Each is
## made to fail by a PRIM_FAULT value of mirror_planar.gd (debug builds only):
##
##   geometry   a marker seen only in the mirror (third-person layer) lands within 2 px of where optics put it, for the
##              viewer head-on, 30 degrees off-axis, rolled 20 degrees, low and high.     fault: mirror-no-flip
##   stereo     two explicit eyes (no headset): each eye's own picture holds the marker where that eye's projection
##              puts it (2 px), the disparity has the right sign, and a marker twice as far behind the glass has half
##              the disparity.                                                              fault: mirror-no-flip
##   sky        the sky's gradient in the glass points the way it does in a direct view, flat and rolled 20 degrees.
##                                                                                          fault: mirror-upside-down
##   brightness an unshaded grey card seen in the glass is within 3% of the same card seen directly, under the linear
##              and the filmic tonemapper, and with the filmic one only as World3D.fallback_environment.
##                                                                    faults: mirror-srgb-twice, mirror-fallback-env
##   dead eye   an eye inside the clearance is not drawn and the glass shows a dark fill, not its last picture.
##                                                                                          fault: mirror-stale-eye
##   edge       a tilted white square on black has anti-aliased edge pixels in the glass.   fault: mirror-msaa-off
##   leak       a ball behind the glass does not show in the reflection.                    fault: mirror-no-oblique
##   stereo     (above) uses two different asymmetric frusta at the window's size and also checks the final sampled eye;
##              faults: mirror-symmetric-projection, mirror-swap-eyes.
##   sky landmark two sky discs in the glass's own picture are where a plain camera at the independently computed
##              reflected pose puts them, for five yaw/pitch/roll poses.   fault: mirror-upside-down (engine: old patch)
##   lights     an omni light by the glass and a directional shadow draw as they do from the reflected pose.
##                                                                                          fault: mirror-light-scale
##   ui layer   an overlay-layer object (menu, laser, dot, status text) is not drawn in the glass.  fault: mirror-ui-visible
##   environment an in-place edit of the source environment shows in the glass.             fault: mirror-env-frozen
##   size       resolution_scale 0.5 halves the viewport's own size and its texture.       fault: mirror-scale-3d
##   off        with the mirror off there is no SubViewport and no Camera3D left from it.
##   override   a Camera3D with override_projection draws a different picture but culls with its own frustum
##                                                                                          fault: mirror-override-noop
##
## Stock engines (no patch 0008) take the `stock` path: the mirror hides itself, nothing crashes.

const Body := preload("res://avatar/body.gd")
const MirrorPlanar := preload("res://avatar/mirror_planar.gd")

var s # the fit_shots.gd node: _check, _shot, _frames, _blob, app, dir
var mirror
var look: Camera3D
var report := {}
var _eyes: Array = []
var _fault := ""

const MAG := Color(1, 0, 1)
const CYN := Color(0, 1, 1)
const YEL := Color(1, 1, 0)
const GRN := Color(0, 1, 0)


func _process(_dt: float) -> void:
	if not _eyes.is_empty() and mirror != null and mirror.is_active():
		mirror.apply_eyes(_eyes)


func _unit(c: Color, layers: int, pos: Vector3, r: float) -> MeshInstance3D:
	var m := MeshInstance3D.new()
	var sp := SphereMesh.new()
	sp.radius = r
	sp.height = r * 2.0
	m.mesh = sp
	var mat := StandardMaterial3D.new()
	mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	mat.albedo_color = c
	m.material_override = mat
	m.layers = layers
	m.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	s.app.add_child(m)
	m.global_position = pos
	return m


func _card(c: Color, layers: int, xf: Transform3D, size: Vector2) -> MeshInstance3D:
	var m := MeshInstance3D.new()
	var q := QuadMesh.new()
	q.size = size
	m.mesh = q
	var mat := StandardMaterial3D.new()
	mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	mat.albedo_color = c
	mat.cull_mode = BaseMaterial3D.CULL_DISABLED
	m.material_override = mat
	m.layers = layers
	m.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	s.app.add_child(m)
	m.global_transform = xf
	return m


func _env(tonemap: int) -> Environment:
	var e := Environment.new()
	e.background_mode = Environment.BG_SKY
	var sm := ProceduralSkyMaterial.new()
	sm.sky_top_color = Color(0.9, 0.9, 0.9)
	sm.sky_horizon_color = Color(0.5, 0.5, 0.5)
	sm.ground_horizon_color = Color(0.3, 0.3, 0.3)
	sm.ground_bottom_color = Color(0.03, 0.03, 0.03)
	sm.sun_angle_max = 0.0
	sm.sun_curve = 0.0001
	var sky := Sky.new()
	sky.sky_material = sm
	e.sky = sky
	e.ambient_light_source = Environment.AMBIENT_SOURCE_DISABLED
	e.tonemap_mode = tonemap
	e.fog_enabled = false
	return e


## Put the viewer: at `eye`, looking at `target`, rolled by `roll_deg` about its own forward.
func _view(eye: Vector3, target: Vector3, roll_deg := 0.0) -> void:
	var b := Basis.looking_at((target - eye).normalized(), Vector3.UP)
	b = b * Basis(Vector3(0, 0, 1), deg_to_rad(roll_deg))
	look.global_transform = Transform3D(b, eye)


func _px(eye_xf: Transform3D, proj: Projection, pt: Vector3, size: Vector2) -> Vector2:
	var v: Vector3 = eye_xf.affine_inverse() * pt
	var c: Vector4 = proj * Vector4(v.x, v.y, v.z, 1.0)
	return Vector2((c.x / c.w * 0.5 + 0.5) * size.x, (1.0 - (c.y / c.w * 0.5 + 0.5)) * size.y)


func _rect() -> Rect2i:
	var q: MeshInstance3D = mirror.quad
	var lo := Vector2(1e9, 1e9)
	var hi := Vector2(-1e9, -1e9)
	for sx in [-0.6, 0.6]:
		for sy in [-1.0, 1.0]:
			var p: Vector2 = look.unproject_position(q.global_transform * Vector3(sx, sy, 0.0))
			lo = Vector2(minf(lo.x, p.x), minf(lo.y, p.y))
			hi = Vector2(maxf(hi.x, p.x), maxf(hi.y, p.y))
	return Rect2i(Vector2i(lo), Vector2i(hi - lo))


func _lum(c: Color) -> float:
	return c.r * 0.2126 + c.g * 0.7152 + c.b * 0.0722


func _hide_extras(on: bool) -> void:
	for m in s.markers.values():
		m.visible = not on
	s.app.fit.set_overlay(not on)
	var b = s.app.local_body.body
	if b != null:
		b.visible = not on


func run(shots, main_fault: String) -> Dictionary:
	s = shots
	_fault = main_fault
	mirror = s.app.fit.mirror_root
	var fault: String = main_fault
	# look: the viewer; the mirror draws for it
	look = Camera3D.new()
	look.cull_mask = s.app.camera.cull_mask
	look.fov = s.app.camera.fov
	s.app.add_child(look)
	look.current = true
	mirror.source_camera = look
	_hide_extras(true)
	var e0 := _env(Environment.TONE_MAPPER_LINEAR)
	look.environment = e0
	var m_pos: Vector3 = mirror.global_position
	var n: Vector3 = mirror.plane_normal()
	var tang: Vector3 = mirror.global_transform.basis.x.normalized()
	report["mirror"] = {"at": [m_pos.x, m_pos.y, m_pos.z], "n": [n.x, n.y, n.z]}
	await s._frames(10)
	await _geometry(m_pos, n, tang)
	await _stereo(m_pos, n, tang)
	await _dead_eye(m_pos, n, tang)
	await _timing(m_pos, n, tang)
	await _sky(m_pos, n)
	await _brightness(m_pos, n, tang)
	await _edge(m_pos, n)
	await _leak(m_pos, n)
	await _sky_landmark(m_pos, n, tang)
	await _lights(m_pos, n, tang)
	await _ui_layer(m_pos, n, tang)
	await _env_follow(m_pos, n)
	await _override()
	await _off()
	await _cost(m_pos, n)
	# restore
	look.queue_free()
	mirror.source_camera = s.app.camera
	s.app.camera.current = true
	_hide_extras(false)
	_eyes = []
	return report


# ---- geometry ----------------------------------------------------------------------------------------

func _geometry(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	# markers on the viewer's side, seen only in the mirror: (colour, local offset u along the glass, v up, d out of the glass)
	var spec := [[MAG, -0.25, 0.35, 0.5], [CYN, 0.25, 0.35, 0.9], [YEL, -0.2, 1.4, 0.7], [GRN, 0.2, 1.4, 0.4]]
	var pts := []
	for sp in spec:
		var p: Vector3 = m_pos + tang * float(sp[1]) + Vector3(0, float(sp[2]) - 1.0, 0) + n * float(sp[3])
		pts.append({"c": sp[0], "p": p, "node": _unit(sp[0], Body.LOCAL_THIRD, p, 0.03)})
	var poses := {
		"head_on": [m_pos + n * 2.0 + Vector3(0, 0.2, 0), 0.0],
		"off_axis_30": [m_pos + (n * cos(deg_to_rad(30)) + tang * sin(deg_to_rad(30))) * 2.0 + Vector3(0, 0.2, 0), 0.0],
		"roll_20": [m_pos + n * 2.0 + Vector3(0, 0.2, 0), 20.0],
		"low": [m_pos + n * 2.0 + Vector3(0, -0.4, 0), 0.0],
		"high": [m_pos + n * 2.0 + Vector3(0, 0.9, 0), 0.0],
	}
	var out := {}
	for k in poses:
		_view(poses[k][0], m_pos + Vector3(0, 0.0, 0), poses[k][1])
		await s._frames(8)
		var img: Image = await s._shot("m_geom_" + k)
		var rect := _rect()
		var worst := 0.0
		var seen := 0
		var rows := []
		for pt in pts:
			var v: Vector3 = MirrorPlanar.reflect_point(pt["p"], m_pos, n)
			var want: Vector2 = look.unproject_position(v)
			var blob: Dictionary = s._blob(img, pt["c"], rect)
			if blob["n"] < 12:
				rows.append({"c": str(pt["c"]), "n": blob["n"], "want": [want.x, want.y]})
				continue
			seen += 1
			var err := Vector2(blob["x"], blob["y"]).distance_to(want)
			worst = maxf(worst, err)
			rows.append({"c": str(pt["c"]), "n": blob["n"], "want": [want.x, want.y], "got": [blob["x"], blob["y"]], "err": err})
		out[k] = {"seen": seen, "worst_px": worst, "rows": rows}
		s._check("geometry %s: all four markers in the glass, each within 2 px of where optics put it" % k, seen == 4 and worst <= 2.0, {"seen": seen, "worst_px": worst})
	report["geometry"] = out
	for pt in pts:
		pt["node"].queue_free()


# ---- stereo ------------------------------------------------------------------------------------------

func _stereo(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	var eye_c: Vector3 = m_pos + n * 1.5 + Vector3(0, 0.2, 0)
	_view(eye_c, m_pos)
	var cb: Basis = look.global_transform.basis
	var ipd := 0.064
	var sz := Vector2i(s.get_viewport().get_visible_rect().size) # the eyes are as big as the window: the glass then shows each eye's own pixels
	# two different asymmetric frusta, as a headset's eyes have
	var near := 0.05
	var hh := near * tan(deg_to_rad(look.fov) * 0.5)
	var ww := hh * float(sz.x) / sz.y
	var proj0 := Projection.create_frustum(-ww * 1.10, ww * 0.90, -hh * 1.04, hh * 0.96, near, 100.0)
	var proj1 := Projection.create_frustum(-ww * 0.92, ww * 1.08, -hh * 0.97, hh * 1.03, near, 100.0)
	var projs := [proj0, proj1]
	var xl := Transform3D(cb, eye_c - cb.x * ipd * 0.5)
	var xr := Transform3D(cb, eye_c + cb.x * ipd * 0.5)
	# two virtual points behind the glass, one twice as far (along the viewing axis) as the other
	var fwd := -cb.z
	var a_v: Vector3 = eye_c + fwd * 2.5 + cb.x * -0.12 + cb.y * 0.05
	var b_v: Vector3 = eye_c + fwd * 5.0 + cb.x * 0.30 + cb.y * 0.05
	var a_p: Vector3 = MirrorPlanar.reflect_point(a_v, m_pos, n)
	var b_p: Vector3 = MirrorPlanar.reflect_point(b_v, m_pos, n)
	var na := _unit(MAG, Body.LOCAL_THIRD, a_p, 0.04)
	var nb := _unit(CYN, Body.LOCAL_THIRD, b_p, 0.08)
	mirror.pause_updates()
	_eyes = [{"transform": xl, "projection": proj0, "size": sz}, {"transform": xr, "projection": proj1, "size": sz}]
	await s._frames(10)
	var res := {}
	for i in 2:
		var tex: Image = mirror.views[i]["vp"].get_texture().get_image()
		tex.save_png(s.dir.path_join("m_stereo_eye%d_raw.png" % i))
		var xf: Transform3D = xl if i == 0 else xr
		var whole := Rect2i(Vector2i.ZERO, tex.get_size())
		var ba: Dictionary = s._blob(tex, MAG, whole)
		var bb: Dictionary = s._blob(tex, CYN, whole)
		res["eye%d" % i] = {"size": [tex.get_width(), tex.get_height()], "a": ba, "b": bb}
		var wa := _px(xf, projs[i], a_v, Vector2(sz))
		var wb := _px(xf, projs[i], b_v, Vector2(sz))
		# the texture holds the picture flipped left to right
		var ga := Vector2(tex.get_width() - ba["x"], ba["y"])
		var gb := Vector2(tex.get_width() - bb["x"], bb["y"])
		res["eye%d" % i]["err_a"] = ga.distance_to(wa)
		res["eye%d" % i]["err_b"] = gb.distance_to(wb)
		res["eye%d" % i]["got_a"] = [ga.x, ga.y]
		res["eye%d" % i]["want_a"] = [wa.x, wa.y]
		s._check("stereo: eye %d's own picture holds both markers where its own asymmetric projection puts them (2 px)" % i, ba["n"] >= 8 and bb["n"] >= 8 and ga.distance_to(wa) <= 2.0 and gb.distance_to(wb) <= 2.0, {"err_a": ga.distance_to(wa), "err_b": gb.distance_to(wb), "n_a": ba["n"], "n_b": bb["n"]})
	var da: float = (res["eye0"]["got_a"][0] as float) - (res["eye1"]["got_a"][0] as float)
	var wa0 := _px(xl, proj0, a_v, Vector2(sz))
	var wa1 := _px(xr, proj1, a_v, Vector2(sz))
	res["eyes_differ_px"] = wa0.distance_to(wa1)
	s._check("stereo: the two eyes' pictures of the same marker are far apart (different asymmetric frusta, more than 20 px)", wa0.distance_to(wa1) > 20.0, {"px": wa0.distance_to(wa1)})
	# the final sample: the glass of a mono main view samples the left texture, so it shows eye 0's picture at eye 0's own pixel
	var img: Image = await s._shot("m_stereo_main")
	var rect := _rect()
	var bm: Dictionary = s._blob(img, MAG, rect)
	var got_m := Vector2(bm["x"], bm["y"])
	res["main_view_a"] = {"n": bm["n"], "got": [got_m.x, got_m.y], "eye0": [wa0.x, wa0.y], "eye1": [wa1.x, wa1.y]}
	s._check("stereo: what the glass finally shows is the left eye's own picture (the marker at eye 0's pixel within 3 px, not eye 1's)", bm["n"] >= 8 and got_m.distance_to(wa0) <= 3.0 and got_m.distance_to(wa1) > 10.0, {"n": bm["n"], "to_eye0": got_m.distance_to(wa0), "to_eye1": got_m.distance_to(wa1)})
	res["disparity_a"] = da
	s._check("stereo: the left eye sees the marker to the right of where the right eye does, with these frusta the disparity is the frusta's own (sign and size)", absf(da - (wa0.x - wa1.x)) < 2.0, {"got": da, "want": wa0.x - wa1.x})
	var gb0: float = float(mirror.views[0]["vp"].size.x) - float(res["eye0"]["b"]["x"])
	var gb1: float = float(mirror.views[1]["vp"].size.x) - float(res["eye1"]["b"]["x"])
	var wb0 := _px(xl, proj0, b_v, Vector2(sz))
	var wb1 := _px(xr, proj1, b_v, Vector2(sz))
	s._check("stereo: a marker twice as far behind the glass has the disparity optics give it", absf((gb0 - gb1) - (wb0.x - wb1.x)) < 2.0, {"got": gb0 - gb1, "want": wb0.x - wb1.x})
	report["stereo"] = res
	_eyes = []
	mirror.resume_updates()
	na.queue_free()
	nb.queue_free()
	await s._frames(4)


# ---- an eye that is not drawn shows a neutral fill, not its last picture ---------------------------------------------

## The glass of a mono main view samples eye 0's texture. With a live eye the marker is on the glass; the eye then moves to
## 1 cm from the glass (inside the clearance, so its view stops rendering) while the player's camera stays put: the glass
## must show the dark fill, uniformly, and no trace of the marker its texture still holds.
func _dead_eye(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	var eye_c: Vector3 = m_pos + n * 1.5 + Vector3(0, 0.2, 0)
	_view(eye_c, m_pos)
	var cb: Basis = look.global_transform.basis
	var sz := Vector2i(s.get_viewport().get_visible_rect().size)
	var proj := Projection.create_perspective(look.fov, float(sz.x) / sz.y, look.near, look.far)
	var a_v: Vector3 = eye_c - cb.z * 2.5 + cb.y * 0.05
	var na := _unit(MAG, Body.LOCAL_THIRD, MirrorPlanar.reflect_point(a_v, m_pos, n), 0.06)
	_explicit([{"transform": Transform3D(cb, eye_c), "projection": proj, "size": sz}])
	await s._frames(8)
	var img_l: Image = await s._shot("m_dead_live")
	var rect := _rect()
	var bl: Dictionary = s._blob(img_l, MAG, rect)
	_explicit([{"transform": Transform3D(cb, m_pos + n * 0.01 + Vector3(0, 0.2, 0)), "projection": proj, "size": sz}])
	await s._frames(8)
	var img_d: Image = await s._shot("m_dead_dead")
	var bd: Dictionary = s._blob(img_d, MAG, rect)
	var c := Vector2(rect.get_center())
	var p0 := _patch_mean(img_d, c + Vector2(rect.size) * Vector2(0.0, 0.1)) # below the status text that the main view draws over the glass
	var p1 := _patch_mean(img_d, c + Vector2(rect.size) * Vector2(0.2, 0.25))
	var p2 := _patch_mean(img_d, c + Vector2(rect.size) * Vector2(-0.2, 0.25))
	var rendered: bool = mirror.last.size() > 0 and bool(mirror.last[0].get("visible", false))
	report["dead_eye"] = {"live_marker_px": bl["n"], "dead_marker_px": bd["n"], "patches": [p0, p1, p2], "eye_rendered_when_dead": rendered}
	s._check("dead eye: with a live eye the marker is in the glass (control for the next check)", bl["n"] >= 8, {"n": bl["n"]})
	s._check("dead eye: an eye within the clearance is not drawn and the glass shows a uniform dark fill, not that eye's last picture", not rendered and bd["n"] < 2 and p0 < 0.3 and absf(p0 - p1) < 0.02 and absf(p0 - p2) < 0.02, {"marker_px": bd["n"], "patches": [p0, p1, p2], "rendered": rendered})
	_release()
	na.queue_free()
	await s._frames(4)


# ---- the eyes are read after the views are located, and used by the same frame ----------------------------------

var _t_pose := Transform3D.IDENTITY
var _t_idx := 0
var _t_early := Transform3D.IDENTITY
var _t_poses: Array = []
var _t_sz := Vector2i(1280, 720)


func _t_on_early() -> void:
	_t_pose = _t_early


func _t_on_located() -> void:
	_t_idx = 1 - _t_idx
	_t_pose = _t_poses[_t_idx]


## Three eye poses: an early one (set at frame_pre_draw) and two late ones (set at frame_views_located, alternating
## every frame). The mirror must draw with the late one of the frame it draws in: the marker in its raw picture is
## where the late pose of that very frame puts it. A mirror that read the early point draws the early pose; a mirror
## whose camera transform reached the renderer a frame late draws the previous frame's pose.
func _timing(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	if not MirrorPlanar.views_signal_available():
		report["timing"] = {"skipped": "this engine has no frame_views_located (patch 0009)"}
		return
	var cm: int = mirror.cull_mask
	var sz := Vector2i(s.get_viewport().get_visible_rect().size)
	_t_sz = sz
	var up := Vector3(0, 0.2, 0)
	var target := m_pos + up
	_t_early = _eye_pose(m_pos + n * 2.6 + up + Vector3(0, 0.5, 0), target, 0.0, 0.0, 0.0)
	_t_poses = [_eye_pose(m_pos + n * 2.0 + tang * 0.45 + up, target, 0.0, 0.0, 0.0), _eye_pose(m_pos + n * 2.0 + tang * -0.45 + up, target, 0.0, 0.0, 0.0)]
	var mk_v: Vector3 = m_pos - n * 1.5 + up + Vector3(0.0, 0.0, 0.0) # a point in the virtual room, behind the glass
	var mk_p: Vector3 = MirrorPlanar.reflect_point(mk_v, m_pos, n)
	var mk := _unit(MAG, Body.LOCAL_THIRD, mk_p, 0.05)
	mirror.cull_mask = Body.LOCAL_THIRD
	mirror.pause_updates()
	_t_pose = _t_early
	mirror.eyes_source = func(): return [_eye_dict(_t_pose, _t_sz)]
	RenderingServer.frame_pre_draw.connect(_t_on_early)
	RenderingServer.connect(&"frame_views_located", _t_on_located)
	mirror.resume_updates() # connected after ours, so it runs after them
	await s._frames(4)
	var good := 0
	var rows := []
	var proj := Projection.create_perspective(look.fov, float(sz.x) / sz.y, look.near, look.far)
	for k in 8:
		await RenderingServer.frame_post_draw
		var raw := _raw()
		var b: Dictionary = s._blob(raw, MAG, Rect2i(Vector2i.ZERO, raw.get_size()))
		var used: Transform3D = _t_poses[_t_idx]
		var other: Transform3D = _t_poses[1 - _t_idx]
		var want := _px(_rigid_reflection(used, m_pos, n), proj, mk_p, Vector2(sz))
		var wrong := _px(_rigid_reflection(other, m_pos, n), proj, mk_p, Vector2(sz))
		var early := _px(_rigid_reflection(_t_early, m_pos, n), proj, mk_p, Vector2(sz))
		var got := Vector2(b["x"], b["y"])
		var ok: bool = b["n"] >= 30 and got.distance_to(want) <= 2.0
		good += 1 if ok else 0
		rows.append({"idx": _t_idx, "n": b["n"], "got": [got.x, got.y], "late_this_frame": [want.x, want.y], "late_other_frame": [wrong.x, wrong.y], "early": [early.x, early.y], "ok": ok})
	report["timing"] = {"frames_ok": good, "rows": rows, "signal_mode": mirror._signal_mode}
	s._check("timing: the picture of the glass in each of 8 frames is drawn from the eye pose set between frame_pre_draw and the draw, in that same frame (not the early pose, not the previous frame's)", good >= 7 and mirror._signal_mode, {"frames_ok": good})
	RenderingServer.frame_pre_draw.disconnect(_t_on_early)
	RenderingServer.disconnect(&"frame_views_located", _t_on_located)
	mirror.eyes_source = Callable()
	mirror.cull_mask = cm
	mk.queue_free()
	await s._frames(3)


# ---- sky ---------------------------------------------------------------------------------------------

## The direction (degrees, 0 = right, 90 = up on the screen) the luminance grows in `rect`.
func _gradient_angle(img: Image, rect: Rect2i) -> float:
	var gx := 0.0
	var gy := 0.0
	var r := rect.grow(-6).intersection(Rect2i(Vector2i.ZERO, img.get_size()))
	for y in range(r.position.y, r.end.y - 2, 2):
		for x in range(r.position.x, r.end.x - 2, 2):
			var l0 := _lum(img.get_pixel(x, y))
			gx += _lum(img.get_pixel(x + 2, y)) - l0
			gy += l0 - _lum(img.get_pixel(x, y + 2)) # screen y points down
	return rad_to_deg(atan2(gy, gx))


func _sky(m_pos: Vector3, n: Vector3) -> void:
	var cm_look := look.cull_mask
	var cm_mirror: int = mirror.cull_mask
	var out := {}
	for roll in [0.0, 20.0]:
		_view(m_pos + n * 2.0 + Vector3(0, 0.2, 0), m_pos + Vector3(0, 0.2, 0), roll)
		# the glass only: the mirror draws the sky alone
		look.cull_mask = mirror.glass_layer
		mirror.cull_mask = 0
		await s._frames(8)
		var img_m: Image = await s._shot("m_sky_mirror_roll%d" % int(roll))
		var rect := _rect()
		var am := _gradient_angle(img_m, rect)
		# a direct view of the same sky from the same place
		look.cull_mask = 0
		await s._frames(6)
		var img_d: Image = await s._shot("m_sky_direct_roll%d" % int(roll))
		var ad := _gradient_angle(img_d, rect)
		out["roll%d" % int(roll)] = {"mirror_deg": am, "direct_deg": ad}
		var diff := fposmod(am - ad + 180.0, 360.0) - 180.0
		s._check("sky: with a head roll of %d degrees the sky in the glass has the same up as a direct view (within 6 degrees)" % int(roll), absf(diff) < 6.0, {"mirror": am, "direct": ad})
	look.cull_mask = cm_look
	mirror.cull_mask = cm_mirror
	report["sky"] = out


# ---- brightness --------------------------------------------------------------------------------------

func _patch_mean(img: Image, c: Vector2, half := 6) -> float:
	var t := 0.0
	var k := 0
	for y in range(int(c.y) - half, int(c.y) + half + 1):
		for x in range(int(c.x) - half, int(c.x) + half + 1):
			if x >= 0 and y >= 0 and x < img.get_width() and y < img.get_height():
				t += _lum(img.get_pixel(x, y))
				k += 1
	return t / maxf(k, 1)


func _brightness(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	var out := {}
	var eye: Vector3 = m_pos + n * 2.5 + Vector3(0, 0.2, 0)
	# the "fallback" row: no environment on the camera or the world, a filmic one as the world's fallback_environment
	var fb0: Environment = look.get_world_3d().fallback_environment
	var world_envs := []
	for we in s.app.find_children("*", "WorldEnvironment", true, false):
		world_envs.append([we, (we as WorldEnvironment).environment])
		(we as WorldEnvironment).environment = null
	for tm in [["linear", Environment.TONE_MAPPER_LINEAR], ["filmic", Environment.TONE_MAPPER_FILMIC], ["fallback", Environment.TONE_MAPPER_FILMIC]]:
		var e := _env(tm[1])
		if tm[0] == "fallback":
			look.environment = null
			look.get_world_3d().fallback_environment = e
		else:
			look.environment = e
		_view(eye, m_pos + Vector3(0.5, 0.0, 0.0) * 0.0)
		# the direct card: visible to everyone, beside the glass; the reflected card: only in the mirror
		var grey := Color(0.5, 0.5, 0.5)
		var cb := Transform3D(Basis.looking_at(-n, Vector3.UP), m_pos + tang * 1.15 + Vector3(0, 0.0, 0) + n * 0.02)
		var direct := _card(grey, 1, cb, Vector2(0.3, 0.3))
		var rp: Vector3 = MirrorPlanar.reflect_point(m_pos + tang * -0.0 + Vector3(0, 0.1, 0) - n * 0.9, m_pos, n)
		var refl := _card(grey, Body.LOCAL_THIRD, Transform3D(Basis.looking_at(-n, Vector3.UP), rp), Vector2(0.4, 0.4))
		await s._frames(10)
		var img: Image = await s._shot("m_bright_" + tm[0])
		var dpx: Vector2 = look.unproject_position(direct.global_position)
		var mpx: Vector2 = look.unproject_position(MirrorPlanar.reflect_point(rp, m_pos, n))
		var ld := _patch_mean(img, dpx)
		var lm := _patch_mean(img, mpx)
		var rel := absf(lm - ld) / maxf(ld, 0.001)
		out[tm[0]] = {"direct": ld, "mirror": lm, "rel": rel}
		var what: String = "%s tonemap" % tm[0] if tm[0] != "fallback" else "filmic tonemap, set as the world's fallback environment only"
		s._check("brightness (%s): the grey card in the glass is within 3%% of the same card seen directly" % what, ld > 0.05 and rel <= 0.03, {"direct": ld, "mirror": lm, "rel": rel})
		direct.queue_free()
		refl.queue_free()
	look.get_world_3d().fallback_environment = fb0
	for we in world_envs:
		(we[0] as WorldEnvironment).environment = we[1]
	report["brightness"] = out
	look.environment = _env(Environment.TONE_MAPPER_LINEAR)


# ---- edge anti-aliasing -------------------------------------------------------------------------------

func _edge(m_pos: Vector3, n: Vector3) -> void:
	_view(m_pos + n * 2.0 + Vector3(0, 0.2, 0), m_pos + Vector3(0, 0.2, 0))
	var base := Basis.looking_at(-n, Vector3.UP)
	var black := _card(Color(0, 0, 0), Body.LOCAL_THIRD, Transform3D(base, m_pos + n * 0.9 + Vector3(0, 0.1, 0)), Vector2(3.2, 3.2))
	var white := _card(Color(1, 1, 1), Body.LOCAL_THIRD, Transform3D(base * Basis(Vector3(0, 0, 1), deg_to_rad(17.0)), m_pos + n * 0.8 + Vector3(0, 0.1, 0)), Vector2(0.5, 0.5))
	await s._frames(10)
	var img: Image = await s._shot("m_edge")
	# MSAA acts on the viewport's own texture, before the glass resamples it, so count there: pixels strictly between
	# the card's black and the square's white, in a box around the square's white pixels.
	var raw: Image = mirror.views[0]["vp"].get_texture().get_image()
	var lo := Vector2i(1 << 20, 1 << 20)
	var hi_p := Vector2i(-1, -1)
	var hi := 0
	for y in range(raw.get_height()):
		for x in range(raw.get_width()):
			if _lum(raw.get_pixel(x, y)) >= 0.97:
				hi += 1
				lo = Vector2i(mini(lo.x, x), mini(lo.y, y))
				hi_p = Vector2i(maxi(hi_p.x, x), maxi(hi_p.y, y))
	var box := Rect2i(lo - Vector2i(3, 3), hi_p - lo + Vector2i(7, 7)).intersection(Rect2i(Vector2i.ZERO, raw.get_size()))
	var mid := 0
	for y in range(box.position.y, box.end.y):
		for x in range(box.position.x, box.end.x):
			var l := _lum(raw.get_pixel(x, y))
			if l > 0.08 and l < 0.92:
				mid += 1
	var perimeter := sqrt(float(hi)) * 4.0
	report["edge"] = {"intermediate": mid, "white_px": hi, "perimeter_est": perimeter}
	s._check("edge: the tilted white square's edge in the mirror texture has anti-aliased pixels (at least half its perimeter)", hi > 500 and float(mid) >= perimeter * 0.5, {"intermediate": mid, "white_px": hi, "perimeter": perimeter})
	black.queue_free()
	white.queue_free()


# ---- nothing behind the glass shows ------------------------------------------------------------------

func _leak(m_pos: Vector3, n: Vector3) -> void:
	_view(m_pos + n * 2.0 + Vector3(0, 0.2, 0), m_pos + Vector3(0, 0.2, 0))
	var ball := _unit(MAG, 1, m_pos - n * 0.3 + Vector3(0, 0.1, 0), 0.15) # behind the glass, on the default layer
	await s._frames(10)
	var img: Image = await s._shot("m_leak")
	var blob: Dictionary = s._blob(img, MAG, _rect())
	report["leak"] = blob
	s._check("leak: a ball behind the glass does not show in the reflection", blob["n"] < 12, {"magenta_px": blob["n"]})
	ball.queue_free()


# ---- shared: explicit eyes, a rigid reflected camera drawn directly -------------------------------------------

func _explicit(eyes: Array) -> void:
	mirror.pause_updates()
	_eyes = eyes


func _release() -> void:
	_eyes = []
	mirror.resume_updates()


## The eye looking at `target` from `at`, then turned by yaw/pitch/roll degrees (its own axes).
func _eye_pose(at: Vector3, target: Vector3, yaw: float, pitch: float, roll: float) -> Transform3D:
	var b := Basis.looking_at((target - at).normalized(), Vector3.UP)
	b = b * Basis.from_euler(Vector3(deg_to_rad(pitch), deg_to_rad(yaw), 0.0)) * Basis(Vector3(0, 0, 1), deg_to_rad(roll))
	return Transform3D(b, at)


## The camera the mirror is meant to be equivalent to, worked out here from first principles: the mirror image of the
## eye (position and axes reflected), with its x axis turned back to make a rotation. Its picture is the glass's
## raw texture.
func _rigid_reflection(e: Transform3D, p: Vector3, n: Vector3) -> Transform3D:
	var r := func(v: Vector3) -> Vector3: return v - 2.0 * v.dot(n) * n
	var o: Vector3 = e.origin - 2.0 * (e.origin - p).dot(n) * n
	return Transform3D(Basis(-r.call(e.basis.x), r.call(e.basis.y), r.call(e.basis.z)), o)


func _eye_dict(xf: Transform3D, sz: Vector2i) -> Dictionary:
	return {"transform": xf, "projection": Projection.create_perspective(look.fov, float(sz.x) / sz.y, look.near, look.far), "size": sz}


## A plain camera (no override) at `xf` in its own viewport; the picture it draws.
func _direct(xf: Transform3D, sz: Vector2i, env: Environment, mask: int) -> Image:
	var vp := SubViewport.new()
	vp.size = sz
	vp.use_hdr_2d = true
	vp.msaa_3d = Viewport.MSAA_DISABLED
	vp.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	s.app.add_child(vp)
	var cam := Camera3D.new()
	cam.fov = look.fov
	cam.near = look.near
	cam.far = look.far
	cam.cull_mask = mask
	cam.environment = env
	vp.add_child(cam)
	cam.current = true
	cam.global_transform = xf
	await s._frames(6)
	var img: Image = await _vp_image(vp)
	vp.queue_free()
	return img


func _lit(mesh: Mesh, c: Color, pos: Vector3, layers: int) -> MeshInstance3D:
	var m := MeshInstance3D.new()
	m.mesh = mesh
	var mat := StandardMaterial3D.new()
	mat.albedo_color = c
	mat.roughness = 0.8
	mat.cull_mode = BaseMaterial3D.CULL_DISABLED
	m.material_override = mat
	m.layers = layers
	s.app.add_child(m)
	m.global_position = pos
	return m


func _raw(i := 0) -> Image:
	return mirror.views[i]["vp"].get_texture().get_image()


# ---- the sky follows the reflected camera's rotation --------------------------------------------------------

## A panorama sky with two discs of known directions, seen by the glass's own camera (mono override path) and by a
## plain camera at the independently computed reflected pose: the discs must be at the same pixels, for several yaw,
## pitch and roll values, and from off-axis positions.
func _sky_landmark(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	var cm_mirror: int = mirror.cull_mask
	mirror.cull_mask = 0 # the sky alone
	var sz := Vector2i(s.get_viewport().get_visible_rect().size)
	var poses := [[0.0, 0.0, 0.0, 0.0], [30.0, 14.0, -9.0, 0.0], [-25.0, -12.0, 10.0, 30.0], [12.0, 20.0, 14.0, -35.0], [-10.0, 0.0, -16.0, 80.0]]
	var out := []
	var e0 := look.environment
	for k in poses.size():
		var ps: Array = poses[k]
		var az := deg_to_rad(float(ps[0]))
		var at: Vector3 = m_pos + (n * cos(az) + tang * sin(az)) * 2.0 + Vector3(0, 0.2, 0)
		var xf := _eye_pose(at, m_pos + Vector3(0, 0.2, 0), float(ps[1]), float(ps[2]), float(ps[3]))
		var t := _rigid_reflection(xf, m_pos, n)
		var d1: Vector3 = (t.basis * Vector3(0.25, 0.12, -1.0)).normalized()
		var d2: Vector3 = (t.basis * Vector3(-0.30, -0.20, -1.0)).normalized()
		var img := Image.create(512, 256, false, Image.FORMAT_RGBA8)
		img.fill(Color(0, 0, 0, 1))
		var th1 := acos(d1.y)
		var th2 := acos(d2.y)
		var rad := deg_to_rad(4.0)
		for y in 256:
			var th := (y + 0.5) / 256.0 * PI
			if absf(th - th1) > rad * 1.05 and absf(th - th2) > rad * 1.05:
				continue # only the rows a disc can reach
			for x in 512:
				var ph := (x + 0.5) / 512.0 * TAU # Godot's sky: u = atan2(x, -z) / TAU, so -z is the left edge, +z the middle
				var d := Vector3(sin(th) * sin(ph), cos(th), -sin(th) * cos(ph))
				if d.dot(d1) > cos(rad):
					img.set_pixel(x, y, MAG)
				elif d.dot(d2) > cos(rad):
					img.set_pixel(x, y, CYN)
		var pm := PanoramaSkyMaterial.new()
		pm.panorama = ImageTexture.create_from_image(img)
		var sky := Sky.new()
		sky.sky_material = pm
		var env := Environment.new()
		env.background_mode = Environment.BG_SKY
		env.sky = sky
		env.ambient_light_source = Environment.AMBIENT_SOURCE_DISABLED
		env.tonemap_mode = Environment.TONE_MAPPER_LINEAR
		look.environment = env
		_explicit([_eye_dict(xf, sz)])
		await s._frames(8)
		var raw := _raw()
		raw.save_png(s.dir.path_join("m_sky_landmark_%d_mirror.png" % k))
		var proj := Projection.create_perspective(look.fov, float(sz.x) / sz.y, look.near, look.far)
		var row := {"pose": ps, "glass_rendered": mirror.last.size() > 0 and bool(mirror.last[0].get("visible", false))}
		var worst := 0.0
		var ok := true
		for lm in [[MAG, d1], [CYN, d2]]:
			var whole := Rect2i(Vector2i.ZERO, sz)
			var bm: Dictionary = s._blob(raw, lm[0], whole)
			# where the independently computed reflected camera puts that direction on its screen
			var want := _px(t, proj, t.origin + (lm[1] as Vector3) * 10.0, Vector2(sz))
			var err := Vector2(bm["x"], bm["y"]).distance_to(want)
			var named := "mag" if lm[0] == MAG else "cyan"
			row[named] = {"mirror": [bm["x"], bm["y"], bm["n"]], "want": [want.x, want.y], "err": err}
			ok = ok and bm["n"] >= 30 and err <= 5.0
			worst = maxf(worst, err)
		out.append(row)
		s._check("sky landmark: yaw %d pitch %d roll %d from %d degrees off-axis: both sky discs in the mirror's own picture are within 5 px of where the independently computed reflected camera puts them" % [int(ps[1]), int(ps[2]), int(ps[3]), int(ps[0])], ok, {"worst_px": worst})
	_release()
	look.environment = e0
	mirror.cull_mask = cm_mirror
	report["sky_landmark"] = out


# ---- lights and shadows agree with the picture -------------------------------------------------------------

func _lights(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	var cm_mirror: int = mirror.cull_mask
	mirror.cull_mask = Body.LOCAL_THIRD
	var sz := Vector2i(s.get_viewport().get_visible_rect().size)
	var floor_y := m_pos.y - 1.0
	var qm := QuadMesh.new()
	qm.size = Vector2(10, 10)
	# the floor lies wholly on the viewer's side of the glass (the mirror clips at the glass plane; the direct render does not)
	var floor_node := _lit(qm, Color(0.7, 0.7, 0.7), Vector3(m_pos.x, floor_y, m_pos.z) + n * 5.15, Body.LOCAL_THIRD)
	floor_node.global_transform = Transform3D(Basis.looking_at(-n, Vector3.UP) * Basis(Vector3.RIGHT, deg_to_rad(-90.0)), floor_node.global_position)
	var sm := SphereMesh.new()
	sm.radius = 0.35
	sm.height = 0.7
	var ball := _lit(sm, Color(0.8, 0.8, 0.8), m_pos + n * 1.0 + Vector3(0, -0.45, 0), Body.LOCAL_THIRD)
	var wall_q := QuadMesh.new()
	wall_q.size = Vector2(2.0, 1.2)
	var wall := _lit(wall_q, Color(0.6, 0.65, 0.7), m_pos + n * 2.2 + tang * -0.6 + Vector3(0, -0.3, 0), Body.LOCAL_THIRD)
	wall.look_at(wall.global_position - n, Vector3.UP)
	var omni := OmniLight3D.new()
	omni.light_color = Color(1.0, 0.6, 0.3)
	omni.light_energy = 6.0
	omni.omni_range = 2.5
	omni.layers = Body.LOCAL_THIRD # lights are culled by the camera's mask like anything else
	s.app.add_child(omni)
	omni.global_position = m_pos + n * 0.9 + tang * 0.7 + Vector3(0, -0.3, 0)
	var sun := DirectionalLight3D.new()
	sun.shadow_enabled = true
	sun.light_energy = 0.9
	sun.rotation_degrees = Vector3(-52, 35, 0)
	sun.directional_shadow_max_distance = 20.0
	sun.layers = Body.LOCAL_THIRD
	s.app.add_child(sun)
	var env := Environment.new()
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.02, 0.02, 0.05)
	env.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
	env.ambient_light_color = Color(0.3, 0.3, 0.35)
	env.ambient_light_energy = 0.3
	env.tonemap_mode = Environment.TONE_MAPPER_LINEAR
	var e0 := look.environment
	look.environment = env
	var out := []
	for k in 2:
		var az := deg_to_rad([0.0, 28.0][k])
		var at: Vector3 = m_pos + (n * cos(az) + tang * sin(az)) * 2.0 + Vector3(0, 0.2, 0)
		var xf := _eye_pose(at, m_pos + Vector3(0, -0.1, 0), [0.0, 8.0][k], [0.0, -6.0][k], 0.0)
		var t := _rigid_reflection(xf, m_pos, n)
		_explicit([_eye_dict(xf, sz)])
		await s._frames(8)
		var raw := _raw()
		raw.save_png(s.dir.path_join("m_lights_%d_mirror.png" % k))
		var dir_img: Image = await _direct(t, sz, env, Body.LOCAL_THIRD)
		dir_img.save_png(s.dir.path_join("m_lights_%d_direct.png" % k))
		var bad := 0
		var tot := 0
		var lit := 0
		for y in range(0, sz.y, 2):
			for x in range(0, sz.x, 2):
				var a := _lum(raw.get_pixel(x, y))
				var b := _lum(dir_img.get_pixel(x, y))
				tot += 1
				if b > 0.04:
					lit += 1
				if absf(a - b) > 0.08:
					bad += 1
		# the lit patch of floor under the omni light, and the sphere's shadow on the floor
		var proj := Projection.create_perspective(look.fov, float(sz.x) / sz.y, look.near, look.far)
		var spot := _px(t, proj, Vector3(omni.global_position.x, floor_y, omni.global_position.z), Vector2(sz))
		var shade := _px(t, proj, Vector3(ball.global_position.x - 0.35, floor_y, ball.global_position.z - 0.45), Vector2(sz))
		var m_spot := _patch_mean(raw, spot, 8)
		var d_spot := _patch_mean(dir_img, spot, 8)
		var rel := absf(m_spot - d_spot) / maxf(d_spot, 0.001)
		var frac := float(bad) / maxf(tot, 1)
		out.append({"bad_fraction": frac, "lit_fraction": float(lit) / maxf(tot, 1), "omni_patch": [m_spot, d_spot, rel], "spot_px": [spot.x, spot.y], "shade_px": [shade.x, shade.y]})
		s._check("lights %d: with an omni light by the glass and a directional shadow, the mirror's picture matches a direct render from the reflected pose (under 1%% of pixels differ by 0.08 luminance, the lit patch within 5%%)" % k, lit > tot / 20 and frac < 0.01 and d_spot > 0.05 and rel < 0.05, {"bad_fraction": frac, "lit_fraction": float(lit) / tot, "omni_patch_rel": rel})
	_release()
	look.environment = e0
	mirror.cull_mask = cm_mirror
	for nd in [floor_node, ball, wall, omni, sun]:
		nd.queue_free()
	await s._frames(4)
	report["lights"] = out


# ---- the menu, laser, dot and status text are not drawn in the glass -----------------------------------------

func _ui_layer(m_pos: Vector3, n: Vector3, tang: Vector3) -> void:
	_view(m_pos + n * 2.0 + Vector3(0, 0.2, 0), m_pos + Vector3(0, 0.2, 0))
	var xf := Transform3D(Basis.looking_at(-n, Vector3.UP), m_pos + n * 1.0 + tang * -0.15 + Vector3(0, 0.2, 0))
	var ui := _card(GRN, Body.NO_MIRROR, xf, Vector2(0.3, 0.3)) # an overlay object
	var xf2 := Transform3D(xf.basis, m_pos + n * 1.0 + tang * 0.2 + Vector3(0, 0.2, 0))
	var ctl := _card(MAG, Body.LOCAL_THIRD, xf2, Vector2(0.3, 0.3)) # something the mirror is meant to show
	await s._frames(10)
	var main_img: Image = await s._shot("m_ui_main")
	var raw := _raw()
	raw.save_png(s.dir.path_join("m_ui_mirror_raw.png"))
	var whole := Rect2i(Vector2i.ZERO, raw.get_size())
	var g: Dictionary = s._blob(raw, GRN, whole)
	var m: Dictionary = s._blob(raw, MAG, whole)
	report["ui_layer"] = {"overlay_px": g["n"], "avatar_layer_px": m["n"], "main_sees_overlay": s._blob(main_img, GRN, Rect2i(Vector2i.ZERO, main_img.get_size()))["n"]}
	s._check("ui layer: an overlay-layer object (the menu's layer) is not in the mirror's picture, an avatar-layer object is", g["n"] < 12 and m["n"] >= 80, {"overlay_px": g["n"], "avatar_px": m["n"]})
	ui.queue_free()
	ctl.queue_free()


# ---- an in-place change of the source environment shows in the glass -----------------------------------------

func _env_follow(m_pos: Vector3, n: Vector3) -> void:
	var cm_mirror: int = mirror.cull_mask
	mirror.cull_mask = 0
	var e := Environment.new()
	e.background_mode = Environment.BG_COLOR
	e.background_color = Color(1, 0, 0)
	e.tonemap_mode = Environment.TONE_MAPPER_LINEAR
	var e0 := look.environment
	look.environment = e
	_view(m_pos + n * 2.0 + Vector3(0, 0.2, 0), m_pos + Vector3(0, 0.2, 0))
	await s._frames(8)
	var c0: Color = _raw().get_pixel(320, 180)
	e.background_color = Color(0, 1, 0) # the same resource, edited in place
	await s._frames(8)
	var c1: Color = _raw().get_pixel(320, 180)
	report["env_follow"] = {"before": str(c0), "after": str(c1)}
	s._check("environment: an in-place edit of the source environment shows in the mirror's picture the next frames", c0.r > 0.8 and c0.g < 0.2 and c1.g > 0.8 and c1.r < 0.2, {"before": str(c0), "after": str(c1)})
	look.environment = e0
	mirror.cull_mask = cm_mirror


# ---- the engine patch: override changes the picture, not culling ------------------------------------------

func _override() -> void:
	var vp := SubViewport.new()
	vp.size = Vector2i(256, 256)
	vp.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	vp.msaa_3d = Viewport.MSAA_DISABLED
	s.app.add_child(vp)
	var cam := Camera3D.new()
	cam.cull_mask = 1 << 19
	cam.fov = 30.0
	cam.near = 0.1
	cam.far = 100.0
	vp.add_child(cam)
	cam.current = true
	var origin := Vector3(0, 40, 0) # away from the room
	cam.global_transform = Transform3D(Basis.IDENTITY, origin)
	var a := _unit(MAG, 1 << 19, origin + Vector3(0, 0, -5.0), 0.4)
	var off := Vector3(sin(deg_to_rad(40.0)), 0, -cos(deg_to_rad(40.0))) * 5.0
	var b := _unit(CYN, 1 << 19, origin + off, 0.4)
	var none := Environment.new()
	none.background_mode = Environment.BG_COLOR
	none.background_color = Color(0, 0, 0)
	cam.environment = none
	await s._frames(6)
	var whole := Rect2i(Vector2i.ZERO, Vector2i(256, 256))
	var img0: Image = await _vp_image(vp)
	var a0: Dictionary = s._blob(img0, MAG, whole)
	var b0: Dictionary = s._blob(img0, CYN, whole)
	var wide := Projection.create_perspective(110.0, 1.0, 0.1, 100.0)
	if _fault != "mirror-override-noop":
		cam.set("override_projection", wide)
	await s._frames(6)
	var img1: Image = await _vp_image(vp)
	var a1: Dictionary = s._blob(img1, MAG, whole)
	var b1: Dictionary = s._blob(img1, CYN, whole)
	img1.save_png(s.dir.path_join("m_override.png"))
	cam.set("override_projection", Projection(Vector4(), Vector4(), Vector4(), Vector4()))
	cam.fov = 110.0
	await s._frames(6)
	var img2: Image = await _vp_image(vp)
	var b2: Dictionary = s._blob(img2, CYN, whole)
	report["override"] = {"a_plain": a0["n"], "a_override": a1["n"], "b_plain": b0["n"], "b_override": b1["n"], "b_own_wide_fov": b2["n"]}
	s._check("override_projection changes the drawn picture (the on-axis ball is much smaller under a wider override)", a0["n"] > 100 and a1["n"] * 3 < a0["n"], {"plain": a0["n"], "override": a1["n"]})
	s._check("override_projection does not change culling: a ball outside the camera's own frustum stays culled though inside the override's", b1["n"] == 0 and b2["n"] > 50, {"override": b1["n"], "own_wide_fov": b2["n"]})
	vp.queue_free()
	a.queue_free()
	b.queue_free()


func _vp_image(vp: SubViewport) -> Image:
	await RenderingServer.frame_post_draw
	return vp.get_texture().get_image()


# ---- off means nothing --------------------------------------------------------------------------------

func _count(root: Node, cls: String) -> int:
	var k := 0
	for c in root.get_children():
		if c.is_class(cls):
			k += 1
		k += _count(c, cls)
	return k


func _off() -> void:
	var tree_root: Node = s.get_tree().root
	var before_vp := _count(tree_root, "SubViewport")
	var before_cam := _count(tree_root, "Camera3D")
	s.app.fit.set_mirror(false)
	await s._frames(6)
	var after_vp := _count(tree_root, "SubViewport")
	var after_cam := _count(tree_root, "Camera3D")
	report["off"] = {"viewports": [before_vp, after_vp], "cameras": [before_cam, after_cam], "views": mirror.views.size(), "quad": mirror.quad == null}
	s._check("off: no mirror viewport, no mirror camera and no quad are left", mirror.views.is_empty() and mirror.quad == null and after_vp <= before_vp - 1 and after_cam <= before_cam - 1, {"viewports": [before_vp, after_vp], "cameras": [before_cam, after_cam]})
	s.app.fit.set_mirror(true)
	await s._frames(6)


# ---- the cost, only indicative under software rendering -------------------------------------------------

func _cost(m_pos: Vector3, n: Vector3) -> void:
	_view(m_pos + n * 2.0 + Vector3(0, 0.2, 0), m_pos + Vector3(0, 0.2, 0))
	var out := {}
	var root_rid: RID = s.get_viewport().get_viewport_rid()
	RenderingServer.viewport_set_measure_render_time(root_rid, true)
	for cfg in [["off", false, 1.0], ["on_1.0", true, 1.0], ["on_0.5", true, 0.5]]:
		s.app.fit.set_mirror(cfg[1])
		s.app.fit.set_mirror_scale(cfg[2])
		await s._frames(10)
		for v in mirror.views:
			RenderingServer.viewport_set_measure_render_time(v["vp"].get_viewport_rid(), true)
		await s._frames(4)
		var cpu := 0.0
		var gpu := 0.0
		var k := 30
		for _i in k:
			await RenderingServer.frame_post_draw
			cpu += RenderingServer.viewport_get_measured_render_time_cpu(root_rid)
			gpu += RenderingServer.viewport_get_measured_render_time_gpu(root_rid)
			for v in mirror.views:
				cpu += RenderingServer.viewport_get_measured_render_time_cpu(v["vp"].get_viewport_rid())
				gpu += RenderingServer.viewport_get_measured_render_time_gpu(v["vp"].get_viewport_rid())
		out[cfg[0]] = {"render_cpu_ms": cpu / k, "render_gpu_ms": gpu / k, "views": mirror.views.size(), "size": [mirror.views[0]["vp"].size.x, mirror.views[0]["vp"].size.y] if mirror.views.size() > 0 else [], "texture": [mirror.views[0]["vp"].get_texture().get_width(), mirror.views[0]["vp"].get_texture().get_height()] if mirror.views.size() > 0 else []}
	report["frame_ms_software"] = out
	var full: Array = out["on_1.0"]["size"]
	var half: Array = out["on_0.5"]["size"]
	var tex_half: Array = out["on_0.5"]["texture"]
	s._check("resolution_scale 0.5 sizes the viewport itself, and its texture, to half the eye's (the full size is the window's)", full.size() == 2 and half.size() == 2 and absi(half[0] * 2 - full[0]) <= 1 and absi(half[1] * 2 - full[1]) <= 1 and full[0] > 0 and tex_half == half, {"full": full, "half": half, "texture": tex_half})
	s.app.fit.set_mirror(true)
	s.app.fit.set_mirror_scale(1.0)
	await s._frames(6)
