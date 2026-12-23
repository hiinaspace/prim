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
##   default    nothing touched = the Grip source with zero offsets: the hand nodes keep pose "default" (aim, the pointer's) and the wrists are built from the grip pose
##   source     grip / aim / palm each move the wrist target to the wrist of the same ideal hand (the scripted aim and palm
##              poses are the grip's by the OpenXR definitions, aim shifted ahead by the profile's tip distance), live;
##              Today's (the aim pose read as a grip) stays 5 cm or more away from it
##   offsets    per controller profile (Valve Index, Touch, generic, none bound): every source lands the wrist on the ideal
##              hand and the drawn palm faces and fingers point where the controller's do; the roll and nudge sliders move the
##              wrist by exactly what they say, mirrored between hands; a 90 degree wrist roll (controller and slider) turns the
##              drawn hand without a jump; offsets round-trip through the settings file, corrupt or out-of-range files fall back
##              to defaults; peers' datagram follows the offset and is still 248 bytes on 0xA701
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
const WristFit := preload("res://avatar/wrist_fit.gd")
const Wire := preload("res://avatar/body_wire.gd")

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
const PROFILES := {"index": "/interaction_profiles/valve/index_controller", "touch": "/interaction_profiles/oculus/touch_controller", "generic": "/interaction_profiles/htc/vive_controller", "frame": "/interaction_profiles/valve/frame_controller_valve", "none": ""}
## How far ahead of the palm the controller's aim pose sits, by profile family: restated here (cm), the table's own numbers
const AIM_AHEAD_CM := {"index": 5.0, "touch": 7.0, "generic": 6.0, "frame": 6.0, "none": 6.0}
var profile_of := {"left": "index", "right": "touch"} # side -> family the scripted tracker reports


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


## One ideal hand, three poses of it by the OpenXR definitions: the palm pose is the grip turned -90 degrees about X (the
## same for both hands), the aim pose is the palm pose with the origin `AIM_AHEAD_CM` ahead along the fingers (-Z of the palm
## pose). The action map binds the default pose to aim.
func _script_hand(side: String, grip: Transform3D) -> void:
	var palm := grip * Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-90.0)), Vector3.ZERO)
	var aim := palm * Transform3D(Basis.IDENTITY, Vector3(0, 0, -AIM_AHEAD_CM[profile_of[side]] * 0.01))
	scripted[side] = {"grip": grip, "aim": aim, "palm": palm, "default": aim}


func _tracker(side: String) -> void:
	var t := XRControllerTracker.new()
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	t.profile = PROFILES[profile_of[side]]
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
	fit.wrist_path = ProjectSettings.globalize_path("user://fit-test-wrist.json")
	DirAccess.remove_absolute(fit.wrist_path)
	if args.has("gate-off-faults"):
		fit.debug_gate = false # as a shipped build: PRIM_FAULT must be ignored by Fit
	fit.setup(rig, lb)
	# this probe runs at world scale 1: the person is the avatar's height (the scale test, scale_test.gd, covers the others)
	fit.wrist.height_cm = lb.avatar_eye_height() * 100.0
	fit.wrist.height_set = true
	cam.position.y = lb.avatar_eye_height()
	_check("lazy: an untouched session has exactly two extra tracking nodes (the shipped source's, one per hand) and none of the overlay or mirror", fit._pose_nodes.size() == 2 and fit._pose_nodes["left"].size() == 1 and fit._pose_nodes["left"].has("grip") and fit.overlay_root == null and fit.mirror_root == null and origin.get_child_count() == 1 + 2 + 2, {"n": origin.get_child_count()})
	await _frames(60)
	_check("the local body is wearing the avatar and posed", lb.body != null and lb.body.ready_pose, {})
	if lb.body == null:
		_finish(report)
		return

	# default: nothing changed
	var left_default: Transform3D = origin_tf * scripted["left"]["default"]
	_check("default: the hand nodes keep the pose they always had (aim) and the source is the shipped Grip", (rig.hand_nodes["left"] as XRController3D).pose == &"default" and fit.source == "grip",
		{"pose": str(rig.hand_nodes["left"].pose)})
	_check("default: the wrist target is the grip pose's wrist, the hand node's ray stays aim's", _near(lb.body.hand_targets[0].global_transform, Body.wrist_of(origin_tf * scripted["left"]["grip"], true)) and _ray_is_aim("left"), {})

	# each source
	var ideal := {}
	for side in ["left", "right"]:
		ideal[side] = Body.wrist_of(origin_tf * scripted[side]["grip"], side == "left") # the wrist of the hand the poses describe
	var prev := {}
	for src in ["default", "grip", "aim", "palm"]:
		fit.set_source(src)
		await _frames(45)
		var r: Dictionary = fit.report()
		report["sources"][src] = r
		for side in ["left", "right"]:
			var want: Transform3D = Body.wrist_of(origin_tf * scripted[side]["default"], side == "left") if src == "default" else ideal[side]
			var got: Transform3D = lb.body.hand_targets[0 if side == "left" else 1].global_transform
			_check("source %s: the %s wrist target is %s" % [src, side, "wrist_of(the default pose), today's" if src == "default" else "the ideal hand's wrist"], _near(got, want), {"got": got.origin, "want": want.origin})
			_check("source %s: the %s pointer ray (hand node origin and direction) is the aim pose's, untouched" % [src, side], _ray_is_aim(side), {})
			var h: Dictionary = r["hands"][side]
			_check("source %s: %s numbers are finite and tracked" % [src, side], h["tracked"] and _finite(h["pos_cm"]) and _finite(h["rot_deg"]) and _finite(h["target"]) and _finite(h["bone"]), h)
			# Every source but Today's lands on the ideal hand, so the bone must reach it. Today's reads the aim pose as a grip: it
			# falls short of the wrist by about 10 cm here, which is what the Fit page exists to show (held to 15 cm: the faults are metres off).
			var limit := 15.0 if src == "default" else 4.0
			_check("source %s: %s hand bone within %.0f cm of its target (reach)" % [src, side, limit], h["pos_cm"] <= limit, {"pos_cm": h["pos_cm"], "rot_deg": h["rot_deg"]})
			if src == "default":
				_check("source default: %s: Today's is far from the ideal wrist (it is the aim pose read as a grip, >= 5 cm)" % side, got.origin.distance_to((ideal[side] as Transform3D).origin) >= 0.05, {"cm": got.origin.distance_to((ideal[side] as Transform3D).origin) * 100.0})
			prev[side] = got
		var e: Dictionary = r["eye"]
		_check("source %s: the eye numbers are finite and the eye point is near the head (5 cm)" % src, _finite(e["error_cm"]) and _finite(e["avatar_m"]) and e["error_cm"] <= 5.0, e)
	var info: Dictionary = fit.info()
	_check("info: the menu's shape carries the source and both hands", info["source"] == "palm" and info["left"]["tracked"] and info["right"]["tracked"], info)

	# offsets move the wrist, never the pointer: the ray stays the aim pose's for every source with nudges and a roll set
	fit.set_roll(25.0)
	fit.set_nudge("along", 3.0)
	fit.set_nudge("out", -2.0)
	for src in ["default", "grip", "aim", "palm"]:
		fit.set_source(src)
		await _frames(20)
		for side in ["left", "right"]:
			_check("source %s with offsets: the %s pointer ray is still the aim pose's" % [src, side], _ray_is_aim(side), {})
	fit.set_roll(0.0)
	fit.set_nudge("along", 0.0)
	fit.set_nudge("out", 0.0)
	fit.set_source("palm")
	await _frames(10)

	# untracked hand
	lost["right"] = true
	await _frames(10)
	var ru: Dictionary = fit.report()
	var hr: Dictionary = ru["hands"]["right"]
	_check("untracked: the right hand reports untracked with zeros, never NaN", not hr["tracked"] and hr["pos_cm"] == 0.0 and hr["rot_deg"] == 0.0 and _finite(hr["pos_cm"]), hr)
	lost["right"] = false
	fit.set_source(WristFit.DEFAULT_SOURCE)
	await _frames(20)

	await _offset_checks(report)
	await _mirror_checks()
	await _overlay_checks()
	await _lazy_checks()
	await _probe_checks()
	_finish(report)



# ---- wrist offsets (round 2) ----------------------------------------------------------------

func _drawn_hand(side: String) -> Dictionary:
	# The drawn hand from bone positions only: finger direction wrist -> middle knuckle, palm normal from the knuckle line, signed by the rest pose (palms down).
	var b = lb.body
	var S: String = side.capitalize()
	var w: Vector3 = b.bone_global(S + "Hand").origin
	var mid: Vector3 = b.bone_global(S + "MiddleProximal").origin
	var idx: Vector3 = b.bone_global(S + "IndexProximal").origin
	var lit: Vector3 = b.bone_global(S + "LittleProximal").origin
	var f := (mid - w).normalized()
	var n := f.cross(idx - lit).normalized()
	var sk: Skeleton3D = b.skeleton
	var r := func(n_: String) -> Vector3: return sk.get_bone_global_rest(sk.find_bone(S + n_)).origin
	var rf: Vector3 = ((r.call("MiddleProximal") as Vector3) - (r.call("Hand") as Vector3)).normalized()
	var rn := rf.cross((r.call("IndexProximal") as Vector3) - (r.call("LittleProximal") as Vector3)).normalized()
	if rn.y > 0.0:
		n = -n
	return {"f": f, "n": n, "wrist": w}


func _deg(a: Vector3, b: Vector3) -> float:
	return rad_to_deg(acos(clampf(a.normalized().dot(b.normalized()), -1.0, 1.0)))


func _grip_world(side: String) -> Transform3D:
	return origin_tf * scripted[side]["grip"]


func _target(side: String) -> Transform3D:
	return lb.body.hand_targets[0 if side == "left" else 1].global_transform


func _set_profiles(left: String, right: String) -> void:
	profile_of = {"left": left, "right": right}
	for side in ["left", "right"]:
		(trackers[side] as XRControllerTracker).profile = PROFILES[profile_of[side]]
	_script_hand("left", Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), Vector3(-0.30, 1.15, -0.35)))
	_script_hand("right", Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), Vector3(0.30, 1.15, -0.35)))


## The anatomical directions of a hand in the world, from its grip pose by the OpenXR definition: fingers -Y, thumb -Z,
## palm normal +X (left) / -X (right).
func _anatomy(side: String) -> Dictionary:
	var g := _grip_world(side)
	var sx := 1.0 if side == "left" else -1.0
	return {"fingers": g.basis * Vector3(0, -1, 0), "thumb": g.basis * Vector3(0, 0, -1), "palm": g.basis * Vector3(sx, 0, 0)}


## Every offset back to zero on both hands, leaving the wrist source alone (Reset to default also clears the source).
func _clear_offsets() -> void:
	var wl: bool = fit.wrist.link
	fit.wrist.link = false
	for side in ["left", "right"]:
		for f in W_FIELDS:
			fit.wrist.set_field(side, f, 0.0)
	fit.wrist.link = wl


const W_FIELDS := ["roll", "along", "across", "out"]


func _offset_checks(report: Dictionary) -> void:
	var W := WristFit
	_set_profiles("index", "touch")
	var wf = fit.wrist
	# profiles are read from what is bound
	_check("profile: each hand reports the interaction profile its tracker has", wf.profile_of("left") == PROFILES["index"] and wf.profile_of("right") == PROFILES["touch"], {"l": wf.profile_of("left"), "r": wf.profile_of("right")})
	var fam := {"/interaction_profiles/valve/index_controller": "index", "/interaction_profiles/oculus/touch_controller": "touch", "/interaction_profiles/meta/touch_controller_plus": "touch",
		"/interaction_profiles/meta/touch_pro_controller": "touch", "/interaction_profiles/facebook/touch_controller_pro": "touch", "/interaction_profiles/htc/vive_controller": "generic", "": "generic", "/interaction_profiles/valve/frame_controller_valve": "frame",
		"/interaction_profiles/acme/not_touch_at_all_touch": "generic", "/interaction_profiles/none": "generic"}
	var fam_ok := true
	for k in fam:
		fam_ok = fam_ok and W.family_of(k) == fam[k]
	_check("profile: Index, the Touch family (exact known paths) and anything else, a lookalike path included, are told apart", fam_ok and not W.is_bound_profile("") and not W.is_bound_profile("/interaction_profiles/none") and W.is_bound_profile(PROFILES["index"]), {})
	_check("default: nothing set, the default source is the shipped one and the offsets are all zero",
		W.DEFAULT_SOURCE == "grip" and wf.is_default("left") and wf.is_default("right") and wf.link, {"src": W.DEFAULT_SOURCE})
	# Today's stays the plain grip mapping, whatever the profile: the frame is the very transform it was given
	var today_same := true
	for side in ["left", "right"]:
		var node: XRController3D = rig.hand_nodes[side]
		wf.source = "default"
		today_same = today_same and wf.grip_for(side, node.global_transform) == node.global_transform
		wf.source = W.DEFAULT_SOURCE
		today_same = today_same and wf.grip_for(side, node.global_transform) == node.global_transform
	_check("default: with nothing touched the grip frame handed to the body is the hand node's own transform (main's behaviour)", today_same, {})
	# idle cost: nothing set and the default source: LocalBody sees one cached boolean, and nothing is recomputed per frame
	await _frames(5)
	var comp0: int = wf.computed
	var refr0: int = wf.refreshes
	await _frames(30)
	_check("idle: nothing set, default source: the cached flag is off, no per-frame mapping work and no cache recompute", wf.idle and wf.computed == comp0 and wf.refreshes == refr0, {"computed": wf.computed - comp0, "refreshes": wf.refreshes - refr0})
	_set_profiles("touch", "index")
	await _frames(2)
	_check("idle: a profile that changes is noticed by the signal (the cache is recomputed then, and only then)", wf.refreshes > refr0 and wf.profile_of("left") == PROFILES["touch"] and wf.profile_of("right") == PROFILES["index"], {"refreshes": wf.refreshes - refr0})
	_set_profiles("index", "touch")
	await _frames(2)

	# the Steam Frame controller's shipped start values (VRChat probe 2026-12-16: tools/test-fit-vrc-defaults.py pins the numbers): on the
	# grip source the wrist is 1.25 cm further along the fingers and 3.5 cm onto the back of the hand than the plain grip mapping, in real cm
	# (k x as far in avatar space); that must reach the body, so the idle shortcut must be off for it; Index and Touch stay plain
	_set_profiles("frame", "frame")
	fit.set_source("grip")
	await _frames(40)
	var fr_ok: bool = not wf.idle and wf.active and wf.source == "grip"
	var fr_detail := {"idle": wf.idle, "active": wf.active, "src": wf.source}
	for side in ["left", "right"]:
		var plain: Transform3D = Body.wrist_of(_grip_world(side), side == "left", wf.scale_k)
		var moved: Vector3 = _target(side).origin - plain.origin
		var gb: Basis = _grip_world(side).basis
		var local: Vector3 = gb.inverse() * moved # grip frame: +Y toward the wrist, -Y fingers, +X the left palm normal
		var sx := 1.0 if side == "left" else -1.0
		var want: Vector3 = Vector3(sx * -0.035, -0.0125, 0.0) * wf.scale_k
		fr_ok = fr_ok and local.distance_to(want) < 0.001 * maxf(wf.scale_k, 0.25)
		fr_detail[side] = {"local_cm": local * 100.0, "want_cm": want * 100.0}
	_check("frame: the Steam Frame controller's grip start values (along +1.25, out -3.5 cm) reach the wrist target, and the idle shortcut is off", fr_ok, fr_detail)
	_set_profiles("index", "touch")
	await _frames(2)
	_check("frame: Index and Touch grip stay idle with nothing set", wf.idle, {})

	# every profile, every source: the wrist is the ideal hand's, the drawn palm and fingers point where the controller's do
	var sweep := {}
	for family in ["index", "touch", "generic", "none"]:
		_set_profiles(family, family)
		for src in ["grip", "aim", "palm"]:
			fit.set_source(src)
			await _frames(40)
			for side in ["left", "right"]:
				var ideal: Transform3D = Body.wrist_of(_grip_world(side), side == "left")
				var got := _target(side)
				var an := _anatomy(side)
				var g := _drawn_hand(side)
				var tag := "%s/%s/%s" % [family, src, side]
				var d_cm := got.origin.distance_to(ideal.origin) * 100.0
				var bone_cm: float = (g["wrist"] as Vector3).distance_to(ideal.origin) * 100.0
				var pn := _deg(g["n"], an["palm"])
				var fd := _deg(g["f"], an["fingers"])
				sweep[tag] = {"target_cm": d_cm, "bone_cm": bone_cm, "palm_deg": pn, "finger_deg": fd}
				_check("geometry %s: the wrist target is the ideal hand's wrist (2 mm)" % tag, d_cm < 0.2, {"cm": d_cm})
				_check("geometry %s: the drawn wrist is within 4 cm of it" % tag, bone_cm < 4.0, {"cm": bone_cm})
				_check("geometry %s: the drawn palm normal points where the controller's palm does (20 deg)" % tag, pn <= 20.0, {"deg": pn})
				_check("geometry %s: the drawn fingers point where the controller's do (20 deg)" % tag, fd <= 20.0, {"deg": fd})
	report["geometry"] = sweep
	_set_profiles("index", "touch")
	fit.set_source("grip")
	await _frames(30)

	# nudges move the wrist by what they say, along the hand's own directions, mirrored
	var axes := {"along": "fingers", "across": "thumb", "out": "palm"}
	fit.set_link(false)
	for axis in axes:
		for cm in [3.0, -2.5]:
			fit.set_edit_side("left")
			fit.set_nudge(axis, cm)
			await _frames(3)
			var l_ideal: Transform3D = Body.wrist_of(_grip_world("left"), true)
			var r_ideal: Transform3D = Body.wrist_of(_grip_world("right"), false)
			var want_l: Vector3 = l_ideal.origin + (_anatomy("left")[axes[axis]] as Vector3) * cm * 0.01
			_check("nudge %s %+.1f cm: the left wrist target moves that far in the hand's own direction" % [axis, cm], _target("left").origin.distance_to(want_l) < 0.001, {"got": _target("left").origin.distance_to(l_ideal.origin) * 100.0})
			_check("nudge %s %+.1f cm: unlinked, the right hand does not move" % [axis, cm], _target("right").origin.distance_to(r_ideal.origin) < 0.001, {})
			_clear_offsets()
	fit.set_link(true)
	fit.set_edit_side("left")
	fit.set_nudge("out", 2.0)
	fit.set_nudge("along", -1.0)
	await _frames(3)
	var both := true
	for side in ["left", "right"]:
		var ideal2: Transform3D = Body.wrist_of(_grip_world(side), side == "left")
		var an2 := _anatomy(side)
		var want2: Vector3 = ideal2.origin + (an2["palm"] as Vector3) * 0.02 + (an2["fingers"] as Vector3) * -0.01
		both = both and _target(side).origin.distance_to(want2) < 0.001
	_check("link: one edit on the left sets both wrists the same anatomical way (mirrored)", both and wf.user_of("right")["out"] == 2.0 and wf.user_of("right")["along"] == -1.0, {"r": wf.user_of("right")})
	var peers_before: PackedByteArray = Wire.encode(lb.body.read_snapshot(1))
	fit.reset_offsets()
	await _frames(40)
	_check("reset: back to the defaults for both hands (linked), and the saved wrist source goes too (Today's again)",
		wf.is_default("left") and wf.is_default("right") and wf.source == W.DEFAULT_SOURCE and fit.source == W.DEFAULT_SOURCE and wf.idle
		and _near(_target("left"), Body.wrist_of(origin_tf * scripted["left"]["grip"], true)), {"src": wf.source})
	fit.set_source("grip")
	await _frames(40)
	var peers_zero: PackedByteArray = Wire.encode(lb.body.read_snapshot(1))

	# roll: by the slider, the wrist stays and the hand turns about the forearm by that angle, palm up for a positive number
	var n0 := {"left": (_drawn_hand("left")["n"] as Vector3), "right": (_drawn_hand("right")["n"] as Vector3)}
	var base_tf := {"left": _target("left"), "right": _target("right")}
	fit.set_roll(30.0)
	await _frames(40)
	var roll_ok := true
	var roll_detail := {}
	for side in ["left", "right"]:
		var tf := _target(side)
		var b0: Transform3D = base_tf[side]
		var q: Quaternion = (b0.basis.orthonormalized().inverse() * tf.basis.orthonormalized()).get_rotation_quaternion()
		var ang := rad_to_deg(q.get_angle())
		var axis_world: Vector3 = _grip_world(side).basis.y
		var ax: Vector3 = (b0.basis * q.get_axis()).normalized()
		var n1: Vector3 = _drawn_hand(side)["n"]
		roll_detail[side] = {"deg": ang, "axis_dot": ax.dot(axis_world), "wrist_moved_mm": tf.origin.distance_to(b0.origin) * 1000.0, "n_dy": n1.y - n0[side].y, "toward_thumb": (n1 - n0[side]).dot(_anatomy(side)["thumb"])}
		roll_ok = roll_ok and absf(ang - 30.0) < 0.5 and absf(ax.dot(axis_world)) > 0.999 and tf.origin.distance_to(b0.origin) < 0.001 and (n1 - n0[side]).dot(_anatomy(side)["thumb"]) > 0.2
	_check("roll +30: both wrists turn 30 degrees about the forearm axis without moving, and both palms turn toward the thumb (supination)", roll_ok, roll_detail)
	var peers_roll: PackedByteArray = Wire.encode(lb.body.read_snapshot(1))
	_clear_offsets()
	await _frames(5)
	_check("peers: the body datagram follows the offset (it changes with the roll) and is 248 bytes on channel 0xA701 either way",
		peers_roll != peers_zero and peers_roll.size() == 248 and peers_zero.size() == 248 and peers_before.size() == 248 and Wire.CHANNEL == 0xA701 and Wire.SIZE == 248, {"sizes": [peers_roll.size(), peers_zero.size()]})

	await _axes_checks(report)
	await _roll_sweeps(report)
	_persistence_checks()


## For every source, Today's included: +Forward moves the wrist along the fingers, +Thumb side toward the thumb, +Palm side out
## of the palm (for both hands), and a roll turns the hand about the forearm axis. The directions are the ideal hand's own (the
## OpenXR grip: fingers -Y, thumb -Z, palm normal +X for the left and -X for the right), whichever pose drives the wrist.
func _axes_checks(report: Dictionary) -> void:
	_set_profiles("index", "touch")
	fit.set_link(true)
	var axes := {"along": "fingers", "across": "thumb", "out": "palm"}
	var out := {}
	var ok := true
	var bad := []
	for src in ["default", "grip", "aim", "palm"]:
		fit.set_source(src)
		_clear_offsets()
		await _frames(6)
		var base := {"left": _target("left"), "right": _target("right")}
		out[src] = {}
		for axis in axes:
			fit.set_edit_side("left")
			fit.set_nudge(axis, 3.0)
			await _frames(4)
			for side in ["left", "right"]:
				var d: Vector3 = _target(side).origin - (base[side] as Transform3D).origin
				var want: Vector3 = (_anatomy(side)[axes[axis]] as Vector3) * 0.03
				var err := d.distance_to(want)
				out[src][side + "." + axis] = {"delta_cm": [d.x * 100.0, d.y * 100.0, d.z * 100.0], "err_mm": err * 1000.0}
				if err > 0.002:
					ok = false
					bad.append("%s/%s/%s" % [src, side, axis])
			_clear_offsets()
			await _frames(3)
		fit.set_roll(30.0)
		await _frames(6)
		for side in ["left", "right"]:
			var b0: Transform3D = base[side]
			var tf := _target(side)
			var q: Quaternion = (b0.basis.orthonormalized().inverse() * tf.basis.orthonormalized()).get_rotation_quaternion()
			var ax: Vector3 = (b0.basis * q.get_axis()).normalized()
			var arm: Vector3 = _grip_world(side).basis.y
			var deg := rad_to_deg(q.get_angle())
			var moved_mm := tf.origin.distance_to(b0.origin) * 1000.0
			out[src][side + ".roll"] = {"deg": deg, "axis_dot": ax.dot(arm), "wrist_moved_mm": moved_mm}
			if absf(deg - 30.0) > 0.5 or absf(ax.dot(arm)) < 0.999 or moved_mm > 0.5:
				ok = false
				bad.append("%s/%s/roll" % [src, side])
		_clear_offsets()
		await _frames(3)
	fit.reset_offsets()
	await _frames(5)
	report["axes"] = out
	_check("axes: for every source (Today's too) and both hands, +Forward moves the wrist along the fingers, +Thumb side toward the thumb, +Palm side out of the palm (3 cm, 2 mm), and a roll turns about the forearm axis without moving the wrist (0.5 mm)", ok, {"bad": bad})


## A hand's drawn orientation turned from one pose to the next must change by about the step, never jump.
func _sweep_turn(label: String, steps: Array, apply: Callable, total_expect: float, step_limit: float, report: Dictionary) -> void:
	var worst := {"left": 0.0, "right": 0.0}
	var first := {}
	var last := {}
	var prev := {}
	var wrist0 := {}
	var wrist_drift := 0.0
	for st in steps:
		apply.call(st)
		await _frames(3)
		for side in ["left", "right"]:
			var b: Basis = lb.body.bone_global(("Left" if side == "left" else "Right") + "Hand").basis.orthonormalized()
			var w: Vector3 = _target(side).origin
			if not first.has(side):
				first[side] = b
				wrist0[side] = w
			if prev.has(side):
				worst[side] = maxf(worst[side], rad_to_deg((prev[side].inverse() * b).get_rotation_quaternion().get_angle()))
			wrist_drift = maxf(wrist_drift, w.distance_to(wrist0[side]))
			prev[side] = b
			last[side] = b
	var detail := {"worst_step_deg": worst, "wrist_target_drift_mm": wrist_drift * 1000.0}
	var total_ok := true
	for side in ["left", "right"]:
		var tot := rad_to_deg((first[side].inverse() * last[side]).get_rotation_quaternion().get_angle())
		detail[side + "_total_deg"] = tot
		total_ok = total_ok and absf(tot - total_expect) < 20.0
	report["roll_" + label] = detail
	_check("roll sweep (%s): the drawn hand turns about %d degrees in all, in steps no bigger than %d degrees (no jump)" % [label, int(total_expect), int(step_limit)], total_ok and worst["left"] <= step_limit and worst["right"] <= step_limit, detail)


func _roll_sweeps(report: Dictionary) -> void:
	var steps_c := []
	for i in 31: # 0 to 90 degrees in 3 degree steps
		steps_c.append(i * 3.0)
	var g0 := {"left": scripted["left"]["grip"], "right": scripted["right"]["grip"]}
	var turn_c := func(deg: float) -> void:
		for side in ["left", "right"]:
			scripted[side]["grip"] = (g0[side] as Transform3D) * Transform3D(Basis(Vector3.UP, deg_to_rad(deg)), Vector3.ZERO)
	fit.set_source("grip")
	await _frames(20)
	# the person turns their wrist: the controller rolls about its forearm axis; the wrist target keeps its place
	await _sweep_turn("controller", steps_c, turn_c, 90.0, 9.0, report)
	for side in ["left", "right"]:
		scripted[side]["grip"] = g0[side]
	await _frames(20)
	var steps_s := []
	for i in 31: # -45 to 45 degrees by the slider, 3 degree steps
		steps_s.append(-45.0 + i * 3.0)
	await _sweep_turn("slider", steps_s, func(deg: float) -> void: fit.set_roll(deg), 90.0, 9.0, report)
	fit.reset_offsets()
	await _frames(10)
	fit.set_source(WristFit.DEFAULT_SOURCE)
	await _frames(10)


func _mkw(file: String, profiles: Dictionary):
	var w = WristFit.new()
	w.path = file
	w.fault = fit.wrist.fault # the fault the run was started with (the gate was applied by FitDebug)
	w.profile_override = profiles
	w.load_saved()
	return w


## How many temp files of the writer are beside `fname` in `dir` (name starts with fname + "." and ends in ".tmp").
func _tmp_files(dir: String, fname: String) -> int:
	var n := 0
	for f in DirAccess.get_files_at(dir):
		if f.begins_with(fname + ".") and f.ends_with(".tmp"):
			n += 1
	return n


func _put_file(file: String, text: String) -> void:
	var f := FileAccess.open(file, FileAccess.WRITE)
	f.store_string(text)
	f.close()


func _persistence_checks() -> void:
	var W := WristFit
	var dir := ProjectSettings.globalize_path("user://fit-persist")
	DirAccess.make_dir_recursive_absolute(dir)
	var tmp := dir.path_join("p.json")
	for n in ["p.json", "p.json.tmp", "d.json", "l.json", "target.json"]:
		DirAccess.remove_absolute(dir.path_join(n))
	var P := {"left": PROFILES["index"], "right": PROFILES["touch"]}
	var IX: String = PROFILES["index"]
	var a = _mkw(tmp, P)
	a.link = false
	a.set_field("left", "roll", 12.0)
	a.set_field("left", "along", 1.5)
	a.set_field("right", "out", -2.5)
	a.set_field("right", "roll", 99.0) # clamps
	_check("settings: a set value is clamped to the range and snapped to its step", a.user_of("right")["roll"] == 45.0 and a.user_of("left")["roll"] == 12.0 and W.clamp_field("along", 1.26) == 1.5 and W.clamp_field("out", 9.0) == 5.0, {})
	a.flush()
	_check("settings: written on a commit, atomically (the file is there, no temp file is left beside it)", FileAccess.file_exists(tmp) and _tmp_files(dir, "p.json") == 0 and a.writes == 1, {"writes": a.writes, "tmp": _tmp_files(dir, "p.json")})
	var b = _mkw(tmp, P)
	var same := true
	for side in ["left", "right"]:
		for k in W.FIELDS:
			same = same and b.user_of(side)[k] == a.user_of(side)[k]
	_check("settings: every offset round-trips (per hand), and the link flag", same and b.link == false and b.user_of("left")["along"] == 1.5 and b.user_of("right")["out"] == -2.5, {"left": b.user_of("left"), "right": b.user_of("right")})
	var c = _mkw(tmp, {"left": PROFILES["touch"], "right": PROFILES["index"]})
	_check("settings: kept per controller profile: the same hand on another profile starts at the defaults", c.is_default("left") and c.is_default("right"), {})
	# nothing changed: nothing written; a drag is debounced
	var w0: int = a.writes
	a.set_field("left", "roll", 12.0)
	a.flush()
	_check("settings: setting the value that is already there writes nothing", a.writes == w0, {"writes": a.writes - w0})
	for i in 60: # a slider dragged, a new value every 20 ms: nothing is written while it moves
		a.set_field("left", "roll", float(i % 40 - 20))
	var drag_writes: int = a.writes - w0
	var on_disk_during: float = _mkw(tmp, P).user_of("left")["roll"]
	a.flush() # the release
	var released: int = a.writes - w0
	var last: float = _mkw(tmp, P).user_of("left")["roll"]
	_check("settings: dragging a slider writes nothing while it moves; the release writes once and the file holds the last value", drag_writes == 0 and on_disk_during == 12.0 and released == 1 and last == a.user_of("left")["roll"], {"during": drag_writes, "on_disk_during": on_disk_during, "released": released, "saved": last})
	# the temp file has a name of its own: one that is already there (another writer's, an old run's) is neither clobbered nor reused
	_put_file(dir.path_join("p.json.tmp"), "keep")
	a.set_field("left", "roll", 3.0)
	a.flush()
	_check("settings: an existing p.json.tmp is not touched by a save, and no temp file of ours is left", FileAccess.get_file_as_string(dir.path_join("p.json.tmp")) == "keep" and _tmp_files(dir, "p.json") == 1 and _mkw(tmp, P).user_of("left")["roll"] == 3.0, {"tmp": _tmp_files(dir, "p.json")})
	DirAccess.remove_absolute(dir.path_join("p.json.tmp"))
	# a destination that is a directory or a symlink is refused, with one warning, and nothing is overwritten
	DirAccess.make_dir_absolute(dir.path_join("d.json"))
	var dd = _mkw(dir.path_join("d.json"), P)
	dd.set_field("left", "roll", 5.0)
	dd.flush()
	dd.set_field("left", "roll", 6.0)
	dd.flush()
	_check("settings: a directory at the destination is refused (no write, one warning, still a directory)", dd.writes == 0 and dd._warned and DirAccess.dir_exists_absolute(dir.path_join("d.json")), {"writes": dd.writes})
	_check("settings: a failed write keeps the change pending", dd._dirty, {})
	DirAccess.remove_absolute(dir.path_join("d.json")) # whatever was in the way is gone
	dd.flush() # the next commit retries
	_check("settings: the next commit retries the failed write and it lands", dd.writes == 1 and not dd._dirty and _mkw(dir.path_join("d.json"), P).user_of("left")["roll"] == 6.0, {"writes": dd.writes})
	_put_file(dir.path_join("target.json"), "keep")
	var ln_rc := OS.execute("ln", ["-s", "target.json", dir.path_join("l.json")])
	var sl = _mkw(dir.path_join("l.json"), P)
	sl.set_field("left", "roll", 5.0)
	sl.flush()
	_check("settings: a symlink at the destination is refused (the file it points to is untouched)", ln_rc == 0 and sl.writes == 0 and FileAccess.get_file_as_string(dir.path_join("target.json")) == "keep", {"ln": ln_rc, "writes": sl.writes})
	# no edit, source or mirror is accepted while a hand's profile is unbound, and nothing is saved
	var up := dir.path_join("u.json")
	DirAccess.remove_absolute(up)
	var u = _mkw(up, {"left": "", "right": W.UNBOUND})
	u.link = false
	u.set_field("left", "roll", 10.0)
	u.set_field("right", "along", 2.0)
	var src_ok: bool = u.set_source("grip")
	u.flush()
	_check("unbound: an edit on a hand with no bound profile changes nothing and saves nothing (not even under a generic key)", u.is_default("left") and u.is_default("right") and not FileAccess.file_exists(up), {})
	_check("unbound: a source cannot be chosen (it would attach to whichever controller binds first)", not src_ok and u.source == W.DEFAULT_SOURCE and not FileAccess.file_exists(up), {"source": u.source})
	var m_ok: bool = u.set_link(true, "left")
	_check("unbound: mirroring from an unbound hand is refused in WristFit itself", not m_ok and not u.link, {})
	var half = _mkw(dir.path_join("h.json"), {"left": PROFILES["index"], "right": ""})
	half.link = false
	half.set_field("left", "roll", 9.0)
	var m_to: bool = half.set_link(true, "left")
	var m_from: bool = half.set_link(true, "right")
	_check("unbound: mirroring to an unbound hand, or from it onto a bound one, is refused and copies nothing", not m_to and not m_from and not half.link and half.user_of("left")["roll"] == 9.0, {})
	var bound_pair = _mkw(dir.path_join("h.json"), P)
	bound_pair.link = false
	bound_pair.set_field("left", "roll", 9.0)
	_check("unbound: with both hands bound the mirror is accepted and copies", bound_pair.set_link(true, "left") and bound_pair.link and bound_pair.user_of("right")["roll"] == 9.0, {})
	# is_bound guard (round 3): with the hands linked, an edit, a reset or a mirror from the UNBOUND hand must not touch the bound hand's calibration
	var ug = _mkw(dir.path_join("ug.json"), {"left": PROFILES["index"], "right": ""})
	ug.link = false
	ug.set_field("left", "roll", 9.0)
	ug.set_field("left", "along", 3.0)
	ug.link = true
	ug.set_field("right", "roll", 25.0)
	var ug1: bool = ug.user_of("left")["roll"] == 9.0 and ug.user_of("left")["along"] == 3.0
	ug.set_field("right", "out", -4.0)
	var ug2: bool = ug.user_of("left")["out"] == 0.0
	ug.reset("right")
	var ug3: bool = ug.user_of("left")["roll"] == 9.0 and ug.user_of("left")["along"] == 3.0
	var ug4: bool = not ug.set_link(true, "right") and ug.user_of("left")["roll"] == 9.0
	ug.flush()
	var ug5: bool = _mkw(dir.path_join("ug.json"), {"left": PROFILES["index"], "right": ""}).user_of("left")["roll"] == 9.0
	_check("is_bound guard: with the hands linked, set_field from the unbound hand does not change the bound one", ug1 and ug2, {"roll": ug.user_of("left")["roll"], "out": ug.user_of("left")["out"]})
	_check("is_bound guard: reset and set_link from the unbound hand leave the bound hand's saved calibration alone, in memory and on disk", ug3 and ug4 and ug5, {"ug3": ug3, "ug4": ug4, "ug5": ug5})
	ug.reset("left")
	_check("is_bound guard: the bound hand can still reset itself", ug.is_default("left"), {})
	DirAccess.remove_absolute(dir.path_join("g.json"))
	DirAccess.remove_absolute(dir.path_join("h.json"))
	u.profile_override = P
	u.flush()
	_check("unbound: once bound a source can be chosen and is saved under the real profile", u.set_source("grip") and u.source == "grip" and (JSON.parse_string(FileAccess.get_file_as_string(up)) as Dictionary).get("sources", {}).get(IX, "") == "grip", {})
	u.set_field("left", "roll", 10.0)
	u.flush()
	_check("unbound: once bound the same edit takes and is saved under that profile", u.user_of("left")["roll"] == 10.0 and _mkw(up, P).user_of("left")["roll"] == 10.0, {})
	DirAccess.remove_absolute(up)
	# the wrist source is saved per profile with the offsets
	var sp := dir.path_join("s.json")
	DirAccess.remove_absolute(sp)
	var fresh = _mkw(sp, P)
	_check("source: a user who never touched anything starts on the shipped default source with no offsets", fresh.source == W.DEFAULT_SOURCE and fresh.is_default("left") and fresh.idle, {"src": fresh.source})
	fresh.set_source("aim")
	fresh.set_field("left", "roll", 5.0)
	fresh.flush()
	var again = _mkw(sp, P)
	_check("source: the chosen source comes back at the next start with its offsets (so they are not applied to Today's)", again.source == "aim" and again.user_of("left")["roll"] == 5.0 and again.active, {"src": again.source})
	var other = _mkw(sp, {"left": PROFILES["generic"], "right": PROFILES["generic"]})
	_check("source: another controller profile does not inherit it", other.source == W.DEFAULT_SOURCE and other.is_default("left"), {"src": other.source})
	again.reset("left")
	again.flush()
	var cleared = _mkw(sp, P)
	_check("source: Reset to default clears the saved source too", cleared.source == W.DEFAULT_SOURCE and cleared.is_default("left") and cleared.idle, {"src": cleared.source})
	DirAccess.remove_absolute(sp)
	# corrupt and out-of-range files: defaults, no crash
	var junk := {
		"not json": "{{{ not json",
		"empty": "",
		"array": "[1, 2, 3]",
		"offsets string": '{"v": 1, "offsets": "x"}',
		"entry not object": '{"offsets": {"%s": 7}}' % IX,
		"text value": '{"offsets": {"%s": {"left": {"roll": "ninety"}}}}' % IX,
		"bool and null": '{"offsets": {"%s": {"left": {"roll": true, "along": null}}}}' % IX,
		"huge": '{"offsets": {"%s": {"left": {"roll": 1e999}}}}' % IX,
		"bad source": '{"sources": {"%s": "elbow", "x": 3}}' % IX,
	}
	var all_default := true
	var names := []
	for k in junk:
		_put_file(tmp, junk[k])
		var e = _mkw(tmp, {"left": IX, "right": IX})
		var ok: bool = e.is_default("left") and e.is_default("right") and e.link == true and e.source == W.DEFAULT_SOURCE
		all_default = all_default and ok
		if not ok:
			names.append(k)
	_check("settings: corrupt or unusable stored values fall back to defaults and never crash", all_default, {"not defaulted": names})
	# within a readable file a bad FIELD is clamped or dropped, never the whole hand
	_put_file(tmp, '{"offsets": {"%s": {"left": {"roll": 500, "along": 1, "across": "x", "out": -9}, "right": {"roll": 400, "along": 2}}}}' % IX)
	var g = _mkw(tmp, {"left": IX, "right": IX})
	var lu: Dictionary = g.user_of("left")
	var ru: Dictionary = g.user_of("right")
	_check("settings: a bad field is clamped (out of range) or dropped (not a number); the hand's other fields stay", lu["roll"] == 45.0 and lu["along"] == 1.0 and lu["across"] == 0.0 and lu["out"] == -5.0 and ru["roll"] == 45.0 and ru["along"] == 2.0, {"left": lu, "right": ru})
	_put_file(tmp, '{"offsets": {"%s": {"left": {"roll": 10}, "right": {"roll": 1e999, "along": 1}}}}' % IX)
	var g2 = _mkw(tmp, {"left": IX, "right": IX})
	_check("settings: one bad entry does not take a good one with it", g2.user_of("left")["roll"] == 10.0 and g2.user_of("right")["roll"] == 0.0 and g2.user_of("right")["along"] == 1.0, {})
	# the live page saves where it was told and the file has the offsets
	fit.set_link(true)
	fit.set_edit_side("right")
	fit.set_nudge("across", 1.0)
	fit.flush()
	var live = _mkw(fit.wrist_path, {"left": PROFILES["index"], "right": PROFILES["touch"]})
	_check("settings: an edit on the page is in the file the next start reads", live.user_of("right")["across"] == 1.0 and live.user_of("left")["across"] == 1.0 and live.link, {})
	# the commit that matters in a real session: overlay and probe off (nothing runs per frame), a slider dragged, then released
	fit.set_overlay(false)
	fit.set_edit_side("left")
	fit.set_link(false) # a discrete button: it commits at once
	DirAccess.remove_absolute(fit.wrist_path)
	for v in [2.0, 4.0, 6.0, 8.0]:
		fit.set_roll(v)
	var during := FileAccess.file_exists(fit.wrist_path)
	fit.flush() # what the panel calls when the slider is released
	var released_a = _mkw(fit.wrist_path, {"left": PROFILES["index"], "right": PROFILES["touch"]})
	_check("settings: with the overlay and probe off (no per-frame process) a slider drag writes nothing and its release writes the file", not fit.is_processing() and not during and FileAccess.file_exists(fit.wrist_path) and released_a.user_of("left")["roll"] == 8.0, {"processing": fit.is_processing(), "during": during})
	fit.set_link(true)
	fit.reset_offsets()
	for n in ["p.json", "p.json.tmp", "d.json", "l.json", "target.json", "u.json", "s.json"]:
		DirAccess.remove_absolute(dir.path_join(n))
	DirAccess.remove_absolute(dir)


## The hand node's ray (origin, -Z) is the aim pose's, whatever the wrist source and offsets are: the pointer, grab and menu ray hang off it.
func _ray_is_aim(side: String) -> bool:
	var n: XRController3D = rig.hand_nodes[side]
	var want: Transform3D = origin_tf * scripted[side]["default"]
	var got := n.global_transform
	return n.pose == &"default" and got.origin.distance_to(want.origin) < 0.001 and (-got.basis.z).angle_to(-want.basis.z) < 0.01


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
	var ms: float = fit.mirror_avatar_scale() # the mirror follows the avatar's size (round 3): the same picture for a short avatar as for a tall one
	_check("mirror: it is the avatar's eye height over 1.6 m big (%.3f)" % (lb.avatar_eye_height() / 1.6), absf(ms - clampf(lb.avatar_eye_height() / 1.6, 0.25, 4.0)) < 0.001, {"ms": ms})
	var want_pos := stand + fwd * FitDebug.MIRROR_DIST * ms + Vector3(0, FitDebug.MIRROR_CENTER_Y * ms, 0)
	_check("mirror: the glass is 1.5 m (x its scale) ahead of where the player stood", m.global_position.distance_to(want_pos) < 0.001, {"pos": m.global_position, "want": want_pos})
	_check("mirror: the glass is 1.2 x 2.0 m (x its scale), standing on the floor, upright and facing the player",
		(q.mesh as QuadMesh).size.is_equal_approx(Vector2(1.2, 2.0) * ms) and m.size.is_equal_approx(Vector2(1.2, 2.0) * ms) and absf(m.global_position.y - ms) < 0.001 and m.global_transform.basis.z.dot(-fwd) > 0.999 and m.global_transform.basis.y.dot(Vector3.UP) > 0.999, {"size": (q.mesh as QuadMesh).size})
	_check("mirror: one view on the desktop, the size of the window, MSAA, linear HDR, no 3D scaling",
		m.views.size() == 1 and vp.size == Vector2i(get_root().get_visible_rect().size) and vp.msaa_3d != Viewport.MSAA_DISABLED and vp.use_hdr_2d and vp.scaling_3d_scale == 1.0 and not vp.use_xr, {"size": vp.size, "msaa": vp.msaa_3d})
	_check("mirror: the views render while the glass can be seen", vp.render_target_update_mode == SubViewport.UPDATE_ALWAYS and m.visible_now, {"visible": m.visible_now})
	var sh: String = (q.material_override as ShaderMaterial).shader.code
	_check("mirror: the glass samples the eye's own pixel by SCREEN_UV, per eye by VIEW_INDEX, flipped back in x",
		sh.contains("1.0 - SCREEN_UV.x") and sh.contains("VIEW_INDEX") and sh.contains("tex_left") and sh.contains("tex_right") and not sh.contains("source_color") and not sh.contains("pow("), {})
	_check("mirror: Camera3D.override_projection exists (engine patch 0008) and is set", "override_projection" in c and not _proj_same(c.get("override_projection") as Projection, Projection(Vector4(), Vector4(), Vector4(), Vector4())), {})
	_mirror_math(m)
	_mirror_world_scale(m)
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
	_check("mirror: two eyes make two views at the eye's size, each with its own reflected camera",
		m.views.size() == 2 and (m.views[1]["vp"] as SubViewport).size == Vector2i(640, 720) and m.last.size() == 2 and not (m.last[0]["transform"] as Transform3D).origin.is_equal_approx((m.last[1]["transform"] as Transform3D).origin), {"views": m.views.size()})
	var tl = (m.get_node("MirrorGlass").material_override as ShaderMaterial)
	_check("mirror: each eye's texture is bound to its own sampler (eye 0 to the left sampler, eye 1 to the right)",
		tl.get_shader_parameter("tex_left") == (m.views[0]["vp"] as SubViewport).get_texture() and tl.get_shader_parameter("tex_right") == (m.views[1]["vp"] as SubViewport).get_texture(), {})
	fit.set_mirror_scale(0.3)
	var lo: Vector2i = (m.views[0]["vp"] as SubViewport).size
	var lo_tex: Vector2i = Vector2i((m.views[0]["vp"] as SubViewport).get_texture().get_size())
	fit.set_mirror_scale(0.75)
	var mid: Vector2i = (m.views[1]["vp"] as SubViewport).size
	var mid_s3: float = (m.views[1]["vp"] as SubViewport).scaling_3d_scale
	fit.set_mirror_scale(7.0)
	_check("mirror: the resolution scale is 0.5 to 1.0 (clamped) and sets the viewport's own size, texture included (no 3D scaling)",
		lo == Vector2i(320, 360) and lo_tex == lo and mid == Vector2i(480, 540) and mid_s3 == 1.0 and m.resolution_scale == 1.0 and (m.views[0]["vp"] as SubViewport).size == Vector2i(640, 720), {"lo": lo, "lo_tex": lo_tex, "mid": mid})
	# each eye on its own: the first looks away from the glass, the second at it
	m.apply_eyes([{"transform": away, "projection": pr, "size": Vector2i(640, 720)}, {"transform": e1, "projection": pr, "size": Vector2i(640, 720)}])
	var cam0: Camera3D = m.views[0]["cam"]
	var ov0 := cam0.get("override_projection") as Projection
	_check("mirror: an eye that does not see the glass gets no render and no matrix while the other eye renders",
		(m.views[0]["vp"] as SubViewport).render_target_update_mode == SubViewport.UPDATE_DISABLED and (m.views[1]["vp"] as SubViewport).render_target_update_mode == SubViewport.UPDATE_ALWAYS
		and not m.last[0]["visible"] and m.last[1]["visible"] and _proj_same(ov0, Projection(Vector4(), Vector4(), Vector4(), Vector4())) and m.visible_now, {"last0": m.last[0].has("override")})
	# the glass shows a neutral fill for the eye that does not render, never its stale texture
	_check("mirror: a dead eye's live uniform is 0 (the glass shows the dark fill, not its stale texture), the live eye's is 1",
		tl.get_shader_parameter("live_left") == 0.0 and tl.get_shader_parameter("live_right") == 1.0, {"left": tl.get_shader_parameter("live_left"), "right": tl.get_shader_parameter("live_right")})
	# where the mirror updates: the located-views signal where the renderer has none of its own thread, else frame_pre_draw
	var MP = m.get_script()
	_check("mirror: update point: signal when the engine has it and no render thread; frame_pre_draw without the signal, with a render thread (desktop keeps drawing)",
		MP.update_point(true, false, m.fault) == &"frame_views_located" and MP.update_point(false, false, m.fault) == &"frame_pre_draw" and MP.update_point(true, true, m.fault) == &"frame_pre_draw" and MP.update_point(false, true, m.fault) == &"frame_pre_draw", {})
	# the eye on the glass plane, almost on it, and a normal distance
	var gp: Vector3 = m.global_position
	var gn: Vector3 = m.plane_normal()
	var seen := []
	var sane := true
	for d in [0.0, 0.01, 0.5]:
		var ex := Transform3D(Basis.looking_at(-gn, Vector3.UP), gp + gn * d)
		m.apply_eyes([{"transform": ex, "projection": pr, "size": Vector2i(640, 720)}])
		var ov := cam0.get("override_projection") as Projection
		var zero := _proj_same(ov, Projection(Vector4(), Vector4(), Vector4(), Vector4()))
		sane = sane and (zero or (is_finite(ov.determinant()) and absf(ov.determinant()) > 1e-12))
		seen.append(m.last[0]["visible"])
	_check("mirror: an eye on the glass plane or within 2 cm of it renders nothing; at 0.5 m it renders; no singular projection reaches the engine",
		seen == [false, false, true] and sane, {"seen": seen, "sane": sane})
	# the clip plane is the glass, 4 mm into the room: a point 2 mm out is clipped, 1 cm out is kept, 1 cm behind is clipped
	var ex2 := Transform3D(Basis.looking_at(-gn, Vector3.UP), gp + gn * 1.5)
	m.apply_eyes([{"transform": ex2, "projection": pr, "size": Vector2i(640, 720)}])
	var inv2: Transform3D = (m.last[0]["transform"] as Transform3D).affine_inverse()
	var ov2: Projection = m.last[0]["override"]
	var zs := []
	for d in [0.002, 0.01, -0.01]:
		zs.append(_ndc_z(ov2, inv2, gp + gn * d))
	_check("mirror: the clip plane sits 4 mm into the room: 2 mm out is clipped, 1 cm out is kept, 1 cm behind is clipped",
		zs[0] < -1.0 and zs[1] > -1.0 and zs[2] < -1.0, {"z": zs})
	# a hidden mirror renders nothing
	m.visible = false
	m.apply_eyes([{"transform": ex2, "projection": pr, "size": Vector2i(640, 720)}])
	var hidden_ok: bool = (m.views[0]["vp"] as SubViewport).render_target_update_mode == SubViewport.UPDATE_DISABLED and not m.visible_now
	m.visible = true
	m.apply_eyes([{"transform": ex2, "projection": pr, "size": Vector2i(640, 720)}])
	_check("mirror: a hidden mirror (or one in a hidden branch) renders nothing, and renders again when shown", hidden_ok and (m.views[0]["vp"] as SubViewport).render_target_update_mode == SubViewport.UPDATE_ALWAYS, {})
	# the layer policy: avatars and the room; never the first-person body, the menu, keyboard, lasers, dots, HUD or status text
	var ui_files_ok := true
	for f in ["res://ui/vr_menu.gd", "res://ui/vr_keyboard.gd", "res://ui/mute_hud.gd", "res://room/room_view.gd"]:
		ui_files_ok = ui_files_ok and FileAccess.get_file_as_string(f).contains("Body.NO_MIRROR")
	_check("mirror: the layer policy: the mirror draws neither the first-person body nor the overlay layer (menu, keyboard, lasers, dots, HUD, status text), the player's camera draws the overlay layer, and those nodes are on it",
		(cam0.cull_mask & (Body.LOCAL_FIRST | Body.NO_MIRROR)) == 0 and (rig.camera.cull_mask & Body.NO_MIRROR) != 0 and (Body.NO_MIRROR & (Body.LOCAL_FIRST | Body.LOCAL_THIRD | Body.REMOTE | FitDebug.FIT_MIRROR | 1)) == 0 and ui_files_ok, {"mask": cam0.cull_mask})
	fit.set_mirror(false)
	await _frames(2)
	_check("mirror: off again: no views, no cameras, no viewports, nothing hooked to the frame",
		m.views.is_empty() and not m.is_active() and m.find_children("*", "Camera3D", true, false).is_empty() and m.find_children("*", "SubViewport", true, false).is_empty() and m.quad == null
		and not m.updates_connected() and not fit.info()["mirror"], {})
	# the player walked away and turned: switching it on again puts it in front of them where they are now
	origin.transform = Transform3D(Basis(Vector3.UP, deg_to_rad(-70.0)), Vector3(2.0, 0.0, 1.0))
	await _frames(5)
	head = rig.camera.global_transform
	fwd = -head.basis.z
	fwd.y = 0.0
	fwd = fwd.normalized()
	fit.set_mirror(true)
	await _frames(2)
	_check("mirror: on again, it is placed in front of the player where they now stand", fit.mirror_root.global_position.distance_to(Vector3(head.origin.x, 0, head.origin.z) + fwd * 1.5 * ms + Vector3(0, 1.0 * ms, 0)) < 0.001, {})
	fit.set_mirror(false)
	origin.transform = origin_tf
	await _frames(5)


## The reflection maths, with no renderer: for an eye (asymmetric frustum, off-axis) and a tilted glass, the override
## projection through the reflected camera lands every point where the eye's own projection of the reflected point
## lands, flipped in x; the near plane is the glass.
func _proj_same(a: Projection, b: Projection) -> bool:
	return a.x.is_equal_approx(b.x) and a.y.is_equal_approx(b.y) and a.z.is_equal_approx(b.z) and a.w.is_equal_approx(b.w)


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


## World scale k != 1 (an avatar bigger or smaller than 1.6 m): the runtime hands the mirror eye poses already scaled by k, so the eye
## separation is in world units and the reflected pair keeps it exactly (a rigid reflection); the glass is a plain node, not under the
## XROrigin3D's tracked space, so k never scales its size; the 2 cm clearance and the 4 mm plane offset are world metres, as the glass is.
func _mirror_world_scale(m) -> void:
	var MP := preload("res://avatar/mirror_planar.gd")
	var k0: float = origin.world_scale
	var pr := Projection.create_frustum(-0.052, 0.041, -0.047, 0.058, 0.05, 200.0)
	var p := Vector3(0.0, 1.0, -1.5)
	var n := Vector3(0, 0, 1)
	var worst := 0.0
	var scale_dev := 0.0
	for k in [0.5, 1.0, 2.5]:
		origin.world_scale = k
		var base := Vector3(0.0, 1.6 * k, 0.0)
		var eye0 := Transform3D(Basis.IDENTITY, base + Vector3(-0.032 * k, 0, 0))
		var eye1 := Transform3D(Basis.IDENTITY, base + Vector3(0.032 * k, 0, 0))
		var r0: Dictionary = MP.reflected_view(eye0, pr, p, n, 1.0)
		var r1: Dictionary = MP.reflected_view(eye1, pr, p, n, 1.0)
		worst = maxf(worst, absf(((r0["transform"] as Transform3D).origin - (r1["transform"] as Transform3D).origin).length() - 0.064 * k))
		scale_dev = maxf(scale_dev, (m.global_transform.basis.get_scale() - Vector3.ONE).length())
	origin.world_scale = k0
	_check("mirror: at world scale 0.5, 1 and 2.5 the reflected eye pair keeps the eye separation (error %.1e m) and the glass node keeps scale 1 (deviation %.1e)" % [worst, scale_dev], worst < 1e-5 and scale_dev < 1e-5, {"worst": worst, "scale": scale_dev})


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
	fit.set_source("default")
	await _frames(3)
	var n0 := origin.get_child_count()
	_check("lazy: the old mapping needs no pose node at all", fit._pose_nodes.is_empty(), {})
	fit.set_source("grip")
	_check("lazy: choosing Grip builds its two nodes (one per hand), nothing else", fit._pose_nodes.size() == 2 and origin.get_child_count() == n0 + 2, {"n": origin.get_child_count() - n0})
	fit.set_source("aim")
	await _frames(3)
	_check("lazy: switching to Aim builds Aim's two and frees Grip's, so still two", fit._pose_nodes["left"].size() == 1 and fit._pose_nodes["left"].has("aim") and origin.get_child_count() == n0 + 2, {"n": origin.get_child_count() - n0})
	fit.set_overlay(true)
	await _frames(3)
	_check("lazy: the triads need all three poses per hand: six nodes", fit._pose_nodes["left"].size() == 3 and origin.get_child_count() == n0 + 6, {"n": origin.get_child_count() - n0})
	fit.set_overlay(false)
	await _frames(3)
	_check("lazy: the triads off frees the other two again", fit._pose_nodes["left"].size() == 1 and fit._pose_nodes["left"].has("aim") and origin.get_child_count() == n0 + 2, {"n": origin.get_child_count() - n0})
	fit.set_source("default")
	await _frames(3)
	_check("lazy: back on the old mapping with the triads off, none are left", fit._pose_nodes.is_empty() and origin.get_child_count() == n0, {"n": origin.get_child_count() - n0})
	fit.set_overlay(true)
	_check("lazy: the triads alone build them", fit._pose_nodes.size() == 2 and fit._pose_nodes["left"].size() == 3, {})
	fit.set_overlay(false)
	await _frames(3)
	_check("lazy: and off frees them", fit._pose_nodes.is_empty() and origin.get_child_count() == n0, {})
	fit.set_source(WristFit.DEFAULT_SOURCE)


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
