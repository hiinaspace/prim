extends SceneTree
## Per-bone dump of the body Prim solves from a recorded head-and-hands input, for the Basis comparison
## (tools/basis_diff/basis_diff.py joins this with the matching dump from the other framework).
##
##   godot --headless --fixed-fps 60 --path client -s res://avatar/basis_diff_dump.gd -- --poses poses.json --out prim.json
##
## poses.json (tools/basis_diff/poses.json): users and, per user, poses in the OpenXR/Godot frame (y up, -z forward):
## the eye pose and one palm pose per hand. The palm pose goes where a controller's pose goes (Body.wrist_of: the
## "palm" wrist source of the Fit page), the head pose is the camera. The avatar is the one PRIM_AVATAR names, else
## the bundled sample. Per user a fresh LocalBody is built and fitted from that user's first pose (the first pose
## of a user must be the standing T-pose), the way the client fits once from the first head height.
##
## Output: scale values (model_scale, fit_ref, eye offset, eye height), the rest pose of every humanoid bone, and per
## pose the hand targets and every humanoid bone's world position and rotation. Numbers and bone names only.

const LocalBody := preload("res://avatar/local_body.gd")
const Body := preload("res://avatar/body.gd")
const Wire := preload("res://avatar/body_wire.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")

class Rig extends Node3D:
	var camera: Camera3D
	var xr_active := true
	var hand_nodes := {}

var args := {}
var rig: Rig
var lb


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i + 1 < a.size():
		args[a[i].substr(2)] = a[i + 1]
		i += 2
	_run.call_deferred()


func _frames(n: int) -> void:
	for _i in n:
		await physics_frame
		await process_frame


static func _v(p: Vector3) -> Array:
	return [p.x, p.y, p.z]


static func _q(t: Transform3D) -> Array:
	var q := t.basis.orthonormalized().get_rotation_quaternion()
	return [q.x, q.y, q.z, q.w]


static func _tf(arr_p: Array, arr_q: Array) -> Transform3D:
	var q := Quaternion(arr_q[0], arr_q[1], arr_q[2], arr_q[3]).normalized()
	return Transform3D(Basis(q), Vector3(arr_p[0], arr_p[1], arr_p[2]))


func _bones() -> Dictionary:
	var out := {}
	for n in Wire.BONES:
		if lb.body.bone_idx[Wire.BONES.find(n)] < 0:
			continue
		var t: Transform3D = lb.body.bone_global(n)
		out[n] = {"p": _v(t.origin), "q": _q(t)}
	return out


func _rest_bones() -> Dictionary:
	var out := {}
	var b = lb.body
	for n in Wire.BONES:
		var i: int = b.bone_idx[Wire.BONES.find(n)]
		if i < 0:
			continue
		var t: Transform3D = b.skeleton.global_transform * b.skeleton.get_bone_global_rest(i)
		out[n] = {"p": _v(t.origin), "q": _q(t)}
	return out


func _new_body() -> void:
	if lb != null:
		lb.queue_free()
		await process_frame
	lb = LocalBody.new()
	root.add_child(lb)
	lb.setup(rig, null, null, func(): return false)
	lb.script_override = {}


func _run() -> void:
	if not args.has("poses") or not args.has("out"):
		print("basis-diff: need --poses FILE and --out FILE")
		quit(2)
		return
	var input: Dictionary = JSON.parse_string(FileAccess.get_file_as_string(args["poses"]))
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
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~(1 << 18)
	cam.position = Vector3(0, 1.6, 0)
	rig.add_child(cam)
	rig.camera = cam
	var result := {"avatar": "", "scenarios": []}
	var flags_all: int = int(PrimPose.FLAG_VR) | int(PrimPose.FLAG_LEFT) | int(PrimPose.FLAG_RIGHT)
	for user in input["users"]:
		await _new_body()
		var body = lb.body
		if body == null:
			print("basis-diff: no body: ", preload("res://avatar/alicia_loader.gd").last_error)
			quit(1)
			return
		var sc := {"user": user["name"], "poses": []}
		var first := true
		var first_head_p: Array = []
		var first_head_q: Array = []
		for p in input["poses"]:
			if p["user"] != user["name"]:
				continue
			var head := _tf(p["head_p"], p["head_q"])
			if first:
				first_head_p = p["head_p"]
				first_head_q = p["head_q"]
				cam.global_transform = head
			lb.script_override = {"head": head, "left": _tf(p["left_p"], p["left_q"]), "right": _tf(p["right_p"], p["right_q"]),
				"flags": flags_all, "curls": PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])}
			cam.global_transform = head
			await _frames(90)
			if first:
				sc["scale"] = {"model_scale": body.model_scale, "fit_ref": body.fit_ref, "eye_height": body.eye_height,
					"view_offset": _v(body.view_offset), "hips_rest_y": body.hips_rest.y,
					"user_eye_height": head.origin.y, "wrist_offset_along_palm_y_m": 0.06}
				sc["rest"] = _rest_bones() # the fitted model's rest pose (scale applied), body at the first pose's head x and z
				first = false
			var tl: Transform3D = body.hand_targets[0].global_transform
			var tr: Transform3D = body.hand_targets[1].global_transform
			var ht: Transform3D = body.head_target.global_transform
			sc["poses"].append({"name": p["name"], "targets": {"head": _v(ht.origin), "left_hand": _v(tl.origin), "right_hand": _v(tr.origin),
				"left_hand_rot": _q(tl), "right_hand_rot": _q(tr)}, "bones": _bones()})
		# identity pose: devices placed exactly where this model's own rest T-pose puts its eye and hands, so a faithful
		# solve reproduces the rest pose (the harness check; its error is the solver's, not the input's)
		var rest: Dictionary = sc["rest"]
		var head_id := _tf(first_head_p, first_head_q)
		var grips := []
		for side in [["LeftHand", true, 1.0], ["RightHand", false, -1.0]]:
			var rt := _tf(rest[side[0]]["p"], rest[side[0]]["q"])
			var perm := Basis(Vector3.BACK * side[2], Vector3.DOWN, Vector3.RIGHT * side[2])
			var gb := rt.basis * perm.inverse()
			grips.append(Transform3D(gb, rt.origin - gb.y * 0.06))
		lb.script_override = {"head": head_id, "left": grips[0], "right": grips[1], "flags": flags_all,
			"curls": PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])}
		cam.global_transform = head_id
		await _frames(90)
		var itl: Transform3D = body.hand_targets[0].global_transform
		var itr: Transform3D = body.hand_targets[1].global_transform
		sc["poses"].append({"name": "identity", "targets": {"head": _v(body.head_target.global_transform.origin), "left_hand": _v(itl.origin), "right_hand": _v(itr.origin),
			"left_hand_rot": _q(itl), "right_hand_rot": _q(itr)}, "bones": _bones()})
		result["scenarios"].append(sc)
	result["avatar"] = "sample" if not LocalAvatar.choice()["ok"] else "local"
	var f := FileAccess.open(args["out"], FileAccess.WRITE)
	f.store_string(JSON.stringify(result))
	f.close()
	print("basis-diff: wrote ", args["out"])
	quit(0)
