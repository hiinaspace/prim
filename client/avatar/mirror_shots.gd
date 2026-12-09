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
##              and the filmic tonemapper.                                                  fault: mirror-srgb-twice
##   edge       a tilted white square on black has anti-aliased edge pixels in the glass.   fault: mirror-msaa-off
##   leak       a ball behind the glass does not show in the reflection.                    fault: mirror-no-oblique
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
	await _sky(m_pos, n)
	await _brightness(m_pos, n, tang)
	await _edge(m_pos, n)
	await _leak(m_pos, n)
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
	var sz := Vector2i(640, 720)
	var proj := Projection.create_perspective(look.fov, float(sz.x) / sz.y, 0.05, 100.0)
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
	RenderingServer.frame_pre_draw.disconnect(mirror.update_views)
	_eyes = [{"transform": xl, "projection": proj, "size": sz}, {"transform": xr, "projection": proj, "size": sz}]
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
		var wa := _px(xf, proj, a_v, Vector2(sz))
		var wb := _px(xf, proj, b_v, Vector2(sz))
		# the texture holds the picture flipped left to right
		var ga := Vector2(tex.get_width() - ba["x"], ba["y"])
		var gb := Vector2(tex.get_width() - bb["x"], bb["y"])
		res["eye%d" % i]["err_a"] = ga.distance_to(wa)
		res["eye%d" % i]["err_b"] = gb.distance_to(wb)
		res["eye%d" % i]["got_a"] = [ga.x, ga.y]
		res["eye%d" % i]["want_a"] = [wa.x, wa.y]
		s._check("stereo: eye %d's own picture holds both markers where its projection puts them (2 px)" % i, ba["n"] >= 8 and bb["n"] >= 8 and ga.distance_to(wa) <= 2.0 and gb.distance_to(wb) <= 2.0, {"err_a": ga.distance_to(wa), "err_b": gb.distance_to(wb), "n_a": ba["n"], "n_b": bb["n"]})
	var da: float = (res["eye0"]["got_a"][0] as float) - (res["eye1"]["got_a"][0] as float)
	var gb0: float = float(mirror.views[0]["vp"].size.x) - float(res["eye0"]["b"]["x"])
	var gb1: float = float(mirror.views[1]["vp"].size.x) - float(res["eye1"]["b"]["x"])
	var db: float = gb0 - gb1
	res["disparity_a"] = da
	res["disparity_b"] = db
	s._check("stereo: the left eye sees the marker to the right of where the right eye does (positive disparity)", da > 1.0 and db > 0.2, {"a": da, "b": db})
	s._check("stereo: a marker twice as far behind the glass has half the disparity", db > 0.2 and absf(db / da - 0.5) < 0.12, {"ratio": db / da if da != 0.0 else 0.0})
	report["stereo"] = res
	_eyes = []
	RenderingServer.frame_pre_draw.connect(mirror.update_views)
	na.queue_free()
	nb.queue_free()
	await s._frames(4)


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
	for tm in [["linear", Environment.TONE_MAPPER_LINEAR], ["filmic", Environment.TONE_MAPPER_FILMIC]]:
		var e := _env(tm[1])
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
		s._check("brightness (%s tonemap): the grey card in the glass is within 3%% of the same card seen directly" % tm[0], ld > 0.05 and rel <= 0.03, {"direct": ld, "mirror": lm, "rel": rel})
		direct.queue_free()
		refl.queue_free()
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
		out[cfg[0]] = {"render_cpu_ms": cpu / k, "render_gpu_ms": gpu / k, "views": mirror.views.size(), "size": [mirror.views[0]["vp"].size.x, mirror.views[0]["vp"].size.y] if mirror.views.size() > 0 else []}
	report["frame_ms_software"] = out
	s.app.fit.set_mirror(true)
	s.app.fit.set_mirror_scale(1.0)
	await s._frames(6)
