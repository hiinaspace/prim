extends SceneTree
## Hand probe: no headset, no window, no daemon. The rig fit_test.gd builds (an XROrigin3D with a head camera and two
## XRController3D hand nodes, controllers scripted through XRControllerTrackers in the XRServer, the way a runtime
## delivers poses and buttons), the real LocalBody solving the bundled avatar, FitDebug and its hand-data view on top.
##
##   godot --headless --fixed-fps 60 --path client -s res://avatar/hand_test.gd -- --hand-report FILE   (tools/test-hand.py)
##
##   thumb   the capsense path: the controller's ax_touch input on (a thumb resting on a face button, what the Steam Frame
##           reports when the thumb touches the stick or A) and off. Measured on the drawn bones: each thumb bone's rotation
##           from rest split into swing and twist about the bone's own length (its rest direction to the next joint).
##           A curl is a bend: the twist must stay under 10 degrees per bone and under 30 for the distal bone against the hand
##           (a nail facing the palm is 90 or more). The tip must move toward the index base, and
##           its bend must be at least 30 degrees in total, so a thumb that does nothing fails too.
##           Fault PRIM_FAULT=thumb-twist: the old thumb (a bend about its own Y), which must fail.
##   arm     a forearm roll sweep, palm down to palm up and a little past both, hands held forward at chest height: per
##           step the twist of the hand relative to the forearm about the forearm, the forearm's relative to the upper arm,
##           and the wrist's bend (swing). Reported for the diagnosis (hand_test numbers in the report's "arm"); checked:
##           finite, the hand on its target, and no step that jumps the wrist twist by more than 40 degrees.
##   view    the hand-data view (avatar/hand_view.gd): off by default and nothing built; on, it draws a triad at every joint
##           a scripted XRHandTracker reports (in the origin's frame, times the world scale) and one on every avatar hand
##           and finger bone, labels each hand with the data source and the controller's touch inputs; both sticks held
##           down together toggle it; off hides it again. Fault PRIM_FAULT=handview-stale: the joints are not updated.

const LocalBody := preload("res://avatar/local_body.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Body := preload("res://avatar/body.gd")
const FitDebug := preload("res://avatar/fit_debug.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const Motion := preload("res://avatar/motion.gd")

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
var grips := {} # side -> origin-local grip Transform3D
var inputs := {"left": {}, "right": {}} # side -> input name -> value, published every frame
var origin_tf := Transform3D(Basis(Vector3.UP, deg_to_rad(30.0)), Vector3(0.5, 0.0, -1.0))
const HEAD := Vector3(0, 1.6, 0)


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("hand-test: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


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
	for side in trackers:
		var t: XRControllerTracker = trackers[side]
		var g: Transform3D = grips[side]
		var palm := g * Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-90.0)), Vector3.ZERO)
		var aim := palm * Transform3D(Basis.IDENTITY, Vector3(0, 0, -0.07))
		for p in [["grip", g], ["palm", palm], ["aim", aim], ["default", aim]]:
			t.set_pose(StringName(p[0]), p[1], Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)
		for k in inputs[side]:
			t.set_input(StringName(k), inputs[side][k])


func _tracker(side: String) -> void:
	var t := XRControllerTracker.new()
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	t.profile = "/interaction_profiles/oculus/touch_controller"
	XRServer.add_tracker(t)
	trackers[side] = t
	var c := XRController3D.new()
	c.tracker = t.name
	origin.add_child(c)
	rig.hand_nodes[side] = c
	for k in ["trigger", "grip"]:
		inputs[side][k] = 0.0
	for k in ["ax_touch", "by_touch", "primary_touch", "trigger_touch", "primary_click"]:
		inputs[side][k] = false


## A flat hand (fingers -Z, palm -Y at identity) in the world, as the grip the controller would report, origin-local.
func _hold(side: String, flat: Transform3D) -> void:
	grips[side] = origin_tf.affine_inverse() * Transform3D(Motion.grip_of_flat(flat.basis, side == "left"), flat.origin)


func _run() -> void:
	var report := {}
	if not TestHook.native_debug():
		print("hand-test: not a debug build; refusing")
		quit(2)
		return
	report["fault"] = OS.get_environment("PRIM_FAULT")
	if OS.get_environment("PRIM_AVATAR") != "":
		print("hand-test: PRIM_AVATAR is set; refusing to run with anything but the bundled avatar")
		quit(2)
		return
	LocalAvatar.reset()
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
	cam.position = HEAD
	origin.add_child(cam)
	rig.camera = cam
	_tracker("left")
	_tracker("right")
	_forward_hands(0.0)
	lb = LocalBody.new()
	root.add_child(lb)
	lb.setup(rig, null, null, func(): return false)
	fit = FitDebug.new()
	root.add_child(fit)
	fit.override_path = ProjectSettings.globalize_path("user://hand-test-override.cfg")
	fit.wrist_path = ProjectSettings.globalize_path("user://hand-test-wrist.json")
	DirAccess.remove_absolute(fit.wrist_path)
	fit.setup(rig, lb)
	fit.wrist.height_cm = lb.avatar_eye_height() * 100.0
	fit.wrist.height_set = true
	cam.position.y = lb.avatar_eye_height()
	await _frames(60)
	_check("the local body is wearing the avatar and posed", lb.body != null and lb.body.ready_pose, {})
	if lb.body == null:
		_finish(report)
		return
	if args.has("arm-params"): # exploration (not a gate): set these arm limb properties, run only the sweep
		var pr: Dictionary = JSON.parse_string(str(args["arm-params"]))
		for i in [0, 2]: # limbs are added arm, leg, arm, leg
			for key in pr:
				var v = pr[key]
				if v is Array and (v as Array).size() == 3:
					v = Vector3(v[0], v[1], v[2])
				elif str(key).ends_with("_offset") or str(key) == "twist_overflow":
					v = deg_to_rad(float(v))
				lb.body.limbs[i].set(key, v)
		report["arm_params"] = pr
		report["arm"] = await _arm_sweep()
		_finish(report)
		return
	report["thumb"] = await _thumb_checks()
	report["arm"] = await _arm_sweep()
	report["view"] = await _view_checks()
	_finish(report)


## Hands held forward at chest height, palms down, then rolled by `roll` degrees about the forearm (positive: palm up,
## thumbs turning outward), in the origin's frame.
func _forward_hands(roll: float) -> void:
	var eye: float = lb.avatar_eye_height() if lb != null and lb.body != null else 1.6
	for side in ["left", "right"]:
		var sx := -1.0 if side == "left" else 1.0
		var p := Vector3(0.18 * sx * eye / 1.6, eye * 0.78, -0.38 * eye / 1.6)
		# palm up for either hand is the thumb turning up and then outward: about +Z for the left hand (fingers -Z, thumb
		# +X), about -Z for the right (thumb -X)
		var b := Basis(Vector3.BACK, deg_to_rad(roll) * (1.0 if side == "left" else -1.0))
		_hold(side, origin_tf * Transform3D(b, p))


# ---- skeleton-space measurements, all from the drawn bones ----------------------------------------

func _g(n: String) -> Transform3D:
	return lb.body._gpose(lb.body._bone(n))


func _rest_g(n: String) -> Transform3D:
	var sk: Skeleton3D = lb.body.skeleton
	return sk.get_bone_global_rest(sk.find_bone(n))


## The rotation that takes bone `n` from its rest to now, in skeleton space.
func _delta(n: String) -> Quaternion:
	return (_g(n).basis.orthonormalized() * _rest_g(n).basis.orthonormalized().inverse()).get_rotation_quaternion()


## The signed twist angle (degrees) of `q` about unit axis `a` (swing-twist split, q = swing * twist).
static func _twist_deg(q: Quaternion, a: Vector3) -> float:
	var p := Vector3(q.x, q.y, q.z).dot(a)
	var ang := 2.0 * atan2(p, q.w)
	ang = wrapf(ang, -PI, PI)
	return rad_to_deg(ang)


static func _swing_deg(q: Quaternion, a: Vector3) -> float:
	var p := Vector3(q.x, q.y, q.z).dot(a)
	var tw := Quaternion(a.x * p, a.y * p, a.z * p, q.w)
	if tw.length_squared() < 1e-12:
		return 180.0
	tw = tw.normalized()
	return rad_to_deg((q * tw.inverse()).get_angle())


## The rest direction of bone `n` along its length, skeleton space: to its child joint, or (the last bone of a chain)
## the direction its parent segment had.
func _len_dir(n: String, child: String, parent: String) -> Vector3:
	var o := _rest_g(n).origin
	if child != "" and lb.body.skeleton.find_bone(child) >= 0:
		return (_rest_g(child).origin - o).normalized()
	var sk: Skeleton3D = lb.body.skeleton
	var b := sk.find_bone(n)
	for c in sk.get_bone_children(b):
		var d := sk.get_bone_global_rest(c).origin - o
		if d.length() > 1e-5:
			return d.normalized()
	return (o - _rest_g(parent).origin).normalized()


func _thumb_state(side: String) -> Dictionary:
	var s := side.capitalize()
	var chain := ["Hand", "ThumbMetacarpal", "ThumbProximal", "ThumbDistal"]
	var out := {"bones": {}}
	var total_bend := 0.0
	var worst := 0.0
	for i in range(1, 4):
		var n: String = s + chain[i]
		var child: String = (s + chain[i + 1]) if i < 3 else ""
		var a := _len_dir(n, child, s + chain[i - 1])
		# the bone's rotation relative to its parent's, in rest-aligned skeleton space: what this joint did itself
		var rel := (_delta(s + chain[i - 1]).inverse() * _delta(n)).normalized()
		var tw := _twist_deg(rel, a)
		var sw := _swing_deg(rel, a)
		out["bones"][chain[i]] = {"twist_deg": snappedf(tw, 0.1), "swing_deg": snappedf(sw, 0.1)}
		worst = maxf(worst, absf(tw))
		total_bend += sw
	out["worst_twist_deg"] = worst
	out["total_bend_deg"] = total_bend
	# the tip: the distal joint plus the distal bone's own length (as the proximal's, scaled) along its drawn direction
	var dg := _g(s + "ThumbDistal")
	var pg := _g(s + "ThumbProximal")
	var tip := dg.origin + (dg.origin - pg.origin) * 0.8
	out["tip_to_index_base"] = tip.distance_to(_g(s + "IndexProximal").origin)
	# the nail: how far the distal bone's frame turned about its own length relative to the hand (the sum a thumbnail shows)
	var a_d := _len_dir(s + "ThumbDistal", "", s + "ThumbProximal")
	out["nail_twist_vs_hand_deg"] = _twist_deg((_delta(s + "Hand").inverse() * _delta(s + "ThumbDistal")).normalized(), a_d)
	return out


func _thumb_checks() -> Dictionary:
	var res := {}
	for touch in [false, true]:
		for side in ["left", "right"]:
			inputs[side]["ax_touch"] = touch
		await _frames(20)
		for side in ["left", "right"]:
			res["%s@%s" % [side, "touch" if touch else "open"]] = _thumb_state(side)
	for side in ["left", "right"]:
		var o: Dictionary = res[side + "@open"]
		var t: Dictionary = res[side + "@touch"]
		_check("thumb: %s thumb at rest has no twist (each bone under 2 deg)" % side, o["worst_twist_deg"] < 2.0, o)
		_check("thumb: %s thumb on a button bends without twisting about its own length (each bone under 10 deg)" % side, t["worst_twist_deg"] < 10.0, t["bones"])
		# bends about axes that are not parallel turn the distal bone a little about its length (a real thumb's nail turns
		# too as it opposes); a nail facing the palm is 90 degrees or more
		_check("thumb: %s thumbnail does not turn toward the palm (distal vs hand twist under 30 deg)" % side, absf(t["nail_twist_vs_hand_deg"]) < 30.0, {"deg": t["nail_twist_vs_hand_deg"]})
		_check("thumb: %s thumb on a button bends 30 deg or more in total" % side, t["total_bend_deg"] - o["total_bend_deg"] >= 30.0, {"open": o["total_bend_deg"], "touch": t["total_bend_deg"]})
		_check("thumb: %s thumb tip moves toward the index base (>= 10%%)" % side, t["tip_to_index_base"] <= o["tip_to_index_base"] * 0.9, {"open": o["tip_to_index_base"], "touch": t["tip_to_index_base"]})
	for side in ["left", "right"]:
		inputs[side]["ax_touch"] = false
	await _frames(10)
	return res


func _arm_sweep() -> Dictionary:
	var rows := []
	var prev := {}
	var jump := {"left": 0.0, "right": 0.0}
	var finite := true
	var reach := 0.0
	for roll in range(-30, 211, 15):
		_forward_hands(float(roll))
		await _frames(12)
		var row := {"roll": roll}
		for side in ["left", "right"]:
			var s: String = str(side).capitalize()
			var a := (_rest_g(s + "Hand").origin - _rest_g(s + "LowerArm").origin).normalized() # the forearm, rest
			var a_up := (_rest_g(s + "LowerArm").origin - _rest_g(s + "UpperArm").origin).normalized()
			var wrist := (_delta(s + "LowerArm").inverse() * _delta(s + "Hand")).normalized()
			var fore := (_delta(s + "UpperArm").inverse() * _delta(s + "LowerArm")).normalized()
			var upper := (_delta(s + "Shoulder").inverse() * _delta(s + "UpperArm")).normalized() if lb.body.skeleton.find_bone(s + "Shoulder") >= 0 else _delta(s + "UpperArm")
			var r := {"wrist_twist": snappedf(_twist_deg(wrist, a), 0.1), "wrist_bend": snappedf(_swing_deg(wrist, a), 0.1),
				"forearm_twist": snappedf(_twist_deg(fore, a), 0.1), "upper_twist": snappedf(_twist_deg(upper, a_up), 0.1),
				"elbow_bend": snappedf(_swing_deg(fore, a), 0.1)}
			var tgt: Transform3D = lb.body.hand_targets[0 if side == "left" else 1].global_transform
			var hb: Transform3D = lb.body.bone_global(s + "Hand")
			r["hand_err_cm"] = snappedf(hb.origin.distance_to(tgt.origin) * 100.0, 0.1)
			r["overflow"] = int(lb.body.limbs[0 if side == "left" else 2].overflow_state)
			reach = maxf(reach, r["hand_err_cm"])
			for k in r:
				finite = finite and is_finite(float(r[k]))
			if prev.has(side):
				jump[side] = maxf(jump[side], absf(wrapf(r["wrist_twist"] - prev[side], -180.0, 180.0)))
			prev[side] = r["wrist_twist"]
			row[side] = r
		rows.append(row)
		print("hand-test: arm roll %4d  L wrist tw %6.1f bend %5.1f fore tw %6.1f up tw %6.1f ov %d | R wrist tw %6.1f bend %5.1f fore tw %6.1f up tw %6.1f ov %d" % [roll,
			row["left"]["wrist_twist"], row["left"]["wrist_bend"], row["left"]["forearm_twist"], row["left"]["upper_twist"], row["left"]["overflow"],
			row["right"]["wrist_twist"], row["right"]["wrist_bend"], row["right"]["forearm_twist"], row["right"]["upper_twist"], row["right"]["overflow"]])
	_check("arm: every measurement finite over the roll sweep", finite, {})
	_check("arm: the hands stay on their targets over the sweep (within 5 cm)", reach <= 5.0, {"worst_cm": reach})
	for side in ["left", "right"]:
		_check("arm: %s wrist twist never jumps more than 40 deg between 15 deg roll steps" % side, jump[side] <= 40.0, {"worst": jump[side]})
	# trial gates (claude/arm-twist-try): the wrist stays nearly straight at every roll, and with the palm down (the T pose's own
	# forearm roll) the hand is not twisted against the forearm
	var worst_bend := 0.0
	for row in rows:
		for side in ["left", "right"]:
			worst_bend = maxf(worst_bend, float(row[side]["wrist_bend"]))
	_check("arm: the wrist bends under 15 deg at every roll of the sweep", worst_bend < 15.0, {"worst": worst_bend})
	for row in rows:
		if int(row["roll"]) == 0:
			for side in ["left", "right"]:
				_check("arm: %s hand twisted under 15 deg against the forearm with the palm down" % side, absf(float(row[side]["wrist_twist"])) < 15.0, row[side])
	_forward_hands(0.0)
	await _frames(10)
	return {"rows": rows, "jump": jump}


# ---- the hand-data view ------------------------------------------------------------------------

## An XRHandTracker with all 26 joints at a fixed made-up hand: each joint `j` at the left (right) grip plus j cm up,
## turned j*7 degrees about Y, so a stale or misplaced marker shows.
func _scripted_hand(side: String, src: int) -> XRHandTracker:
	var t := XRHandTracker.new()
	t.name = StringName("/user/hand_tracker/" + side)
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	t.hand_tracking_source = src
	t.has_tracking_data = true
	_move_hand(t, side, 0.0)
	XRServer.add_tracker(t)
	return t


func _joint_tf(side: String, j: int, shift: float) -> Transform3D:
	var g: Transform3D = grips[side]
	return Transform3D(Basis(Vector3.UP, deg_to_rad(j * 7.0 + shift)), g.origin + Vector3(shift * 0.001, j * 0.01, 0.0))


func _move_hand(t: XRHandTracker, side: String, shift: float) -> void:
	for j in XRHandTracker.HAND_JOINT_MAX:
		t.set_hand_joint_flags(j, XRHandTracker.HAND_JOINT_FLAG_POSITION_VALID | XRHandTracker.HAND_JOINT_FLAG_ORIENTATION_VALID)
		t.set_hand_joint_transform(j, _joint_tf(side, j, shift))


func _view_checks() -> Dictionary:
	var hv = fit.hand_view
	_check("view: off by default and nothing built", hv != null and not hv.on and hv.get_child_count() == 0 and not fit.info()["hand_view"], {})
	var l := _scripted_hand("left", XRHandTracker.HAND_TRACKING_SOURCE_CONTROLLER)
	var r := XRHandTracker.new()
	r.name = &"/user/hand_tracker/right"
	r.hand = XRPositionalTracker.TRACKER_HAND_RIGHT
	r.hand_tracking_source = XRHandTracker.HAND_TRACKING_SOURCE_NOT_TRACKED
	XRServer.add_tracker(r)
	fit.set_hand_view(true)
	inputs["left"]["ax_touch"] = true
	inputs["left"]["primary_touch"] = true
	await _frames(5)
	var res := {}
	var ws := XRServer.world_scale
	var worst := 0.0
	var worst_rot := 0.0
	var shown := 0
	for j in XRHandTracker.HAND_JOINT_MAX:
		var m: Node3D = hv.joint_marker("left", j)
		if m == null or not m.is_visible_in_tree():
			continue
		shown += 1
		var want := origin.global_transform * Transform3D(_joint_tf("left", j, 0.0).basis, _joint_tf("left", j, 0.0).origin * ws)
		worst = maxf(worst, m.global_position.distance_to(want.origin))
		worst_rot = maxf(worst_rot, rad_to_deg((m.global_transform.basis.orthonormalized().inverse() * want.basis.orthonormalized()).get_rotation_quaternion().get_angle()))
	res["left_shown"] = shown
	_check("view: on, a triad at each of the 26 joints the left tracker reports, where it reports them", shown == 26 and worst < 0.001 and worst_rot < 0.5, {"shown": shown, "worst_m": worst, "worst_deg": worst_rot})
	var rs := 0
	for j in XRHandTracker.HAND_JOINT_MAX:
		var m: Node3D = hv.joint_marker("right", j)
		if m != null and m.is_visible_in_tree():
			rs += 1
	_check("view: a hand with no data draws no joints", rs == 0, {"shown": rs})
	_move_hand(l, "left", 30.0)
	await _frames(3)
	var m5: Node3D = hv.joint_marker("left", 5)
	var want5 := origin.global_transform * Transform3D(_joint_tf("left", 5, 30.0).basis, _joint_tf("left", 5, 30.0).origin * ws)
	_check("view: the joints follow the tracker every frame", m5 != null and m5.global_position.distance_to(want5.origin) < 0.001, {"d": m5.global_position.distance_to(want5.origin) if m5 != null else -1.0})
	var bones_ok := true
	var bw := 0.0
	var nb := 0
	for side in ["left", "right"]:
		for bn in hv.BONES:
			var bm: Node3D = hv.bone_marker(side, bn)
			if bm == null:
				bones_ok = false
				continue
			nb += 1
			bw = maxf(bw, bm.global_position.distance_to(lb.body.bone_global(side.capitalize() + bn).origin))
	_check("view: a triad on every avatar hand and finger bone, on the bone", bones_ok and nb == 2 * hv.BONES.size() and bw < 0.001, {"n": nb, "worst": bw})
	var lt: String = hv.label_text("left")
	var rtx: String = hv.label_text("right")
	res["left_label"] = lt
	res["right_label"] = rtx
	var touch_line := ""
	for ln in lt.split("\n"):
		if ln.begins_with("touch:"):
			touch_line = ln.get_slice("grip", 0)
	_check("view: the left label says the data comes from the controller, 26 joints, and which touch sensors are on", lt.contains("controller") and lt.contains("26/26") and touch_line.contains("A/X") and touch_line.contains("stick") and not touch_line.contains("trigger") and not touch_line.contains("B/Y"), {"text": lt})
	_check("view: the right label says not tracked", rtx.contains("not tracked"), {"text": rtx})
	var inf: Dictionary = fit.info()
	_check("view: the Fit page gets the switch and a line", inf["hand_view"] and str(inf["hand_view_text"]) != "", inf)
	var layers_ok := true
	for n in hv.find_children("*", "VisualInstance3D", true, false):
		layers_ok = layers_ok and (n as VisualInstance3D).layers == FitDebug.OVERLAY_LAYERS
	_check("view: drawn on the local layers only (the player's and the mirror's, not peers')", layers_ok, {})
	fit.set_hand_view(false)
	await _frames(2)
	_check("view: off again hides it", not hv.on and not hv.visible and not fit.info()["hand_view"], {})
	# both sticks clicked and held: on; again: off. One stick alone does nothing.
	inputs["left"]["primary_click"] = true
	await _frames(int(hv.COMBO_HOLD_S * 60.0) + 10)
	_check("view: one stick held does not toggle it", not hv.on, {})
	inputs["right"]["primary_click"] = true
	await _frames(int(hv.COMBO_HOLD_S * 60.0) + 10)
	var on_after := bool(hv.on)
	inputs["left"]["primary_click"] = false
	inputs["right"]["primary_click"] = false
	await _frames(5)
	_check("view: both sticks held down together toggle it on, once", on_after and hv.on, {})
	inputs["left"]["primary_click"] = true
	inputs["right"]["primary_click"] = true
	await _frames(int(hv.COMBO_HOLD_S * 60.0) + 10)
	inputs["left"]["primary_click"] = false
	inputs["right"]["primary_click"] = false
	await _frames(5)
	_check("view: and again off", not hv.on, {})
	inputs["left"]["ax_touch"] = false
	inputs["left"]["primary_touch"] = false
	XRServer.remove_tracker(l)
	XRServer.remove_tracker(r)
	return res


func _finish(report: Dictionary) -> void:
	var bad := checks.filter(func(c): return not c["pass"])
	report["checks"] = checks
	report["failures"] = bad.size()
	if args.has("hand-report"):
		var f := FileAccess.open(args["hand-report"], FileAccess.WRITE)
		if f != null:
			f.store_string(JSON.stringify(report, "  "))
			f.close()
	print("hand-test: %d checks, %d failed" % [checks.size(), bad.size()])
	quit(1 if bad.size() > 0 else 0)
