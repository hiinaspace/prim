extends SceneTree
## Fit tools probe: no headset, no window, no daemon. A rig of the same shape main.gd builds (an XROrigin3D with a
## head camera and two XRController3D hand nodes), controllers scripted through XRControllerTrackers added to the
## XRServer (the way a runtime delivers poses), the real LocalBody solving the bundled avatar, and the FitDebug
## tools on top. Never a user's avatar: PRIM_AVATAR must be unset and the profile directory is the caller's.
##
##   godot --headless --fixed-fps 60 --path client -s res://avatar/fit_test.gd -- --fit-report FILE   (tools/test-fit.py drives it)
##
## FILE gets, per wrist source, the report numbers: position error (cm) and rotation error (degrees) between the
## wrist target and the solved hand bone for each hand, the eye point against the tracked head, and the wrist
## target itself. Checks (the scripted poses and the expected transforms are restated here):
##   default    nothing changes for anyone who does not touch it: the hand nodes keep pose "default" and drive today's target
##   source     grip / aim / palm each move the wrist target to wrist_of(that pose), live, and by the expected transform
##   errors     finite; with a reachable pose the hand bone is within 5 cm of its target
##   untracked  a hand with no pose reports untracked and zeros, never NaN
##   mirror     off until asked, and then nothing exists; then a 1.2 x 2.0 m glass on its own layer facing the player, 1.5 m
##              ahead, upright and standing on the floor; per-eye views that draw the third-person body and not the first-
##              person one nor the glass, MSAA, linear HDR; the reflection maths (the reflected camera, the override
##              projection: the picture of the reflected scene flipped in x; the oblique near plane at the glass keeps what
##              is in front of it and clips what is behind); views run only while the glass can be seen; off again frees them
##              (the pictures themselves are tools/test-fit-shots.py --suite mirror)
##   overlay    off until asked; nine triads on the local layers at the pose nodes and the avatar bones
##   probe      off by default (no log); the flag file is written and removed; with trackers scripted the log says
##              what the tracker says
## Fault (PRIM_FAULT=ik-off): the body never follows its targets, so the reach check must fail.

const LocalBody := preload("res://avatar/local_body.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Body := preload("res://avatar/body.gd")
const FitDebug := preload("res://avatar/fit_debug.gd")
const TestHook := preload("res://avatar/test_hook.gd")

class Rig extends Node3D:
	var camera: Camera3D
	var xr_active := true
	var hand_nodes := {}

var args := {}
var checks: Array = []
var rig: Rig
var origin: XROrigin3D
var lb
var fit
var trackers := {}
var scripted := {} # side -> {pose name -> origin-local Transform3D}
var lost := {"left": false, "right": false} # the runtime has lost this controller
var origin_tf := Transform3D(Basis(Vector3.UP, deg_to_rad(30.0)), Vector3(0.5, 0.0, -1.0))
var d_aim := Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-40.0)), Vector3(0.0, 0.01, -0.05))
var d_palm := Transform3D(Basis(Vector3.RIGHT, deg_to_rad(10.0)), Vector3(0.0, 0.02, 0.03))


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("fit-test: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		if a[i].begins_with("--gate-off"):
			args[a[i].substr(2)] = "1" # valueless flags
			i += 1
			continue
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _frames(n: int) -> void:
	for _i in n:
		_publish()
		await physics_frame
		await process_frame


## What the runtime does each frame: every pose of every controller, in the origin's own frame.
func _publish() -> void:
	for side in trackers:
		for p in scripted[side]:
			if lost[side]:
				trackers[side].invalidate_pose(StringName(p))
			else:
				trackers[side].set_pose(StringName(p), scripted[side][p], Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)


func _script_hand(side: String, grip: Transform3D) -> void:
	scripted[side] = {"grip": grip, "aim": grip * d_aim, "palm": grip * d_palm, "default": grip * d_aim} # the action map binds default to aim


func _tracker(side: String) -> void:
	var t := XRControllerTracker.new()
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	XRServer.add_tracker(t)
	trackers[side] = t
	var c := XRController3D.new()
	c.tracker = t.name
	origin.add_child(c)
	rig.hand_nodes[side] = c


func _finite(v) -> bool:
	if v is Array:
		for x in v:
			if not _finite(x):
				return false
		return true
	return v is float and is_finite(v) or v is int


func _run() -> void:
	var report := {"sources": {}}
	# a test entry runs only in a debug-assertions native build (avatar/test_hook.gd); --gate-off-entry shows it refuses otherwise
	if not FitDebug.entry_allowed(false if args.has("gate-off-entry") else TestHook.native_debug()):
		print("fit-test: not a debug build; refusing")
		quit(2)
		return
	report["fault"] = OS.get_environment("PRIM_FAULT")
	if OS.get_environment("PRIM_AVATAR") != "":
		print("fit-test: PRIM_AVATAR is set; refusing to run with anything but the bundled avatar")
		quit(2)
		return
	LocalAvatar.reset()
	_check("the bundled avatar is the one worn (no local avatar chosen)", not LocalAvatar.choice()["ok"], {})
	var floor_body := StaticBody3D.new()
	floor_body.collision_layer = 2
	var shape := CollisionShape3D.new()
	var box := BoxShape3D.new()
	box.size = Vector3(200, 0.2, 200)
	shape.shape = box
	shape.position = Vector3(0, -0.1, 0)
	floor_body.add_child(shape)
	root.add_child(floor_body)
	rig = Rig.new()
	rig.name = "Rig"
	root.add_child(rig)
	origin = XROrigin3D.new()
	origin.transform = origin_tf
	rig.add_child(origin)
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~(1 << 18) # as main.gd's player camera
	cam.position = Vector3(0, 1.6, 0)
	origin.add_child(cam)
	rig.camera = cam
	_tracker("left")
	_tracker("right")
	_script_hand("left", Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), Vector3(-0.30, 1.15, -0.35)))
	_script_hand("right", Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), Vector3(0.30, 1.15, -0.35)))
	lb = LocalBody.new()
	root.add_child(lb)
	lb.setup(rig, null, null, func(): return false)
	fit = FitDebug.new()
	root.add_child(fit)
	fit.override_path = "user://fit-test-override.cfg" # the runner's scratch HOME
	fit.override_path = ProjectSettings.globalize_path(fit.override_path)
	if args.has("gate-off-faults"):
		fit.debug_gate = false # as a shipped build: PRIM_FAULT must be ignored by Fit
	fit.setup(rig, lb)
	_check("lazy: with every control off, no Fit node hangs on the rig and nothing is built", fit._pose_nodes.is_empty() and fit.overlay_root == null and fit.mirror_root == null and origin.get_child_count() == 1 + 2, {"n": origin.get_child_count()})
	await _frames(60)
	_check("the local body is wearing the avatar and posed", lb.body != null and lb.body.ready_pose, {})
	if lb.body == null:
		_finish(report)
		return

	# default: nothing changed
	var left_default: Transform3D = origin_tf * scripted["left"]["default"]
	_check("default: the hand nodes keep the pose they always had", (rig.hand_nodes["left"] as XRController3D).pose == &"default" and fit.source == "default",
		{"pose": str(rig.hand_nodes["left"].pose)})
	_check("default: the wrist target is today's (wrist_of the default pose)", _near(lb.body.hand_targets[0].global_transform, Body.wrist_of(left_default, true)), {})

	# each source
	var prev := {}
	for src in ["default", "grip", "aim", "palm"]:
		fit.set_source(src)
		await _frames(45)
		var r: Dictionary = fit.report()
		report["sources"][src] = r
		for side in ["left", "right"]:
			var want: Transform3D = Body.wrist_of(origin_tf * scripted[side][src], side == "left")
			var got: Transform3D = lb.body.hand_targets[0 if side == "left" else 1].global_transform
			_check("source %s: the %s wrist target is wrist_of(%s pose)" % [src, side, src], _near(got, want), {"got": got.origin, "want": want.origin})
			var h: Dictionary = r["hands"][side]
			_check("source %s: %s numbers are finite and tracked" % [src, side], h["tracked"] and _finite(h["pos_cm"]) and _finite(h["rot_deg"]) and _finite(h["target"]) and _finite(h["bone"]), h)
			# Grip and palm poses are where a hand is held: the bone must reach them. The aim pose (today's) is pitched about
			# 40 degrees from the grip; the avatar's wrist falls short of it by about 10 cm in this scripted pose, which is what
			# the Fit page exists to show. It is held to 15 cm here (the faults are metres off).
			var limit := 5.0 if src in ["grip", "palm"] else 15.0
			_check("source %s: %s hand bone within %.0f cm of its target (reach)" % [src, side, limit], h["pos_cm"] <= limit, {"pos_cm": h["pos_cm"], "rot_deg": h["rot_deg"]})
			if prev.has(side) and src != "default":
				var moved: float = (got.origin - (prev[side] as Transform3D).origin).length()
				var expect: float = (Body.wrist_of(origin_tf * scripted[side][src], side == "left").origin - Body.wrist_of(origin_tf * scripted[side][prev[side + "_src"]], side == "left").origin).length()
				_check("source %s: switching moved the %s wrist target by the expected amount" % [src, side], absf(moved - expect) < 0.002 and moved > 0.005, {"moved": moved, "expect": expect})
			prev[side] = got
			prev[side + "_src"] = src
		var e: Dictionary = r["eye"]
		_check("source %s: the eye numbers are finite and the eye point is near the head (5 cm)" % src, _finite(e["error_cm"]) and _finite(e["avatar_m"]) and e["error_cm"] <= 5.0, e)
	var info: Dictionary = fit.info()
	_check("info: the menu's shape carries the source and both hands", info["source"] == "palm" and info["left"]["tracked"] and info["right"]["tracked"], info)

	# untracked hand
	lost["right"] = true
	await _frames(10)
	var ru: Dictionary = fit.report()
	var hr: Dictionary = ru["hands"]["right"]
	_check("untracked: the right hand reports untracked with zeros, never NaN", not hr["tracked"] and hr["pos_cm"] == 0.0 and hr["rot_deg"] == 0.0 and _finite(hr["pos_cm"]), hr)
	lost["right"] = false
	fit.set_source("default")
	await _frames(20)

	await _mirror_checks()
	await _overlay_checks()
	await _lazy_checks()
	await _probe_checks()
	_finish(report)


func _near(a: Transform3D, b: Transform3D) -> bool:
	return a.origin.distance_to(b.origin) < 0.001 and (a.basis.orthonormalized().inverse() * b.basis.orthonormalized()).get_rotation_quaternion().get_angle() < 0.01


func _mirror_checks() -> void:
	_check("mirror: off by default and nothing built", not fit.mirror_on and fit.mirror_root == null and not fit.info()["mirror"], {})
	var head: Transform3D = rig.camera.global_transform
	var fwd := -head.basis.z
	fwd.y = 0.0
	fwd = fwd.normalized()
	var stand := Vector3(head.origin.x, 0.0, head.origin.z)
	fit.set_mirror(true)
	await _frames(3)
	var m = fit.mirror_root
	_check("mirror: on", fit.mirror_on and m != null and m.visible and m.is_active() and fit.info()["mirror"], {})
	m.update_views()
	var q: MeshInstance3D = m.quad
	var c: Camera3D = m.views[0]["cam"]
	var vp: SubViewport = m.views[0]["vp"]
	_check("mirror: the glass is on its own layer, which the player's camera draws and the mirror camera does not",
		q.layers == FitDebug.FIT_MIRROR and (rig.camera.cull_mask & FitDebug.FIT_MIRROR) != 0 and (c.cull_mask & FitDebug.FIT_MIRROR) == 0, {"layers": q.layers, "cam": c.cull_mask})
	_check("mirror: that layer is none of the body's, the room's or other people's",
		(FitDebug.FIT_MIRROR & (Body.LOCAL_FIRST | Body.LOCAL_THIRD | Body.REMOTE | 1)) == 0, {})
	_check("mirror: the camera draws the whole third-person body and the room, not the first-person variant",
		(c.cull_mask & Body.LOCAL_THIRD) != 0 and (c.cull_mask & Body.LOCAL_FIRST) == 0 and (c.cull_mask & 1) != 0, {"mask": c.cull_mask})
	var want_pos := stand + fwd * FitDebug.MIRROR_DIST + Vector3(0, FitDebug.MIRROR_CENTER_Y, 0)
	_check("mirror: the glass is 1.5 m ahead of where the player stood", m.global_position.distance_to(want_pos) < 0.001, {"pos": m.global_position, "want": want_pos})
	_check("mirror: the glass is 1.2 x 2.0 m, standing on the floor, upright and facing the player",
		(q.mesh as QuadMesh).size.is_equal_approx(Vector2(1.2, 2.0)) and absf(m.global_position.y - 1.0) < 0.001 and m.global_transform.basis.z.dot(-fwd) > 0.999 and m.global_transform.basis.y.dot(Vector3.UP) > 0.999, {"size": (q.mesh as QuadMesh).size})
	_check("mirror: one view on the desktop, the size of the window, MSAA, linear HDR, no 3D scaling",
		m.views.size() == 1 and vp.size == Vector2i(get_root().get_visible_rect().size) and vp.msaa_3d != Viewport.MSAA_DISABLED and vp.use_hdr_2d and vp.scaling_3d_scale == 1.0 and not vp.use_xr, {"size": vp.size, "msaa": vp.msaa_3d})
	_check("mirror: the views render while the glass can be seen", vp.render_target_update_mode == SubViewport.UPDATE_ALWAYS and m.visible_now, {"visible": m.visible_now})
	var sh: String = (q.material_override as ShaderMaterial).shader.code
	_check("mirror: the glass samples the eye's own pixel by SCREEN_UV, per eye by VIEW_INDEX, flipped back in x",
		sh.contains("1.0 - SCREEN_UV.x") and sh.contains("VIEW_INDEX") and sh.contains("tex_left") and sh.contains("tex_right") and not sh.contains("source_color"), {})
	_check("mirror: Camera3D.override_projection exists (engine patch 0008) and is set", "override_projection" in c and not (c.get("override_projection") as Projection).is_same(Projection()), {})
	_mirror_math(m)
	# the player looks away: the glass is behind them, nothing renders
	var away := Transform3D(Basis(Vector3.UP, PI) * head.basis, head.origin)
	m.apply_eyes([{"transform": away, "projection": rig.camera.get_camera_projection(), "size": vp.size}])
	_check("mirror: with the glass out of sight the views stop rendering", vp.render_target_update_mode == SubViewport.UPDATE_DISABLED and not m.visible_now, {})
	m.update_views()
	# two eyes (as a headset gives): two views, each at its eye's size
	var e0 := Transform3D(head.basis, head.origin + head.basis.x * -0.032)
	var e1 := Transform3D(head.basis, head.origin + head.basis.x * 0.032)
	var pr := Projection.create_frustum(-0.052, 0.041, -0.047, 0.058, 0.05, 200.0)
	m.apply_eyes([{"transform": e0, "projection": pr, "size": Vector2i(640, 720)}, {"transform": e1, "projection": pr, "size": Vector2i(640, 720)}])
	_check("mirror: two eyes make two views at the eye's size, each with its own override projection",
		m.views.size() == 2 and (m.views[1]["vp"] as SubViewport).size == Vector2i(640, 720) and m.last.size() == 2 and not (m.last[0]["override"] as Projection).is_same(m.last[1]["override"]), {"views": m.views.size()})
	fit.set_mirror_scale(0.3)
	var lo: float = (m.views[0]["vp"] as SubViewport).scaling_3d_scale
	fit.set_mirror_scale(0.75)
	var mid: float = (m.views[1]["vp"] as SubViewport).scaling_3d_scale
	fit.set_mirror_scale(7.0)
	_check("mirror: the resolution scale is 0.5 to 1.0 (clamped) and reaches every view", lo == 0.5 and mid == 0.75 and m.resolution_scale == 1.0, {"lo": lo, "mid": mid})
	fit.set_mirror(false)
	await _frames(2)
	_check("mirror: off again: no views, no cameras, no viewports, nothing hooked to the frame",
		m.views.is_empty() and not m.is_active() and m.find_children("*", "Camera3D", true, false).is_empty() and m.find_children("*", "SubViewport", true, false).is_empty() and m.quad == null
		and not RenderingServer.frame_pre_draw.is_connected(m.update_views) and not fit.info()["mirror"], {})
	# the player walked away and turned: switching it on again puts it in front of them where they are now
	origin.transform = Transform3D(Basis(Vector3.UP, deg_to_rad(-70.0)), Vector3(2.0, 0.0, 1.0))
	await _frames(5)
	head = rig.camera.global_transform
	fwd = -head.basis.z
	fwd.y = 0.0
	fwd = fwd.normalized()
	fit.set_mirror(true)
	await _frames(2)
	_check("mirror: on again, it is placed in front of the player where they now stand", fit.mirror_root.global_position.distance_to(Vector3(head.origin.x, 0, head.origin.z) + fwd * 1.5 + Vector3(0, 1.0, 0)) < 0.001, {})
	fit.set_mirror(false)
	origin.transform = origin_tf
	await _frames(5)


## The reflection maths, with no renderer: for an eye (asymmetric frustum, off-axis) and a tilted glass, the override
## projection through the reflected camera lands every point where the eye's own projection of the reflected point
## lands, flipped in x; the near plane is the glass.
func _mirror_math(m) -> void:
	var MP := preload("res://avatar/mirror_planar.gd")
	var oblique: bool = m.fault != "mirror-no-oblique"
	var p := Vector3(0.3, 1.0, -1.5)
	var n := (Basis(Vector3.UP, deg_to_rad(25.0)) * Basis(Vector3.RIGHT, deg_to_rad(-8.0)) * Vector3(0, 0, 1)).normalized()
	var eye_pos := p + n * 1.6 + Vector3(0.25, 0.4, 0.1)
	var eye := Transform3D(Basis.looking_at((p - eye_pos).normalized(), Vector3.UP) * Basis(Vector3.FORWARD, deg_to_rad(20.0)), eye_pos) # rolled 20 degrees
	var proj := Projection.create_frustum(-0.052, 0.041, -0.047, 0.058, 0.05, 200.0)
	var rv: Dictionary = MP.reflected_view(eye, proj, p, n, 1.0, oblique)
	var xf: Transform3D = rv["transform"]
	var ov: Projection = rv["override"]
	_check("mirror maths: the reflected camera is a proper rotation, as far behind the glass as the eye is in front",
		absf(xf.basis.determinant() - 1.0) < 1e-4 and xf.basis.is_conformal() and absf((xf.origin - p).dot(n) + (eye.origin - p).dot(n)) < 1e-4, {"det": xf.basis.determinant()})
	var worst := 0.0
	var inv := xf.affine_inverse()
	var einv := eye.affine_inverse()
	for pt in [Vector3(0.1, 1.2, -1.0), Vector3(0.6, 0.7, -0.3), Vector3(-0.2, 1.9, -0.6), Vector3(0.9, 0.3, 0.2), Vector3(0.0, 1.0, 1.0)]:
		var a: Vector4 = ov * Vector4((inv * pt).x, (inv * pt).y, (inv * pt).z, 1.0)
		var r: Vector3 = MP.reflect_point(pt, p, n)
		var er: Vector3 = einv * r
		var b: Vector4 = proj * Vector4(er.x, er.y, er.z, 1.0)
		worst = maxf(worst, maxf(absf(a.x / a.w + b.x / b.w), absf(a.y / a.w - b.y / b.w)))
	_check("mirror maths: every point lands at the eye's own projection of its reflection, flipped in x (error < 1e-4 of the screen)", worst < 1e-4, {"worst": worst})
	var dir := (p - xf.origin).normalized()
	var zk := _ndc_z(ov, inv, p + dir * 0.03)
	var zc := _ndc_z(ov, inv, p - dir * 0.03)
	_check("mirror maths: oblique near plane: a point 3 cm in front of the glass is kept, one 3 cm behind it is clipped",
		zk > -1.0 and zk < 1.0 and zc < -1.0, {"kept": zk, "behind": zc})


func _ndc_z(ov: Projection, inv: Transform3D, pt: Vector3) -> float:
	var v: Vector3 = inv * pt
	var a: Vector4 = ov * Vector4(v.x, v.y, v.z, 1.0)
	return a.z / a.w


func _in(p: Vector2, size: Vector2i) -> bool:
	return p.x > 0.0 and p.y > 0.0 and p.x < size.x and p.y < size.y


func _overlay_checks() -> void:
	_check("overlay: off by default and nothing built", not fit.overlay_on and fit.overlay_root == null, {})
	fit.set_overlay(true)
	await _frames(3)
	var n: int = fit.overlay_root.get_child_count()
	_check("overlay: on, nine triads (grip, aim, palm per hand; head and two hands of the avatar)", fit.overlay_root.visible and n == 9 and fit.info()["status"].begins_with("Triads:"), {"n": n})
	var ok := true
	var worst := 0.0
	for side in ["left", "right"]:
		for p in ["grip", "aim", "palm"]:
			var t: Node3D = fit.overlay_root.get_node("Triad_%s_%s" % [side, p])
			var want: Transform3D = origin_tf * scripted[side][p]
			worst = maxf(worst, t.global_position.distance_to(want.origin))
			ok = ok and t.visible
	_check("overlay: each controller triad sits at its pose", ok and worst < 0.001, {"worst": worst})
	var bw := 0.0
	for pair in [["left_hand", "LeftHand"], ["right_hand", "RightHand"], ["head", "Head"]]:
		var t: Node3D = fit.overlay_root.get_node("Triad_" + pair[0])
		bw = maxf(bw, t.global_position.distance_to(lb.body.bone_global(pair[1]).origin))
	_check("overlay: each bone triad sits on its avatar bone", bw < 0.001, {"worst": bw})
	var layers_ok := true
	for t in fit.overlay_root.get_children():
		for m in t.get_children():
			# the head triad sits at the player's own eye: only the third-person layer (the mirror's), never the player's camera
			var want: int = Body.LOCAL_THIRD if t.name == "Triad_head" else FitDebug.OVERLAY_LAYERS
			var ml: int = (m as MeshInstance3D).layers
			layers_ok = layers_ok and ml == want and (t.name != "Triad_head" or (ml & rig.camera.cull_mask) == 0)
	_check("overlay: drawn on the local layers only; the head triad (at the player's eye) not in the player's own camera", layers_ok and (FitDebug.OVERLAY_LAYERS & Body.REMOTE) == 0, {})
	fit.set_overlay(false)
	_check("overlay: off again", not fit.overlay_root.visible and not fit.info()["overlay"], {})


func _lazy_checks() -> void:
	await _frames(3) # the nodes the overlay checks freed are gone
	var n0 := origin.get_child_count()
	fit.set_source("grip")
	_check("lazy: choosing a source builds the six pose nodes", fit._pose_nodes.size() == 2 and origin.get_child_count() == n0 + 6, {"n": origin.get_child_count() - n0})
	fit.set_source("default")
	await _frames(3)
	_check("lazy: back on Today's with the triads off, they are freed again", fit._pose_nodes.is_empty() and origin.get_child_count() == n0, {"n": origin.get_child_count() - n0})
	fit.set_overlay(true)
	_check("lazy: the triads alone build them", fit._pose_nodes.size() == 2, {})
	fit.set_overlay(false)
	await _frames(3)
	_check("lazy: and off frees them", fit._pose_nodes.is_empty() and origin.get_child_count() == n0, {})


func _probe_checks() -> void:
	fit.probe_log.clear()
	await _frames(90)
	_check("probe: off by default: nothing is logged", fit.probe_log.is_empty() and not fit.info()["probe_now"], {})
	_check("probe: the next-start flag is off", not fit.probe_next() and not FileAccess.file_exists(fit.override_path), {})
	_check("probe: switching it on writes the flag file the engine reads at start", fit.set_probe_next(true) and fit.probe_next() and fit.info()["probe_next"] and FileAccess.file_exists(fit.override_path), {})
	var cf := ConfigFile.new()
	cf.load(fit.override_path)
	_check("probe: that file requests hand tracking and the controller data source",
		cf.get_value("xr", "openxr/extensions/hand_tracking", false) == true and cf.get_value("xr", "openxr/extensions/hand_tracking_controller_data_source", false) == true, {})
	_check("probe: switching it off removes the file", fit.set_probe_next(false) and not fit.probe_next() and not FileAccess.file_exists(fit.override_path), {})
	_probe_owner_checks()
	var l := XRHandTracker.new()
	l.name = &"/user/hand_tracker/left"
	l.hand = XRPositionalTracker.TRACKER_HAND_LEFT
	l.hand_tracking_source = XRHandTracker.HAND_TRACKING_SOURCE_CONTROLLER
	l.has_tracking_data = true
	for j in XRHandTracker.HAND_JOINT_MAX:
		l.set_hand_joint_flags(j, XRHandTracker.HAND_JOINT_FLAG_POSITION_VALID | XRHandTracker.HAND_JOINT_FLAG_ORIENTATION_VALID)
	XRServer.add_tracker(l)
	var r := XRHandTracker.new()
	r.name = &"/user/hand_tracker/right"
	r.hand = XRPositionalTracker.TRACKER_HAND_RIGHT
	r.hand_tracking_source = XRHandTracker.HAND_TRACKING_SOURCE_NOT_TRACKED
	XRServer.add_tracker(r)
	fit.probe_forced = true
	fit._wake()
	await _frames(90)
	var last: String = fit.probe_log.back() if not fit.probe_log.is_empty() else ""
	_check("probe: once a second it logs the source and valid joints per hand", fit.probe_log.size() >= 1 and fit.probe_log.size() <= 3 and last.contains("left=[controller, 26 joints]") and last.contains("right=[not tracked, 0 joints, no data]"), {"log": fit.probe_log})
	var inf: Dictionary = fit.info()
	_check("probe: the page gets the same text", inf["probe_now"] and inf["left"]["probe"] == "controller, 26 joints" and inf["right"]["probe"] == "not tracked, 0 joints, no data", inf)
	XRServer.remove_tracker(l)
	XRServer.remove_tracker(r)
	fit.probe_forced = false


func _probe_owner_checks() -> void:
	var path: String = fit.override_path
	# a pre-existing hand-tracking key is not Fit's: switching on keeps it, and off restores it
	var cf := ConfigFile.new()
	cf.set_value("xr", "openxr/extensions/hand_tracking", true)
	cf.set_value("other", "keep", 7)
	cf.save(path)
	_check("probe: someone else's hand-tracking key is not Fit's consent", not fit.probe_next(), {})
	fit.set_probe_next(true)
	fit.set_probe_next(false)
	var after := ConfigFile.new()
	var lerr := after.load(path)
	_check("probe: off leaves a key that was there before, and the rest of the file",
		lerr == OK and after.get_value("xr", "openxr/extensions/hand_tracking", false) == true and after.get_value("other", "keep", 0) == 7 and not after.has_section("prim_fit")
		and not after.has_section_key("xr", "openxr/extensions/hand_tracking_controller_data_source"), {"err": lerr})
	# turning off when Fit never turned on touches nothing
	var before := FileAccess.get_file_as_string(path)
	fit.set_probe_next(false)
	_check("probe: off, when Fit never switched it on, changes nothing", FileAccess.get_file_as_string(path) == before, {})
	# enabling twice keeps what the first time recorded: off then leaves none of the xr keys Fit added
	cf = ConfigFile.new()
	cf.set_value("prim_fit", "mine", 3) # an unrelated key in Fit's section
	cf.save(path)
	fit.set_probe_next(true)
	fit.set_probe_next(true)
	var on_cf := ConfigFile.new()
	on_cf.load(path)
	var both: bool = on_cf.get_value("xr", "openxr/extensions/hand_tracking", false) == true and on_cf.get_value("xr", "openxr/extensions/hand_tracking_controller_data_source", false) == true
	fit.set_probe_next(false)
	var off_cf := ConfigFile.new()
	var oerr := off_cf.load(path)
	_check("probe: enabled twice then off leaves no xr key Fit added", both and oerr == OK and not off_cf.has_section("xr"), {"err": oerr})
	_check("probe: an unrelated key in Fit's own section survives off, Fit's two keys do not",
		off_cf.get_value("prim_fit", "mine", 0) == 3 and not off_cf.has_section_key("prim_fit", "hand_probe") and not off_cf.has_section_key("prim_fit", "wrote"), {})
	DirAccess.remove_absolute(path)
	# a file that does not load as config is refused, not overwritten
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_string("[xr\nnot = = config")
	f.close()
	var junk := FileAccess.get_file_as_string(path)
	var ok: bool = fit.set_probe_next(true)
	_check("probe: an override.cfg that cannot be loaded is refused, said so, and left as it was",
		not ok and fit.status.contains("override.cfg") and FileAccess.get_file_as_string(path) == junk, {"status": fit.status})
	DirAccess.remove_absolute(path)
	# the log is capped
	fit.probe_log.clear()
	for i in 100:
		fit._probe_once()
	_check("probe: the log keeps only the last lines", fit.probe_log.size() == FitDebug.PROBE_LOG_MAX, {"n": fit.probe_log.size()})
	fit.probe_log.clear()


func _finish(report: Dictionary) -> void:
	var bad := checks.filter(func(c): return not c["pass"])
	report["checks"] = checks
	report["failures"] = bad.size()
	if args.has("fit-report"):
		var f := FileAccess.open(args["fit-report"], FileAccess.WRITE)
		if f != null:
			f.store_string(JSON.stringify(report, "  "))
			f.close()
	print("fit-test: %d checks, %d failed" % [checks.size(), bad.size()])
	quit(1 if bad.size() > 0 else 0)
