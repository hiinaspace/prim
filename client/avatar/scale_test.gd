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
##   measure     one second, 30+ samples, steady, 100 to 220 cm, head tracked every frame, XR on: otherwise changes nothing
##   lifecycle   set_body is the one entry: any pre-scaled rig takes its own size; limits: k is not clamped inside the guard's range
##   idle        k and the arm fit are worked out only when an input changed
##   mirror      an open Fit mirror follows a body or height change; pointer: the hit cutoff is 120 m x k
##   floor       one world-scale limit (fit_scale.gd) in the pointer cutoff, the menu and the walking speed, down to k = 0.0227
##   roll        a rig with rotated twist/roll bones: drawn segments = the solver's, the hand reaches, scales 0.9/1/1.1, both arms
##   bends       the arm fit at 45/90/135 degree elbows: hand reaches, bases orthonormal, drawn lengths = the solver's
##   persist     the height is saved on commit and loaded; a bad file value is dropped; the setting range is clamped
##   arms        the arm fit closes the gap between a T-pose hand and the avatar's reach within 1 +- 10% of the arm and never more
##   peers       the body datagram is 248 bytes on 0xA701; its scale is the avatar's own eye height over Alicia's
## Faults (PRIM_FAULT, debug builds only): scale-live-head, scale-off, loco-unscaled, fit-offset-unscaled, fit-height-unsaved,
## fit-height-noclamp, measure-norange, measure-nosteady, measure-shortwindow, measure-untracked, measure-longframe, measure-desktop,
## fit-load-fallback, set-body-prescaled, k-clamp-narrow, near-floor, scale-every-frame, mirror-no-refit, pointer-cutoff-unscaled,
## arm-fit-noclamp, arm-fit-noop, arm-fit-bone-scale, measure-from-camera, measure-drive, extra-identity, k-floor-old, scale-key-narrow, emit-each, refit-no-emit.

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
var head_tracker: XRPositionalTracker
var cam_skew := 0.0 # test: the camera node sits this far (origin-local metres) off the tracked head pose, as a scripted drive would leave it
var head_tracking := true # the headset has the head this frame (the "head" tracker's pose has data)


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
	rig.camera.position = head_real * origin.world_scale + Vector3(0, cam_skew, 0)
	if head_tracking:
		head_tracker.set_pose(&"default", Transform3D(Basis.IDENTITY, head_real), Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)
	else:
		head_tracker.invalidate_pose(&"default") # tracking lost: the last pose is still there, but it has no tracking data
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
	lb.set_body(nb) # the one entry point: it frees the old body, takes the native size and applies the scale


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
	head_tracker = XRPositionalTracker.new()
	head_tracker.name = &"head"
	head_tracker.type = XRServer.TRACKER_HEAD
	XRServer.add_tracker(head_tracker)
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
	await _lifecycle(report)
	await _limits(report)
	await _idle(report)
	await _mirror(report)
	await _pointer(report)
	await _floor(report)
	await _emits(report)
	await _arms(report)
	await _bends(report)
	await _roll(report)
	await _peers(report)
	_finish(report)


# ---- an untouched install ------------------------------------------------------------------------

func _untouched(report: Dictionary) -> void:
	var ae: float = lb.avatar_eye_height()
	var want := clampf(ae / 1.6, FitScale.K_MIN, FitScale.K_MAX)
	head_real = Vector3(0, 1.6, 0)
	await _frames(30)
	_check("untouched: no height saved, 160 cm, not marked set", fit.wrist.height_cm == 160.0 and not fit.wrist.height_set and fit.info()["height_cm"] == 160.0 and not fit.info()["height_set"], {"cm": fit.wrist.height_cm})
	_check("untouched: the world scale is the avatar's eye height over 1.6 m (sane, finite, within the avatar guard's limits)", absf(origin.world_scale - want) < 0.001 and origin.world_scale >= FitScale.K_MIN and origin.world_scale <= FitScale.K_MAX, {"k": origin.world_scale, "want": want})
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
	# a hitch is not a window: one long frame does not complete it, half-second frames never do
	var m3 := FitScale.Measure.new()
	m3.fault = f
	m3.start()
	var done3 := m3.tick(2.0, Vector3(0, 1.6, 0))
	_check("measure: one two-second frame is one observation, not a window", not done3 and m3.running, {"done": done3})
	var t3 := 0
	while not m3.tick(1.0 / 60.0, Vector3(0, 1.6, 0)) and t3 < 300:
		t3 += 1
	_check("measure: after a hitch a whole new window (30+ samples, a second) is taken", m3.result == "ok" and t3 >= 58, {"ticks": t3, "r": m3.result})
	var m4 := FitScale.Measure.new()
	m4.fault = f
	m4.start()
	var any4 := false
	for i in 8:
		any4 = m4.tick(0.5, Vector3(0, 1.6, 0)) or any4
	_check("measure: half-second frames (fewer than 30 samples in a second) never complete", not any4 and m4.running, {"done": any4})
	var m5 := FitScale.Measure.new()
	m5.fault = f
	m5.start()
	var r5 := false
	for i in 40:
		r5 = m5.tick(1.0 / 60.0, Vector3(0, 1.6, 0), i < 20)
		if r5:
			break
	_check("measure: losing head tracking mid-window ends it as untracked (a frozen pose does not count)", r5 and m5.result == "untracked", {"r": m5.result})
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
	# tracking lost for the second half: the pose freezes at an in-range height, and it must not be accepted
	lb.measure_now()
	for i in 90:
		head_real = Vector3(0, 1.30, 0)
		head_tracking = i < 40
		await _frames(1)
	head_tracking = true
	_check("measure now: tracking lost mid-run (a frozen in-range pose) changes nothing", fit.wrist.height_cm == 174.0 and lb.measure.result == "untracked", {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	# no tracking at all: refused up front
	head_tracking = false
	await _frames(2)
	_check("measure now: the page offers it only with the head tracked (can_measure false, info says so)", not lb.can_measure() and not fit.info()["can_measure"], {})
	head_real = Vector3(0, 1.30, 0)
	lb.measure_now()
	for i in 90:
		await _frames(1)
	_check("measure now: with no tracked head the press is refused and nothing changes", fit.wrist.height_cm == 174.0 and not lb.measure.running and lb.measure.result == "untracked", {"cm": fit.wrist.height_cm})
	head_tracking = true
	# the height comes from the tracked head pose, not the camera node: the camera is moved off the pose (as a drive leaves it), the saved height is the pose's
	fit.wrist.set_height_cm(160.0)
	await _frames(3)
	cam_skew = 0.35
	await _run_measure(func(_i): return 1.74)
	cam_skew = 0.0
	_check("measure now: the saved height is the tracked head pose's (174 cm), not the camera node's (which was 35 cm off)", fit.wrist.height_cm == 174.0 and lb.measure.result == "ok", {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	# a scripted drive (F2 / --drive) moves the head: Measure is refused while it runs, whatever the pose says
	fit.wrist.set_height_cm(160.0)
	await _frames(3)
	lb.start_drive("wave")
	await _frames(3)
	_check("measure now: while a scripted drive runs it is not offered (can_measure false)", not lb.can_measure() and not fit.info()["can_measure"], {})
	await _run_measure(func(_i): return 1.74)
	_check("measure now: a press during a scripted drive changes nothing", fit.wrist.height_cm == 160.0 and not lb.measure.running and lb.measure.result == "untracked", {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	lb.stop_drive()
	await _frames(3)
	fit.wrist.set_height_cm(174.0)
	await _frames(3)
	# losing tracking mid-measure has its own message, not a reading
	lb.measure_now()
	for i in 90:
		head_tracking = i < 40
		await _frames(1)
	head_tracking = true
	var note: String = fit.info()["measure_note"]
	_check("measure now: tracking lost mid-run says so, with no cm reading", note.to_lower().contains("lost tracking") and not note.contains(" cm") and lb.measure.result == "untracked", {"note": note})
	var m6 := FitScale.Measure.new()
	m6.fault = f
	m6.start()
	m6.tick(1.0 / 60.0, Vector3(0, 1.6, 0), false)
	_check("measure: the untracked result's own note (not 'reads 0 cm, outside')", m6.result == "untracked" and not m6.note.contains(" cm") and m6.note.contains("tracking"), {"note": m6.note})
	# the desktop: not XR, the camera is the avatar's own eye height, and it must never overwrite the saved height
	rig.xr_active = false
	await _frames(3)
	_check("measure now: on the desktop it is not offered", not lb.can_measure() and not fit.info()["can_measure"], {})
	head_real = Vector3(0, 1.20, 0)
	lb.measure_now()
	for i in 90:
		await _frames(1)
	_check("measure now: on the desktop a press changes nothing (the saved 174 stays, not the camera's height)", fit.wrist.height_cm == 174.0 and not lb.measure.running, {"cm": fit.wrist.height_cm, "r": lb.measure.result})
	rig.xr_active = true
	await _frames(3)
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
	# an out-of-range number in the file clamps into the page's range; something that is not a number falls back to the default
	var stored := {5.0: 100.0, 230.0: 220.0, 99.9: 100.0, 220.1: 220.0, -3.0: 100.0, 175.0: 175.0}
	for v in stored:
		var d = JSON.parse_string(FileAccess.get_file_as_string(path))
		if d is Dictionary:
			(d as Dictionary)["height_cm"] = v
			var fa := FileAccess.open(path, FileAccess.WRITE)
			fa.store_string(JSON.stringify(d))
			fa.close()
		var w3 := WristFit.new()
		w3.path = path
		w3.fault = f
		w3.load_saved()
		_check("persist: a stored %s cm loads as %s cm (clamped into 100 to 220, never the default)" % [v, stored[v]], w3.height_cm == stored[v] and w3.height_set, {"cm": w3.height_cm, "err": w3.last_error})
	for bad in ["tall", true, [1], {"a": 1}]:
		var d = JSON.parse_string(FileAccess.get_file_as_string(path))
		(d as Dictionary)["height_cm"] = bad
		var fb := FileAccess.open(path, FileAccess.WRITE)
		fb.store_string(JSON.stringify(d))
		fb.close()
		var w3b := WristFit.new()
		w3b.path = path
		w3b.fault = f
		w3b.load_saved()
		_check("persist: a stored %s (not a number) falls back to 160 cm with last_error set" % JSON.stringify(bad), w3b.height_cm == 160.0 and not w3b.height_set and w3b.last_error != "", {"cm": w3b.height_cm, "err": w3b.last_error})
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


# ---- the body's lifecycle: LocalBody owns the conversion --------------------------------------------------

## A rig built at a person's height (adopt_model's height: what the Avatars page's replace_body would hand over) must not stay that size.
func _lifecycle(report: Dictionary) -> void:
	_wear(1.0)
	var base: float = lb.avatar_eye_height()
	var nb := Body.new()
	var want_native := 1.2
	nb.adopt_model(_synthetic(want_native / base, 1.0, 1.0), true, 1.6, true) # built at 1.6 m: pre-scaled
	_check("lifecycle: the rig handed over is pre-scaled (eye 1.6 m), so the test means something", absf(nb.native_eye_height() - 1.6) < 0.01, {"eye": nb.native_eye_height()})
	lb.set_body(nb)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(60)
	_check("lifecycle: set_body takes the avatar's own size (eye %.2f m), whatever size it was built at" % want_native, absf(lb.avatar_eye_height() - want_native) < 0.02 and absf(nb.model_scale - 1.0) < 1e-6, {"eye": lb.avatar_eye_height(), "model_scale": nb.model_scale})
	_check("lifecycle: and the world scale follows at once (%.3f)" % (want_native / 1.7), absf(origin.world_scale - lb.avatar_eye_height() / 1.7) < 0.002 and absf(rig.camera.global_position.y - lb.avatar_eye_height()) < 0.01, {"k": origin.world_scale, "cam_y": rig.camera.global_position.y})
	_check("lifecycle: the new body has the hand scale (k) and the arm fit applied", absf(lb.body.hand_k - origin.world_scale) < 1e-6 and absf(lb.body.arm_scale - lb.body.arm_fit_scale()) < 1e-6, {"hand_k": lb.body.hand_k, "arm": lb.body.arm_scale})
	var old = lb.body
	_wear(1.0)
	_check("lifecycle: the old body is gone after a swap", not is_instance_valid(old), {})
	report["lifecycle"] = {"eye": lb.avatar_eye_height()}


# ---- the limits of k ------------------------------------------------------------------------------------

func _limits(report: Dictionary) -> void:
	_check("limits: K_MIN and K_MAX are the avatar guard's eye heights over the page's range", absf(FitScale.K_MIN - 0.05 / 2.2) < 1e-6 and absf(FitScale.K_MAX - 10.0 / 1.0) < 1e-6, {"min": FitScale.K_MIN, "max": FitScale.K_MAX})
	_check("limits: the guard's smallest rig (0.05 m) for the tallest person, and its largest (10 m) for the shortest, are not clamped", absf(FitScale.world_scale(0.05, 220.0) - 0.05 / 2.2) < 1e-6 and absf(FitScale.world_scale(10.0, 100.0) - 10.0) < 1e-6, {})
	_check("limits: the near plane is 5 cm x k: 25 cm at k = 5, 50 cm at k = 10, never below 1 mm", absf(FitScale.near_plane(5.0) - 0.25) < 1e-9 and absf(FitScale.near_plane(10.0) - 0.5) < 1e-9 and FitScale.near_plane(0.0227) >= 0.001, {})
	report["limits"] = {}
	_wear(1.0)
	var base: float = lb.avatar_eye_height()
	for case in [[0.2, 170.0, "a 0.2 m rig"], [5.0, 100.0, "a 5 m rig for a 1.0 m person (k = 5)"], [8.0, 170.0, "an 8 m rig"]]:
		_wear(case[0] / base)
		fit.wrist.set_height_cm(case[1])
		_hands_for(case[1] * 0.01)
		head_real = Vector3(0, case[1] * 0.01, 0)
		await _frames(60)
		var want: float = lb.avatar_eye_height() / (case[1] * 0.01)
		_check("limits: %s: k = %.3f exactly (not clamped), so the standing camera is at the avatar's eye (%.2f m)" % [case[2], want, lb.avatar_eye_height()], absf(origin.world_scale - want) < 0.002 and absf(rig.camera.global_position.y - origin.global_position.y - lb.avatar_eye_height()) < 0.01, {"k": origin.world_scale, "want": want, "cam": rig.camera.global_position.y - origin.global_position.y})
		_check("limits: %s: the near plane is 5 cm x k = %.3f m" % [case[2], FitScale.near_plane(want)], absf(rig.camera.near - FitScale.near_plane(want)) < 0.001, {"near": rig.camera.near})
		report["limits"][case[2]] = {"k": origin.world_scale, "near": rig.camera.near}
	_wear(1.0)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(30)


# ---- no work when nothing changed -----------------------------------------------------------------------------

func _idle(report: Dictionary) -> void:
	_wear(1.0)
	fit.wrist.set_height_cm(170.0)
	fit.wrist.set_arm_fit(true)
	await _frames(10)
	var n0: int = lb.scale_recalcs
	await _frames(120)
	_check("idle: 120 frames with nothing changed work out the scale and the arm fit no times", lb.scale_recalcs == n0, {"before": n0, "after": lb.scale_recalcs})
	var steps := {}
	var h0: float = fit.wrist.height_cm
	fit.wrist.set_height_cm(h0 + 3.0)
	await _frames(3)
	steps["height"] = lb.scale_recalcs
	fit.wrist.set_arm_fit(false)
	await _frames(3)
	steps["arm fit"] = lb.scale_recalcs
	rig.xr_active = false
	await _frames(3)
	steps["xr off"] = lb.scale_recalcs
	rig.xr_active = true
	await _frames(3)
	steps["xr on"] = lb.scale_recalcs
	_wear(1.2)
	await _frames(3)
	steps["body"] = lb.scale_recalcs
	var prev: int = n0
	for k in ["height", "arm fit", "xr off", "xr on", "body"]:
		_check("idle: a change of %s works the scale out again (once, then quiet)" % k, steps[k] > prev and steps[k] - prev <= 2, {"steps": steps, "prev": prev})
		prev = steps[k]
	var n1: int = lb.scale_recalcs
	await _frames(60)
	_check("idle: and quiet again after", lb.scale_recalcs == n1, {"before": n1, "after": lb.scale_recalcs})
	# a refit of the SAME body (its eye reference changed) is an input too: k follows, with one recompute
	fit.wrist.set_arm_fit(true)
	fit.wrist.set_height_cm(170.0)
	_wear(1.0)
	await _frames(10)
	var bd = lb.body
	var k_before: float = origin.world_scale
	var n2: int = lb.scale_recalcs
	var head_y: float = bd.skeleton.get_bone_global_rest(bd.skeleton.find_bone("Head")).origin.y
	bd.view_offset.y += 0.10 # a different eye offset: the same body, a new native eye height
	bd.refit(head_y + bd.view_offset.y)
	await _frames(4)
	var k_want: float = bd.native_eye_height() / 1.7
	_check("idle: refit on the same body with a new native eye height updates k (%.3f -> %.3f)" % [k_before, k_want], absf(origin.world_scale - k_want) < 0.002 and absf(k_want - k_before) > 0.03, {"k": origin.world_scale, "want": k_want, "before": k_before})
	_check("idle: ... with exactly one recompute", lb.scale_recalcs == n2 + 1, {"before": n2, "after": lb.scale_recalcs})
	bd.view_offset.y -= 0.10
	fit.wrist.set_arm_fit(true)
	fit.wrist.set_height_cm(170.0)
	_wear(1.0)
	await _frames(10)
	report["idle"] = {"recalcs": steps}


# ---- an open mirror follows the body ------------------------------------------------------------------------

func _mirror(report: Dictionary) -> void:
	_wear(1.9 / 1.37)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(30)
	fit.set_mirror(true)
	await _frames(3)
	var tall: Vector2 = fit.mirror_root.size
	var tall_glass: Vector3 = fit.mirror_root.global_position
	_wear(1.2 / 1.37) # swapped while the mirror is open
	await _frames(3)
	var short: Vector2 = fit.mirror_root.size
	var m: float = fit.mirror_avatar_scale()
	var glass: Vector3 = fit.mirror_root.global_position
	var quad_size: Vector2 = (fit.mirror_root.quad.mesh as QuadMesh).size
	var head: Vector3 = rig.camera.global_position
	var flat := Vector3(glass.x - head.x, 0, glass.z - head.z).length()
	_check("mirror: swapping the avatar while it is open resizes the glass to the new one (%.2f x %.2f, was %.2f x %.2f)" % [short.x, short.y, tall.x, tall.y], short.distance_to(fit.MIRROR_SIZE * m) < 0.001 and quad_size.distance_to(short) < 0.001 and short.y < tall.y - 0.2, {"short": short, "tall": tall, "m": m})
	_check("mirror: and puts the glass the new avatar's distance in front (%.2f m) and its height" % (fit.MIRROR_DIST * m), absf(flat - fit.MIRROR_DIST * m) < 0.02 and absf(glass.y - fit.MIRROR_CENTER_Y * m) < 0.01 and glass.distance_to(tall_glass) > 0.1, {"flat": flat, "want": fit.MIRROR_DIST * m})
	# a new height (k changes) while it is open: re-placed too (the player's spot), and not left behind
	var before: Vector3 = fit.mirror_root.global_position
	head_real = Vector3(0, 1.7, 0)
	origin.position += Vector3(1.0, 0, 0) # the player walked; the next change re-places it where they stand
	fit.wrist.set_height_cm(185.0)
	await _frames(4)
	_check("mirror: a change of height (k) while it is open re-places the glass where the player stands", fit.mirror_root.global_position.distance_to(before) > 0.3, {"before": before, "after": fit.mirror_root.global_position})
	origin.position -= Vector3(1.0, 0, 0)
	fit.set_mirror(false)
	fit.wrist.set_height_cm(170.0)
	_wear(1.0)
	await _frames(10)
	report["mirror"] = {"tall": [tall.x, tall.y], "short": [short.x, short.y]}


# ---- the pointer's cutoff scales with k like the stub ---------------------------------------------------------

func _pointer(report: Dictionary) -> void:
	_wear(1.2 / 1.37)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(30)
	var k: float = origin.world_scale
	var vm = preload("res://ui/vr_menu.gd").new()
	vm.rig = rig
	var quad := MeshInstance3D.new()
	var qm := QuadMesh.new()
	qm.size = Vector2(400, 400)
	quad.mesh = qm
	root.add_child(vm)
	vm.add_child(quad)
	vm.menu_surf.quad = quad
	var vp := SubViewport.new()
	vp.size = Vector2i(100, 100)
	vm.add_child(vp)
	vm.menu_surf.viewport = vp
	quad.global_transform = Transform3D(Basis.IDENTITY, Vector3(0, 0, -100.0)) # 100 m down -Z; its +Z faces the ray origin
	var o := Vector3.ZERO
	var near_hit: Dictionary = vm.ray_hit(o, Vector3.FORWARD) # 100 m: beyond 120 x k = %.0f m
	quad.global_transform = Transform3D(Basis.IDENTITY, Vector3(0, 0, -0.9 * 120.0 * k))
	var in_hit: Dictionary = vm.ray_hit(o, Vector3.FORWARD)
	quad.global_transform = Transform3D(Basis.IDENTITY, Vector3(0, 0, -1.1 * 120.0 * k))
	var out_hit: Dictionary = vm.ray_hit(o, Vector3.FORWARD)
	_check("pointer: at k = %.3f the hit cutoff is 120 m x k = %.0f m: a quad at %.0f m is hit, one at %.0f m is not" % [k, 120.0 * k, 0.9 * 120.0 * k, 1.1 * 120.0 * k], not in_hit.is_empty() and out_hit.is_empty(), {"in": in_hit.has("t"), "out": out_hit.has("t"), "k": k})
	vm.free()
	report["pointer"] = {"k": k}
	_wear(1.0)
	await _frames(10)


# ---- one scale floor: the pointer, the menu and the walk read fit_scale.gd's limit ------------------------------------

## A quad `dist` metres down -Z from the ray origin, hit or not, through a fresh menu.
func _ray_hits(vm, dist: float) -> bool:
	(vm.menu_surf.quad as MeshInstance3D).global_transform = Transform3D(Basis.IDENTITY, Vector3(0, 0, -dist))
	return not (vm.ray_hit(Vector3.ZERO, Vector3.FORWARD) as Dictionary).is_empty()


func _floor(report: Dictionary) -> void:
	_wear(1.0)
	var base: float = lb.avatar_eye_height()
	_wear(0.06 / base) # a 6 cm rig for the tallest person (2.2 m): k = 0.0273, below the old second floor of 0.05
	fit.wrist.set_height_cm(220.0)
	_hands_for(2.2)
	head_real = Vector3(0, 2.2, 0)
	await _frames(40)
	var k: float = origin.world_scale
	_check("floor: a 6 cm rig for a 2.2 m person is at k = %.4f (below 0.05, above the guard's limit %.4f)" % [k, FitScale.K_MIN], absf(k - lb.avatar_eye_height() / 2.2) < 0.0005 and k < 0.05 and k >= FitScale.K_MIN, {"k": k, "eye": lb.avatar_eye_height()})
	var vm = preload("res://ui/vr_menu.gd").new()
	vm.rig = rig
	var quad := MeshInstance3D.new()
	var qm := QuadMesh.new()
	qm.size = Vector2(400, 400)
	quad.mesh = qm
	root.add_child(vm)
	vm.add_child(quad)
	vm.menu_surf.quad = quad
	var vp := SubViewport.new()
	vp.size = Vector2i(100, 100)
	vm.add_child(vp)
	vm.menu_surf.viewport = vp
	var inside := _ray_hits(vm, 0.9 * 120.0 * k)
	var outside := _ray_hits(vm, 1.1 * 120.0 * k)
	_check("floor: the pointer's cutoff is 120 m x k = %.2f m at k = %.4f: a panel at %.2f m is hit, one at %.2f m is not" % [120.0 * k, k, 0.9 * 120.0 * k, 1.1 * 120.0 * k], inside and not outside, {"in": inside, "out": outside, "k": k})
	_check("floor: the menu's own scale (the stub, sizes) is k, not a floored 0.05", absf(vm.world_k() - k) < 1e-6, {"menu": vm.world_k(), "k": k})
	vm.free()
	var mover := XrMove.new()
	root.add_child(mover)
	mover.setup(rig)
	var start := origin.global_position
	trackers["left"].set_input(&"primary", Vector2(0, 1))
	await _frames(60)
	trackers["left"].set_input(&"primary", Vector2.ZERO)
	var d := origin.global_position - start
	d.y = 0.0
	var want := XrMove.SPEED * k
	_check("floor: a full stick walks 1.6 x k = %.3f m/s at k = %.4f (not 1.6 x 0.05)" % [want, k], absf(d.length() - want) < want * 0.1 and absf(mover.world_k() - k) < 1e-6, {"speed": d.length(), "want": want})
	await _frames(3)
	mover.queue_free()
	report["floor"] = {"k": k, "speed": d.length(), "want": want}
	_wear(1.0)
	fit.wrist.set_height_cm(170.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(20)


# ---- one signal per change ------------------------------------------------------------------------------------

func _emits(report: Dictionary) -> void:
	var count := [0]
	var cb := func(): count[0] += 1
	_wear(1.0)
	fit.wrist.set_height_cm(170.0)
	await _frames(10)
	var k0: float = origin.world_scale
	var a0: float = lb.body.arm_scale
	lb.fit_changed.connect(cb)
	_wear(0.7, 1.0, 1.7) # a body swap that changes k and the arm scale
	var swap_n: int = count[0]
	_check("emits: a body swap that changes both k (%.3f -> %.3f) and the arm scale (%.3f -> %.3f) emits fit_changed once" % [k0, origin.world_scale, a0, lb.body.arm_scale], swap_n == 1 and absf(origin.world_scale - k0) > 0.05 and absf(lb.body.arm_scale - a0) > 0.05, {"emits": swap_n})
	count[0] = 0
	await _frames(20)
	fit.wrist.set_height_cm(185.0)
	await _frames(5)
	_check("emits: a change of height (k only) emits once", count[0] == 1, {"emits": count[0]})
	count[0] = 0
	await _frames(20)
	_check("emits: and nothing while nothing changes", count[0] == 0, {"emits": count[0]})
	# on the desktop the same body refit to a new size (k stays 1) is still a change the mirror must follow
	rig.xr_active = false
	await _frames(5)
	count[0] = 0
	lb.body.refit(lb.body.native_eye_height() * 0.8)
	await _frames(5)
	_check("emits: the same body refit to a new size on the desktop emits once (the mirror re-fits)", count[0] == 1, {"emits": count[0]})
	rig.xr_active = true
	lb.fit_changed.disconnect(cb)
	report["emits"] = {"swap": swap_n}
	_wear(1.0)
	fit.wrist.set_height_cm(170.0)
	await _frames(10)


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


# ---- the arm fit with a bent elbow ------------------------------------------------------------------------------

## True when `b` is a rotation: columns of unit length, at right angles, and not mirrored.
func _is_unit_rotation(b: Basis, tol := 0.002) -> bool:
	return absf(b.x.length() - 1.0) < tol and absf(b.y.length() - 1.0) < tol and absf(b.z.length() - 1.0) < tol \
		and absf(b.x.dot(b.y)) < tol and absf(b.y.dot(b.z)) < tol and absf(b.x.dot(b.z)) < tol and b.determinant() > 0.0


func _bends(report: Dictionary) -> void:
	report["bends"] = {}
	for entry in [["Alicia's own arms (arm scale 1.1)", 1.0], ["arms 1.7x Alicia's (arm scale 0.9)", 1.7]]:
		_wear(1.0, 1.0, entry[1])
		fit.wrist.set_height_cm(round(lb.avatar_eye_height() * 100.0))
		fit.wrist.set_arm_fit(true)
		await _frames(10)
		var body = lb.body
		var limb = body.limbs[0] # the left arm
		var sol: Vector2 = limb.solver_lengths()
		_check("bends (%s): the arm scale is not 1 (%.3f), so the lengths are really changed" % [entry[0], body.arm_scale], absf(body.arm_scale - 1.0) > 0.05, {"scale": body.arm_scale})
		var rest_len: float = body.arm_len_ref
		_check("bends (%s): the solver's segments add up to the avatar's arm x the arm scale" % entry[0], absf(sol.x + sol.y - rest_len * body.arm_scale) < 0.003, {"sol": sol, "rest": rest_len, "scale": body.arm_scale})
		_hands_for(lb.avatar_eye_height())
		head_real = Vector3(0, lb.avatar_eye_height() / maxf(origin.world_scale, 0.001), 0)
		await _frames(15)
		var shoulder: Vector3 = body.bone_global("LeftUpperArm").origin
		var gbl := Basis(Vector3.RIGHT, deg_to_rad(-20.0)) # a relaxed hand
		for deg in [45.0, 90.0, 135.0]:
			var dist := sqrt(sol.x * sol.x + sol.y * sol.y + 2.0 * sol.x * sol.y * cos(deg_to_rad(deg)))
			var dir: Vector3 = origin.global_transform.basis * Vector3(-0.45, -0.35, -1.0).normalized()
			var wrist := shoulder + dir * dist
			# the controller that puts the wrist (grip + 6 cm k along its Y) there: its pose in the person's own metres, origin-local
			var kk: float = lb.body.hand_k
			var gbw: Basis = origin.global_transform.basis * gbl
			var gl := Transform3D(gbl, (origin.global_transform.affine_inverse() * (wrist - gbw.y * 0.06 * kk)) / kk)
			scripted["left"] = {"grip": gl, "aim": gl, "palm": gl, "default": gl}
			await _frames(15)
			var tgt: Vector3 = body.hand_targets[0].global_transform.origin
			var hand: Transform3D = body.bone_global("LeftHand")
			var miss := hand.origin.distance_to(tgt)
			_check("bends (%s, %d deg): (a) the hand reaches the target (miss %.1f mm, within 20)" % [entry[0], deg, miss * 1000.0], miss < 0.02, {"miss_m": miss, "dist": dist, "tgt": tgt, "hand": hand.origin})
			var bad := []
			for bn in ["LeftHand", "LeftIndexProximal", "LeftIndexDistal", "LeftThumbProximal", "LeftLittleIntermediate", "LeftLowerArm", "LeftUpperArm"]:
				if body._bone(bn) < 0:
					continue
				var bb: Basis = body.bone_global(bn).basis
				if not _is_unit_rotation(bb):
					bad.append([bn, bb.x.length(), bb.y.length(), bb.z.length(), bb.determinant()])
			_check("bends (%s, %d deg): (b) the hand, its fingers and the arm bones have orthonormal, unit-scale bases" % [entry[0], deg], bad.is_empty(), {"bad": bad})
			var drawn := Vector2(body.bone_global("LeftUpperArm").origin.distance_to(body.bone_global("LeftLowerArm").origin), body.bone_global("LeftLowerArm").origin.distance_to(body.bone_global("LeftHand").origin)) # what the skeleton draws (the poses its modifiers produced)
			_check("bends (%s, %d deg): (c) the drawn upper arm and forearm (%.3f, %.3f m) equal the solver's (%.3f, %.3f m)" % [entry[0], deg, drawn.x, drawn.y, sol.x, sol.y], absf(drawn.x - sol.x) < 0.002 and absf(drawn.y - sol.y) < 0.002, {"drawn": drawn, "solver": sol})
			report["bends"]["%s %d" % [entry[0], deg]] = {"miss_m": miss, "drawn": [drawn.x, drawn.y], "solver": [sol.x, sol.y]}
	_wear(1.0)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(10)


# ---- twist/roll bones with a rotated rest -------------------------------------------------------------------------

## Alicia with a twist bone halfway along each upper arm and a roll bone halfway along each forearm. Their rest bases are rotated 90 degrees
## about X, and the offsets after them are written in that rotated frame, so the global rest is Alicia's and the solver's composed offsets
## line up (a twist bone's rest rotation is the part of the chain a pose writer must keep).
func _roll_model() -> Node3D:
	var m := _synthetic(1.0, 1.0, 1.0)
	var sk := Loader.find_skeleton(m)
	var rot := Basis(Vector3.RIGHT, deg_to_rad(90.0))
	for side in ["Left", "Right"]:
		for pair in [[side + "UpperArm", side + "LowerArm", side + "UpperTwist"], [side + "LowerArm", side + "Hand", side + "ForearmRoll"]]:
			var parent := sk.find_bone(pair[0])
			var child := sk.find_bone(pair[1])
			var cr := sk.get_bone_rest(child)
			var mid := sk.get_bone_count()
			sk.add_bone(pair[2])
			sk.set_bone_parent(mid, parent)
			var mid_rest := Transform3D(rot, cr.origin * 0.5)
			sk.set_bone_rest(mid, mid_rest)
			sk.set_bone_parent(child, mid)
			var child_rest := mid_rest.affine_inverse() * cr # the child's global rest is unchanged
			sk.set_bone_rest(child, child_rest)
			for b in [mid, child]:
				sk.set_bone_pose_position(b, sk.get_bone_rest(b).origin)
				sk.set_bone_pose_rotation(b, sk.get_bone_rest(b).basis.get_rotation_quaternion())
	return m


func _roll(report: Dictionary) -> void:
	report["roll"] = {}
	var nb := Body.new()
	if not nb.adopt_model(_roll_model(), true, 1.6, true):
		_check("roll: the rig with rotated twist and roll bones is adopted", false, {})
		return
	lb.set_body(nb)
	fit.wrist.set_height_cm(round(lb.avatar_eye_height() * 100.0))
	fit.wrist.set_arm_fit(false) # the arm scale is set by hand below
	_hands_for(lb.avatar_eye_height())
	head_real = Vector3(0, lb.avatar_eye_height() / maxf(origin.world_scale, 0.001), 0)
	await _frames(20)
	var body = lb.body
	var sk: Skeleton3D = body.skeleton
	var turned := true
	for bn in ["LeftUpperTwist", "LeftForearmRoll", "RightUpperTwist", "RightForearmRoll"]:
		var bi := sk.find_bone(bn)
		turned = turned and bi >= 0 and absf(sk.get_bone_rest(bi).basis.get_rotation_quaternion().angle_to(Quaternion.IDENTITY) - deg_to_rad(90.0)) < 0.01
	_check("roll: the rig really has rotated (90 degree) rest bases on its twist and roll bones, after the loader's normalisation", turned, {})
	var gbl := Basis(Vector3.RIGHT, deg_to_rad(-20.0))
	for side_i in [0, 1]:
		var side := "Left" if side_i == 0 else "Right"
		var sgn := -1.0 if side_i == 0 else 1.0
		var limb = body.limbs[0 if side_i == 0 else 2]
		for sc in [0.9, 1.0, 1.1]:
			body.set_arm_scale(sc)
			await _frames(10)
			var sol: Vector2 = limb.solver_lengths()
			_check("roll (%s, arm scale %.1f): the solver's segments are the rest chain's x the scale" % [side, sc], absf(sol.x + sol.y - body.arm_len_ref * sc) < 0.003, {"sol": sol, "ref": body.arm_len_ref})
			var shoulder: Vector3 = body.bone_global(side + "UpperArm").origin
			for deg in [45.0, 90.0, 135.0]:
				var dist := sqrt(sol.x * sol.x + sol.y * sol.y + 2.0 * sol.x * sol.y * cos(deg_to_rad(deg)))
				var dir: Vector3 = origin.global_transform.basis * Vector3(sgn * 0.45, -0.35, -1.0).normalized()
				var wrist := shoulder + dir * dist
				var kk: float = body.hand_k
				var gbw: Basis = origin.global_transform.basis * gbl
				var gl := Transform3D(gbl, (origin.global_transform.affine_inverse() * (wrist - gbw.y * 0.06 * kk)) / kk)
				scripted[side.to_lower()] = {"grip": gl, "aim": gl, "palm": gl, "default": gl}
				await _frames(12)
				var tgt: Vector3 = body.hand_targets[side_i].global_transform.origin
				var hand: Transform3D = body.bone_global(side + "Hand")
				var miss := hand.origin.distance_to(tgt)
				var drawn := Vector2(body.bone_global(side + "UpperArm").origin.distance_to(body.bone_global(side + "LowerArm").origin), body.bone_global(side + "LowerArm").origin.distance_to(hand.origin))
				var tag := "roll (%s, scale %.1f, %d deg)" % [side, sc, deg]
				_check("%s: the hand reaches the target (miss %.1f mm, within 20)" % [tag, miss * 1000.0], miss < 0.02, {"miss_m": miss})
				_check("%s: drawn upper arm and forearm (%.3f, %.3f m) equal the solver's (%.3f, %.3f m)" % [tag, drawn.x, drawn.y, sol.x, sol.y], absf(drawn.x - sol.x) < 0.002 and absf(drawn.y - sol.y) < 0.002, {"drawn": drawn, "solver": sol})
				_check("%s: the hand's basis is orthonormal at unit scale" % tag, _is_unit_rotation(hand.basis), {"basis": hand.basis})
				report["roll"]["%s %.1f %d" % [side, sc, deg]] = {"miss_m": miss, "drawn": [drawn.x, drawn.y], "solver": [sol.x, sol.y]}
	body.set_arm_scale(1.0)
	_wear(1.0)
	fit.wrist.set_arm_fit(true)
	_hands_for(1.7)
	head_real = Vector3(0, 1.7, 0)
	await _frames(10)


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
	for t in [head_tracker, trackers.get("left"), trackers.get("right")]:
		if t != null:
			XRServer.remove_tracker(t)
	quit(1 if bad.size() > 0 else 0)
