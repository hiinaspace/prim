extends SceneTree
## Device scaling probe (Fit round 3): no headset, no window, no daemon. The rig of fit_test.gd (an XROrigin3D, a head camera and two
## XRController3D hand nodes fed by XRControllerTrackers), the real LocalBody and FitDebug, avatars of several sizes, and a head the test
## moves. A runtime scales the tracked space by the origin's world_scale; the controllers' poses go through the XRServer that way, and
## the head is emulated here the same way (camera position = the real head x world scale), since a headless camera is not tracked.
##
##   godot --headless --fixed-fps 60 --path client -s res://avatar/scale_test.gd -- --scale-report FILE   (tools/test-fit-scale.py drives it)
##
## Oracles (restated here from the numbers the person means, not from the code under test):
##   untouched   no height saved: 160 cm, and the world scale is the avatar's eye height over 1.6 m
##   seated      a start seated (head 1.2 m) and then standing: the same scale, and the eyes at the person's eyes both times
##   scaling     k = avatar eye / person eye: origin.world_scale, hand nodes at k x their real position, the walk at k x 1.6 m/s,
##               the near plane at k x 5 cm
##   sizes       a 1.2 m and a 1.9 m avatar for a 1.7 m person: eyes at the camera, feet on the floor, the world scale 0.706 and 1.118
##   offsets     the wrist nudge (centimetres on the real hand) moves the wrist k x as far in avatar space
##   measure     one second, steady, 100 to 220 cm: out of range or unsteady changes nothing
##   persist     the height is saved on commit and loaded; a bad file value is dropped; the setting range is clamped
##   arms        the arm fit closes the gap between a T-pose hand and the avatar's reach within 1 +- 10% of the arm and never more
##   peers       the body datagram is 248 bytes on 0xA701; its scale is the avatar's own eye height over Alicia's
## Faults (PRIM_FAULT, debug builds only): scale-live-head, scale-off, loco-unscaled, fit-offset-unscaled, fit-height-unsaved,
## fit-height-noclamp, measure-norange, measure-nosteady, measure-shortwindow, arm-fit-noclamp, arm-fit-noop.

const LocalBody := preload("res://avatar/local_body.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Body := preload("res://avatar/body.gd")
const FitDebug := preload("res://avatar/fit_debug.gd")
const FitScale := preload("res://avatar/fit_scale.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const WristFit := preload("res://avatar/wrist_fit.gd")
const Wire := preload("res://avatar/body_wire.gd")
const Loader := preload("res://avatar/alicia_loader.gd")
const XrMove := preload("res://xr_move.gd")

class Rig extends Node3D:
	var camera: Camera3D
	var xr_active := true
	var xr_origin: XROrigin3D
	var xr_camera: Camera3D
	var hand_nodes := {}

var args := {}
var checks: Array = []
var rig: Rig
var origin: XROrigin3D
var lb
var fit
var trackers := {}
var scripted := {}
var head_real := Vector3(0, 1.6, 0) # the person's head in their own metres, origin-local
var origin_tf := Transform3D(Basis(Vector3.UP, deg_to_rad(30.0)), Vector3(0.5, 0.0, -1.0))
var fault := ""
var scratch := ""


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("scale-test: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _frames(n: int) -> void:
	for _i in n:
		_publish()
		await physics_frame
		await process_frame


func _publish() -> void:
	rig.camera.position = head_real * origin.world_scale
	for side in trackers:
		for p in scripted[side]:
			trackers[side].set_pose(StringName(p), scripted[side][p], Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)


func _tracker(side: String) -> void:
	var t := XRControllerTracker.new()
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	t.profile = "/interaction_profiles/valve/index_controller"
	XRServer.add_tracker(t)
	trackers[side] = t
	var c := XRController3D.new()
	c.tracker = t.name
	origin.add_child(c)
	rig.hand_nodes[side] = c


## One ideal hand (grip pose; the palm and aim poses by the OpenXR definitions) at a real-metre position, origin-local.
func _script_hand(side: String, pos: Vector3) -> void:
	var grip := Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), pos)
	var palm := grip * Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-90.0)), Vector3.ZERO)
	var aim := palm * Transform3D(Basis.IDENTITY, Vector3(0, 0, -0.05))
	scripted[side] = {"grip": grip, "aim": aim, "palm": palm, "default": aim}


## Hands where a person of eye height `eye` holds them for a relaxed stance: at their chest, in front, scaled by their height.
func _hands_for(eye: float) -> void:
	var s := eye / 1.6
	_script_hand("left", Vector3(-0.30, 1.15, -0.35) * s)
	_script_hand("right", Vector3(0.30, 1.15, -0.35) * s)


## Alicia with every bone offset scaled by `all`, the legs by `legs`, and the forearm and hand offsets (the arms' length) by `arms`.
func _synthetic(all: float, legs: float, arms: float) -> Node3D:
	var m := Loader.instantiate()
	var sk := Loader.find_skeleton(m)
	var leg_bones := ["Hips", "LeftLowerLeg", "RightLowerLeg", "LeftFoot", "RightFoot", "LeftToes", "RightToes"]
	var arm_bones := ["LeftLowerArm", "RightLowerArm", "LeftHand", "RightHand"]
	for bi in sk.get_bone_count():
		var rest := sk.get_bone_rest(bi)
		var o := rest.origin * all
		var nm := sk.get_bone_name(bi)
		if nm in leg_bones:
			o.y *= legs
		if nm in arm_bones:
			o *= arms
		sk.set_bone_rest(bi, Transform3D(rest.basis, o))
		sk.set_bone_pose_position(bi, o)
	return m


## Swap the worn body for a synthetic one (the fit and local body keep running on it).
func _wear(all: float, legs := 1.0, arms := 1.0) -> void:
	var nb := Body.new()
	if not nb.adopt_model(_synthetic(all, legs, arms), true, 1.6, true):
		push_error("scale-test: could not adopt the synthetic avatar")
	nb.name = "Body"
	nb.use_native_size()
	if lb.body != null:
		lb.remove_child(lb.body)
		lb.body.free()
	lb.add_child(nb)
	lb.body = nb
	lb.scale_k = -1.0 # re-apply whatever the new avatar needs


func _run() -> void:
	var report := {}
	fault = OS.get_environment("PRIM_FAULT")
	report["fault"] = fault
	if not FitDebug.entry_allowed(TestHook.native_debug()):
		print("scale-test: not a debug build; refusing")
		quit(2)
		return
	if OS.get_environment("PRIM_AVATAR") != "":
		print("scale-test: PRIM_AVATAR is set; refusing")
		quit(2)
		return
	LocalAvatar.reset()
	scratch = ProjectSettings.globalize_path("user://scale-test")
	DirAccess.make_dir_recursive_absolute(scratch)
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
	rig.xr_origin = origin
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~(1 << 18)
	origin.add_child(cam)
	rig.camera = cam
	rig.xr_camera = cam
	_tracker("left")
	_tracker("right")
	_hands_for(1.6)
	lb = LocalBody.new()
	root.add_child(lb)
	lb.setup(rig, null, null, func(): return false)
	fit = FitDebug.new()
	root.add_child(fit)
	fit.wrist_path = ProjectSettings.globalize_path("user://scale-test-wrist.json")
	fit.override_path = ProjectSettings.globalize_path("user://scale-test-override.cfg")
	DirAccess.remove_absolute(fit.wrist_path)
	fit.setup(rig, lb)
	await _frames(60)
	if lb.body == null:
		_check("the local body is wearing an avatar", false)
		_finish(report)
		return

	await _untouched(report)
	await _seated_then_standing(report)
	await _sizes(report)
	await _hands_and_near(report)
	await _offsets(report)
	await _locomotion(report)
	await _measure(report)
	_persist(report)
	await _arms(report)
	await _peers(report)
	_finish(report)


# ---- an untouched install ------------------------------------------------------------------------

func _untouched(report: Dictionary) -> void:
	var ae: float = lb.avatar_eye_height()
	var want := clampf(ae / 1.6, FitScale.K_MIN, FitScale.K_MAX)
	head_real = Vector3(0, 1.6, 0)
	await _frames(30)
	_check("untouched: no height saved, 160 cm, not marked set", fit.wrist.height_cm == 160.0 and not fit.wrist.height_set and fit.info()["height_cm"] == 160.0 and not fit.info()["height_set"], {"cm": fit.wrist.height_cm})
	_check("untouched: the world scale is the avatar's eye height over 1.6 m (sane, finite, within 0.2 to 5)", absf(origin.world_scale - want) < 0.001 and origin.world_scale > 0.2 and origin.world_scale < 5.0, {"k": origin.world_scale, "want": want})
	report["untouched"] = {"k": origin.world_scale, "avatar_eye": ae}


# ---- seated then standing ------------------------------------------------------------------------

func _seated_then_standing(report: Dictionary) -> void:
	_wear(1.0)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	var ae: float = lb.avatar_eye_height()
	var want := ae / 1.7
	head_real = Vector3(0, 1.2, 0) # the headset started with the person sitting
	await _frames(60)
	var k_seated: float = origin.world_scale
	_check("seated start: the world scale is the avatar over the saved height, not over the 1.2 m the head reads (want %.3f)" % want, absf(k_seated - want) < 0.002, {"k": k_seated, "want": want})
	_check("seated start: the camera is at 1.2 m x k (the person's real height scaled, never rescaled to the avatar)", absf(rig.camera.global_position.y - (origin.global_position.y + 1.2 * want)) < 0.005, {"y": rig.camera.global_position.y})
	head_real = Vector3(0, 1.7, 0)
	await _frames(60)
	var k_stand: float = origin.world_scale
	var eye: Dictionary = fit.report()["eye"]
	_check("standing after: the same world scale (want %.3f)" % want, absf(k_stand - want) < 0.002 and absf(k_stand - k_seated) < 0.0005, {"k": k_stand})
	_check("standing: the camera is at the avatar's eye height, and the drawn eye is on it (5 cm)", absf(rig.camera.global_position.y - ae) < 0.01 and eye["error_cm"] <= 5.0, {"cam_y": rig.camera.global_position.y, "avatar_eye": ae, "eye": eye})
	report["seated"] = {"k_seated": k_seated, "k_standing": k_stand, "want": want}


# ---- a 1.2 m and a 1.9 m avatar for a 1.7 m person ---------------------------------------------------

func _rest_y(bone: String) -> float:
	var sk: Skeleton3D = lb.body.skeleton
	return sk.get_bone_global_rest(sk.find_bone(bone)).origin.y


func _sizes(report: Dictionary) -> void:
	report["sizes"] = {}
	for target in [1.2, 1.9]:
		_wear(1.0)
		var base: float = lb.avatar_eye_height()
		_wear(target / base)
		var ae: float = lb.avatar_eye_height()
		fit.wrist.set_height_cm(170.0)
		_hands_for(1.7)
		head_real = Vector3(0, 1.7, 0)
		await _frames(90)
		var want: float = ae / 1.7
		var eye: Dictionary = fit.report()["eye"]
		var foot_l: float = lb.body.bone_global("LeftFoot").origin.y
		var foot_r: float = lb.body.bone_global("RightFoot").origin.y
		var rest_f: float = _rest_y("LeftFoot")
		_check("%.1f m avatar, 1.7 m person: the avatar keeps its size (eye height %.2f m)" % [target, target], absf(ae - target) < 0.03, {"eye": ae})
		_check("%.1f m avatar: world scale %.3f" % [target, want], absf(origin.world_scale - want) < 0.002 and absf(lb.scale_k - want) < 0.002, {"k": origin.world_scale, "want": want})
		_check("%.1f m avatar: the eyes are at the person's eyes (camera at the avatar's eye height, drawn eye within 5 cm)" % target, absf(rig.camera.global_position.y - ae) < 0.01 and eye["error_cm"] <= 5.0, {"cam_y": rig.camera.global_position.y, "eye": eye})
		_check("%.1f m avatar: the feet are on the floor when standing (ankles within 4 cm of where they rest)" % target, absf(foot_l - rest_f) < 0.04 and absf(foot_r - rest_f) < 0.04, {"l": foot_l, "r": foot_r, "rest": rest_f})
		var tgt: Transform3D = lb.body.hand_targets[0].global_transform
		var want_hand: Vector3 = origin_tf.origin + origin_tf.basis * (((scripted["left"]["default"] as Transform3D).origin) * want) # the hand node follows the aim pose
		_check("%.1f m avatar: the hand node sits at the real hand position x k, so the hands reach where the hands are" % target, (rig.hand_nodes["left"] as Node3D).global_position.distance_to(want_hand) < 0.003, {"got": (rig.hand_nodes["left"] as Node3D).global_position, "want": want_hand})
		_check("%.1f m avatar: the solved hand is within 6 cm of its target" % target, lb.body.bone_global("LeftHand").origin.distance_to(tgt.origin) < 0.06, {"cm": lb.body.bone_global("LeftHand").origin.distance_to(tgt.origin) * 100.0})
		report["sizes"][str(target)] = {"k": origin.world_scale, "avatar_eye": ae, "eye": eye}


# ---- hands, the near plane --------------------------------------------------------------------------

func _hands_and_near(report: Dictionary) -> void:
	_wear(1.0)
	var ae: float = lb.avatar_eye_height()
	_wear(1.2 / ae)
	fit.wrist.set_height_cm(180.0)
	_hands_for(1.8)
	head_real = Vector3(0, 1.8, 0)
	await _frames(60)
	var k: float = 1.2 / 1.8
	_check("k applied to the head: the camera is at 1.8 m x k = 1.2 m above the origin", absf(rig.camera.global_position.y - origin.global_position.y - 1.2) < 0.01 and absf(origin.world_scale - k) < 0.003, {"y": rig.camera.global_position.y, "k": origin.world_scale})
	var okh := true
	var det := {}
	for side in ["left", "right"]:
		var real: Vector3 = (scripted[side]["default"] as Transform3D).origin # the hand node's pose is the aim pose
		var want: Vector3 = origin_tf.origin + origin_tf.basis * (real * origin.world_scale)
		var got: Vector3 = (rig.hand_nodes[side] as Node3D).global_position
		det[side] = got.distance_to(want)
		okh = okh and got.distance_to(want) < 0.003
	_check("k applied to the hands: both hand nodes sit at their real position x k", okh, det)
	_check("the near plane follows k (5 cm x k)", absf(rig.camera.near - FitScale.NEAR_PLANE * origin.world_scale) < 0.002, {"near": rig.camera.near})
	report["hands"] = det


# ---- wrist offsets scale with k --------------------------------------------------------------------------

func _wrist_origin() -> Vector3:
	return lb.body.hand_targets[0].global_transform.origin


func _offsets(report: Dictionary) -> void:
	fit.set_nudge("along", 0.0)
	fit.set_nudge("across", 0.0)
	fit.set_nudge("out", 0.0)
	await _frames(20)
	var k: float = origin.world_scale
	var before := _wrist_origin()
	fit.set_nudge("out", 5.0) # 5 cm on the real hand
	await _frames(20)
	var moved := _wrist_origin().distance_to(before)
	_check("wrist offsets scale with k: a 5 cm nudge on the real hand is %.1f cm in avatar space (k %.3f)" % [5.0 * k, k], absf(moved - 0.05 * k) < 0.0015, {"moved_cm": moved * 100.0, "want_cm": 5.0 * k})
	fit.set_nudge("out", 0.0)
	report["offset"] = {"k": k, "moved_cm": moved * 100.0}


# ---- locomotion ----------------------------------------------------------------------------------------

func _locomotion(report: Dictionary) -> void:
	var mover := XrMove.new()
	root.add_child(mover)
	mover.setup(rig)
	var k: float = origin.world_scale
	var start := origin.global_position
	trackers["left"].set_input(&"primary", Vector2(0, 1))
	var n := 60
	await _frames(n)
	trackers["left"].set_input(&"primary", Vector2.ZERO)
	var d := (origin.global_position - start)
	d.y = 0.0
	var speed := d.length() / (float(n) / 60.0)
	var want := XrMove.SPEED * k
	_check("locomotion: a full stick walks %.2f m/s in the world (1.6 x k, k %.3f), the same real pace" % [want, k], absf(speed - want) < want * 0.1, {"speed": speed, "want": want})
	await _frames(3)
	mover.queue_free()
	report["loco"] = {"speed": speed, "want": want}


# ---- measure now --------------------------------------------------------------------------------------

func _run_measure(y_of: Callable, frames := 90) -> void:
	lb.measure_now()
	for f in frames:
		head_real = Vector3(0, y_of.call(f), 0)
		await _frames(1)


func _measure(report: Dictionary) -> void:
	var f := TestHook.get_hook("PRIM_FAULT")
	# the pure sampler, at the frame rate
	var unit := {}
	var cases := {
		"steady 1.52 m": [func(i): return Vector3(0, 1.52, 0), "ok", 152.0],
		"standing 1.85 m with a little breathing": [func(i): return Vector3(0, 1.85 + 0.004 * sin(i * 0.3), 0), "ok", 185.0],
		"too low (0.80 m, a child's or a crouch)": [func(i): return Vector3(0, 0.80, 0), "range", 0.0],
		"too high (2.40 m)": [func(i): return Vector3(0, 2.40, 0), "range", 0.0],
		"bobbing 10 cm": [func(i): return Vector3(0, 1.6 + 0.1 * sin(i * 0.2), 0), "unsteady", 0.0],
		"walking sideways at 1 m/s": [func(i): return Vector3(i / 60.0, 1.6, 0), "unsteady", 0.0],
	}
	for name in cases:
		var m := FitScale.Measure.new()
		m.fault = f
		m.start()
		var done := false
		var i := 0
		while not done and i < 200:
			done = m.tick(1.0 / 60.0, cases[name][0].call(i))
			i += 1
		var want: String = cases[name][1]
		unit[name] = {"result": m.result, "cm": m.cm, "ticks": i}
		_check("measure: %s -> %s" % [name, want], done and m.result == want and (want != "ok" or absf(m.cm - cases[name][2]) < 1.0), unit[name])
	var m2 := FitScale.Measure.new()
	m2.fault = f
	m2.start()
	var t := 0
	while not m2.tick(1.0 / 60.0, Vector3(0, 1.6, 0)) and t < 300:
		t += 1
	_check("measure: it averages for one second (60 samples at 60 Hz), not less", t >= 58 and t <= 62, {"ticks": t})
	report["measure_unit"] = unit
	# through the page: Measure now writes the setting only on a good run
	fit.wrist.set_height_cm(170.0)
	await _frames(5)
	await _run_measure(func(_i): return 1.74)
	_check("measure now: a steady standing head at 1.74 m saves 174 cm", fit.wrist.height_cm == 174.0 and fit.wrist.height_set and lb.measure.result == "ok", {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	await _run_measure(func(_i): return 0.85)
	_check("measure now: 0.85 m is outside 100 to 220 cm and changes nothing", fit.wrist.height_cm == 174.0 and lb.measure.result == "range", {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	await _run_measure(func(i): return 1.6 + 0.08 * sin(i * 0.25))
	_check("measure now: an unsteady head changes nothing", fit.wrist.height_cm == 174.0 and lb.measure.result == "unsteady", {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	head_real = Vector3(0, 1.74, 0)
	report["measure_page"] = {"cm": fit.wrist.height_cm}


# ---- the setting persists ---------------------------------------------------------------------------------

func _persist(report: Dictionary) -> void:
	var path := scratch + "/persist.json"
	DirAccess.remove_absolute(path)
	var f := TestHook.get_hook("PRIM_FAULT")
	var w := WristFit.new()
	w.path = path
	w.fault = f
	w.load_saved()
	_check("persist: a fresh install (no file) has the default height, unset", w.height_cm == 160.0 and not w.height_set and not FileAccess.file_exists(path), {"cm": w.height_cm})
	w.set_height_cm(172.4)
	_check("persist: the height snaps to whole cm", w.height_cm == 172.0 and w.height_set, {"cm": w.height_cm})
	w.set_height_cm(300.0)
	_check("persist: the range clamps (300 -> 220)", w.height_cm == 220.0, {"cm": w.height_cm})
	w.set_height_cm(40.0)
	_check("persist: the range clamps (40 -> 100)", w.height_cm == 100.0, {"cm": w.height_cm})
	w.set_height_cm(NAN)
	_check("persist: a non-number is refused", w.height_cm == 100.0, {"cm": w.height_cm})
	w.set_height_cm(172.0)
	_check("persist: it is not written until a commit", w.writes == 0, {"writes": w.writes})
	w.flush()
	var w2 := WristFit.new()
	w2.path = path
	w2.fault = f
	w2.load_saved()
	_check("persist: the saved height loads back (172)", w2.height_cm == 172.0 and w2.height_set, {"cm": w2.height_cm, "set": w2.height_set, "err": w2.last_error})
	# a corrupt value in the file is dropped, not believed
	var d = JSON.parse_string(FileAccess.get_file_as_string(path))
	if d is Dictionary:
		(d as Dictionary)["height_cm"] = 5.0
		var fa := FileAccess.open(path, FileAccess.WRITE)
		fa.store_string(JSON.stringify(d))
		fa.close()
	var w3 := WristFit.new()
	w3.path = path
	w3.fault = f
	w3.load_saved()
	_check("persist: an out-of-range value in the file is dropped (default, last_error says why)", w3.height_cm == 160.0 and not w3.height_set and w3.last_error != "", {"cm": w3.height_cm, "err": w3.last_error})
	# the arm fit switch round trips too
	var w4 := WristFit.new()
	w4.path = path
	w4.fault = f
	w4.load_saved()
	_check("persist: the arm fit is on by default", w4.arm_fit, {})
	w4.set_arm_fit(false)
	var w5 := WristFit.new()
	w5.path = path
	w5.fault = f
	w5.load_saved()
	_check("persist: the arm fit switch is saved at once", not w5.arm_fit, {})
	report["persist"] = {"cm": w2.height_cm}


# ---- arm fit ----------------------------------------------------------------------------------------------

## The gap between the T-pose hand target and where the avatar's hand reaches, for the wrist the person's arm would put there.
func _t_gap() -> Dictionary:
	var sk: Skeleton3D = lb.body.skeleton
	var sh: Vector3 = lb.body.bone_global("LeftUpperArm").origin
	var tgt: Vector3 = lb.body.hand_targets[0].global_transform.origin
	var hand: Vector3 = lb.body.bone_global("LeftHand").origin
	var elbow: Vector3 = lb.body.bone_global("LeftLowerArm").origin
	return {"gap": sh.distance_to(tgt) - sh.distance_to(hand), "reach": sh.distance_to(hand), "arm": sh.distance_to(elbow) + elbow.distance_to(hand), "scale": lb.body.arm_scale, "want": sh.distance_to(tgt)}


func _t_pose(user_eye: float) -> void:
	# both hands out to the sides at shoulder height, as far as this person's arm goes: half the span, 0.45 x their height, from their middle
	# the wrist (the target) sits about 8 cm out along the hand from the grip point, so the grip is that much short of the span
	var half := FitScale.ARM_HALF_SPAN_PER_EYE * user_eye - 0.08
	for side in ["left", "right"]:
		var sgn := -1.0 if side == "left" else 1.0
		var grip := Transform3D(Basis(Vector3.FORWARD, deg_to_rad(sgn * 90.0)), Vector3(sgn * half, user_eye * 0.82, 0.0))
		scripted[side] = {"grip": grip, "aim": grip, "palm": grip, "default": grip}


func _arms(report: Dictionary) -> void:
	report["arms"] = {}
	for entry in [["arms 0.6x Alicia's", 0.6, 1.1, 1.1], ["Alicia's own arms", 1.0, 1.1, 1.1], ["arms 1.28x (what the estimate asks for)", 1.28, 0.97, 1.03], ["arms 1.7x (longer than the estimate)", 1.7, 0.9, 0.9]]:
		var label: String = entry[0]
		_wear(1.0, 1.0, entry[1])
		var ae: float = lb.avatar_eye_height()
		fit.wrist.set_height_cm(round(ae * 100.0))
		fit.wrist.set_arm_fit(true)
		_t_pose(fit.wrist.height_cm * 0.01)
		head_real = Vector3(0, fit.wrist.height_cm * 0.01, 0)
		await _frames(90)
		var on := _t_gap()
		fit.wrist.set_arm_fit(false)
		await _frames(60)
		var off := _t_gap()
		fit.wrist.set_arm_fit(true)
		await _frames(2)
		var arm_len: float = lb.body.arm_len_ref
		var s: float = on["scale"]
		_check("arms (%s): the arm scale stays within 1 +- 10%% (got %.3f)" % [label, s], s >= 0.9 - 0.0005 and s <= 1.1 + 0.0005, on)
		_check("arms (%s): the arm scale is the estimate clamped (%.3f to %.3f)" % [label, entry[2], entry[3]], s >= entry[2] - 0.0006 and s <= entry[3] + 0.0006, {"scale": s})
		_check("arms (%s): off means 1.0 and the stock reach" % label, absf(off["scale"] - 1.0) < 0.0005, off)
		_check("arms (%s): the arm is never more than 10%% longer or shorter than the avatar's own" % label, on["arm"] <= arm_len * 1.1 + 0.01 and on["arm"] >= arm_len * 0.9 - 0.01, {"arm": on["arm"], "ref": arm_len})
		if off["gap"] > 0.03 and s > 1.0: # the stock arm falls short of the T-pose hand: the fit closes the gap by what it lengthens the arm, and never by more than the clamp
			var closed: float = off["gap"] - on["gap"]
			_check("arms (%s): the hand gap closes by the arm's lengthening (%.1f -> %.1f cm, %.1f cm of 10%% of %.1f)" % [label, off["gap"] * 100.0, on["gap"] * 100.0, (s - 1.0) * arm_len * 100.0, arm_len * 100.0], absf(closed - (s - 1.0) * arm_len) < 0.015 and closed <= arm_len * 0.1 + 0.01 and on["gap"] < off["gap"] - 0.005, {"on": on, "off": off})
		if label.begins_with("arms 1.28x"):
			_check("arms (%s): the estimate is inside the clamp here, so the arm scale is neither 0.9 nor 1.1 and the gap is closed (%.1f cm)" % [label, on["gap"] * 100.0], s > 0.92 and s < 1.08 and absf(on["gap"]) < 0.02, {"on": on, "off": off})
		report["arms"][label] = {"on": on, "off": off}
	# restore the relaxed hands
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)


# ---- peers --------------------------------------------------------------------------------------------------

func _peers(report: Dictionary) -> void:
	_wear(1.0)
	var base: float = lb.avatar_eye_height()
	_wear(1.2 / base)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(60)
	var snap: Dictionary = lb.body.read_snapshot(1)
	var b: PackedByteArray = Wire.encode(snap)
	var dec: Dictionary = Wire.decode(b)
	var want: float = lb.body.native_eye_height() / Body.alicia_ref()
	_check("peers: the datagram is 248 bytes on 0xA701, as on main", b.size() == 248 and Wire.SIZE == 248 and Wire.CHANNEL == 0xA701, {"size": b.size()})
	_check("peers: its scale is the avatar's own eye height over Alicia's (%.3f), never the person's, and not k" % want, absf(float(dec["scale"]) - want) < 0.002 and absf(float(snap["scale"]) - want) < 0.002, {"scale": dec["scale"], "want": want})
	report["peers"] = {"scale": dec["scale"], "size": b.size()}


func _finish(report: Dictionary) -> void:
	var bad := checks.filter(func(c): return not c["pass"])
	report["checks"] = checks
	report["failures"] = bad.size()
	if args.has("scale-report"):
		var f := FileAccess.open(args["scale-report"], FileAccess.WRITE)
		if f != null:
			f.store_string(JSON.stringify(report, "  "))
			f.close()
	print("scale-test: %d checks, %d failed" % [checks.size(), bad.size()])
	quit(1 if bad.size() > 0 else 0)
