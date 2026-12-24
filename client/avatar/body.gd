extends Node3D
const TestHook := preload("res://avatar/test_hook.gd")
## One Alicia, in one of two ways of being posed:
##
##  IK        the sender's mode, and a receiver's fallback while no solved body is arriving: head and
##            two hand transforms (the same ones `member/<id>/pose` carries) drive RenIK (spine, two
##            arms, two legs with floor placement from the head's height), and ten finger curls
##            bend the fingers. `drive()` is the one entry point.
##  SNAPSHOT  a receiver's normal mode: the solved bones arrive in a datagram (body_wire.gd) and are
##            applied as they are, nothing is solved. Springs (VRMSecondary) run in both.
##
## Why RenIK (the one paragraph the round asked for): it is what the old client already ran on
## this exact model (project/addons/renik, MIT, Mainspring's port), it solves spine, both arms and
## both legs with foot placement against a floor collider from only a head and two hand targets,
## and it needs no engine rebuild. Godot 4.7's own IK modifiers (TwoBoneIK3D and friends) solve
## limbs but no spine, no foot stepping and no hip placement, so they would have left the part
## that makes a standing body look right to write. It runs on the sender only; receivers apply bones.
##
## Layers, as in the old client: the local copy is split into a first-person and a third-person
## variant (head-less / complete) on LOCAL_FIRST / LOCAL_THIRD; a remote copy is complete on REMOTE.

const Wire := preload("res://avatar/body_wire.gd")
const Guard := preload("res://avatar/avatar_guard.gd")
const Loader := preload("res://avatar/alicia_loader.gd")
const Spine := preload("res://addons/renik/renik_spine.gd")
const Limb := preload("res://addons/renik/renik_limb.gd")
const Placement := preload("res://addons/renik/renik_placement.gd")
const FitScale := preload("res://avatar/fit_scale.gd")

const LOCAL_FIRST := 1 << 17
const LOCAL_THIRD := 1 << 18
const REMOTE := 1 << 19
## Menus, the keyboard, lasers, dots, HUD and status text: drawn by the player's own cameras, never in a mirror.
const NO_MIRROR := 1 << 15
const CURL_GAIN := 1.2 # radians of bend per unit curl, each joint of a finger
## The thumb's per joint (metacarpal, proximal, distal): a thumb resting on a button (curl 0.7, local_body.gd) bends
## about 20, 36 and 29 degrees toward the index finger's middle joint.
const THUMB_GAIN := [0.5, 0.9, 0.7]
## Alicia's head-to-view offset (from the old client, Mainspring-style approximation), before scaling.
const VIEW_OFFSET := Vector3(0, 0.023, -0.015)
const FINGER_NAMES := ["Thumb", "Index", "Middle", "Ring", "Little"]
const FINGER_JOINTS := [["Metacarpal", "Proximal", "Distal"], ["Proximal", "Intermediate", "Distal"],
	["Proximal", "Intermediate", "Distal"], ["Proximal", "Intermediate", "Distal"], ["Proximal", "Intermediate", "Distal"]]

enum Mode { IK, SNAPSHOT }

class FingerMod extends SkeletonModifier3D:
	## Curl each finger: rest rotation, then a bend per joint. The fingers bend about the bone's own X axis (every
	## humanoid bone has the profile's rest orientation, rig_normalize.gd, godot-vrm's for Alicia: +Y along the bone, the
	## fingers bend about +X toward the palm, +Z).
	## The thumb bends about an axis worked out from the rig itself (`prepare`): perpendicular to each thumb bone's own
	## direction at rest, turning it toward the palm side of the index finger's middle joint, the way a thumb resting on a
	## face button flexes. A bend with no twist about the bone's length, whatever the rig's thumb geometry; Monado's
	## controller hand simulation bends its thumb without twist too. The thumb used to bend about its local Y, the
	## bone's own length: a twist, so a thumb on a button turned its nail toward the palm (S, Steam Frame, 2026-12-24;
	## client/avatar/hand_test.gd measures it; PRIM_FAULT=thumb-twist keeps the old bend for that oracle).
	var curls := PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) # left thumb..little, right thumb..little
	var bones: Array = [] # [hand 0/1][finger 0..4] -> PackedInt32Array of 3 bone indices
	var gain := 1.2
	var thumb_gain: Array = THUMB_GAIN
	var thumb_axes: Array = [[Vector3.RIGHT, Vector3.RIGHT, Vector3.RIGHT], [Vector3.RIGHT, Vector3.RIGHT, Vector3.RIGHT]] # [hand][joint], bone-local
	var mirror_fault := false # oracle fault: left and right curls swapped
	var flip_fault := false # oracle fault (PRIM_FAULT=curl-flip): fingers bend backwards
	var twist_fault := false # oracle fault (PRIM_FAULT=thumb-twist): the old thumb, a twist about its own length

	## Work out each thumb bone's bend axis from the rest pose (call once the bones are assigned).
	func prepare(sk: Skeleton3D) -> void:
		for h in 2:
			var th: PackedInt32Array = bones[h][0]
			var idx: PackedInt32Array = bones[h][1]
			if idx.size() < 2 or idx[0] < 0 or idx[1] < 0:
				continue
			var ip := sk.get_bone_global_rest(idx[0]) # index proximal
			var pip := sk.get_bone_global_rest(idx[1]).origin # index middle joint
			var palm := (ip.basis.orthonormalized() * Vector3.BACK).normalized() # the side a finger curls toward
			var target := pip + palm * ip.origin.distance_to(pip) * 0.35
			for j in th.size():
				var b := th[j]
				if b < 0:
					continue
				var g := sk.get_bone_global_rest(b)
				var d := Vector3.ZERO
				if j + 1 < th.size() and th[j + 1] >= 0:
					d = sk.get_bone_global_rest(th[j + 1]).origin - g.origin
				elif j > 0 and th[j - 1] >= 0:
					d = g.origin - sk.get_bone_global_rest(th[j - 1]).origin
				var axis := d.cross(target - g.origin)
				if d.length_squared() < 1e-12 or axis.length_squared() < 1e-12:
					continue
				thumb_axes[h][j] = (g.basis.orthonormalized().inverse() * axis.normalized()).normalized()

	## The rotation one joint gets for curl `c`, in the bone's own frame (after its rest rotation).
	func bend(h: int, f: int, j: int, c: float) -> Quaternion:
		var s := -1.0 if flip_fault else 1.0
		if f != 0:
			return Quaternion(Vector3.RIGHT, c * gain * s)
		if twist_fault:
			return Quaternion(Vector3.UP, c * gain * (1.0 if h == 0 else -1.0) * s)
		return Quaternion(thumb_axes[h][j] as Vector3, c * float(thumb_gain[j]) * s)

	func _process_modification_with_delta(_delta: float) -> void:
		var sk := get_skeleton()
		if sk == null:
			return
		for h in 2:
			for f in 5:
				var c: float = curls[(1 - h if mirror_fault else h) * 5 + f]
				var ids: PackedInt32Array = bones[h][f]
				for j in ids.size():
					var b := ids[j]
					if b < 0:
						continue
					var rest := sk.get_bone_rest(b).basis.get_rotation_quaternion()
					sk.set_bone_pose_rotation(b, rest * bend(h, f, j, c))

var model: Node3D
var skeleton: Skeleton3D
var mode := Mode.IK
var is_local := false
var model_scale := 1.0
var view_offset := VIEW_OFFSET # head bone to eye, in the model's own frame at scale 1 (per avatar; Alicia's by default)
var eye_height := 1.6
var hips_rest := Vector3(0, 1.0, 0) # rest position of the Hips bone (its parent is the skeleton root), this rig, scale 1
var fit_ref := 1.0 # head bone height plus eye offset of THIS rig at scale 1: model_scale = eye_height / fit_ref
static var _alicia_ref := 0.0
static var _alicia_hips := Vector3.ZERO
static var _alicia_legs: Array = [] # per side: [UpperLeg, LowerLeg, Foot] rest origins in their parents' frames; empty if the chain is not direct
static var _alicia_foot_y := 0.0 # rest height of Alicia's toe bones (where the sole meets the floor) (skeleton units, scale 1)
var bone_idx := PackedInt32Array() # per Wire.BONES; -1 when this model lacks it
var head_target: Node3D
var hips_target: Node3D
var hand_targets: Array[Node3D] = []
var foot_targets: Array[Node3D] = []
var spine_mod: Node
var limbs: Array[Node] = []
var finger_mod: FingerMod
var placement
var spring_nodes: Array[Node] = []
var ready_pose := false
var reset_pending := false
var last_head := Transform3D.IDENTITY
var resets := 0
var tracked_mask := 0
var fault_hand_roll := TestHook.get_hook("PRIM_FAULT") == "hand-roll" # oracle fault: palms rolled 180 degrees
var fault_ik_off := TestHook.get_hook("PRIM_FAULT") == "ik-off" # oracle fault: the body never follows the targets
var fault_head_visible := TestHook.get_hook("PRIM_FAULT") == "head-visible" # oracle fault: own head drawn in first person
var mirror_lr := false # oracle fault (PRIM_FAULT=mirror-lr): apply left bones to right ones
var _cache_l: Array[Transform3D] = [] # bone poses as the modifiers left them (see _cache_poses)
var _cache_g: Array[Transform3D] = []
var hand_k := 1.0 # world scale of the tracked space (avatar space per real metre): the wrist's offset from the grip is centimetres on a real hand
var arm_len_ref := 0.0 # upper arm plus forearm length of this rig, scale 1 (the arm fit's divisor)
var shoulder_w_ref := 0.0 # distance between its two upper arm bones, scale 1
var arm_scale := 1.0 # the arm fit now applied (1 = off)
var rest_curls := PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])


## Builds the avatar. `local`: first/third-person layer split for the owner; else complete on REMOTE.
## Returns false (and `Loader.last_error` says why) when the model will not load.
func setup(local: bool, height: float, path: String = Loader.ALICIA, opts: Dictionary = {}) -> bool:
	is_local = local
	eye_height = height
	var m := Loader.instantiate(path, opts)
	if m == null:
		return false
	if not adopt_model(m, local, height, path == Loader.ALICIA):
		Loader.forget(path, opts) # a rejected avatar is not kept
		return false
	return true


## The rest of setup, for a model already instantiated (tests hand in rigs built in code). Takes ownership: frees
## the model and returns false (Loader.last_error says why) when the rig cannot be fitted.
func adopt_model(m: Node3D, local: bool, height: float, is_alicia: bool) -> bool:
	is_local = local
	eye_height = height
	model = m
	skeleton = Loader.find_skeleton(model)
	if skeleton == null:
		model.free()
		model = null
		return false
	# The normalised VRM humanoid faces +Z; the room's forward is -Z.
	model.rotation.y = PI
	view_offset = model.get_meta("prim_view_offset", VIEW_OFFSET)
	if not is_alicia and not model.has_meta("prim_view_offset"):
		# a local avatar without a sidecar: the midpoint of its own eye bones (Alicia's constant is hers alone)
		var mo: Variant = Guard.eye_mid_offset(skeleton)
		if mo != null:
			view_offset = mo
	var head_rest := skeleton.get_bone_global_rest(skeleton.find_bone("Head"))
	var why := Guard.view_problem(view_offset, head_rest.origin.y)
	if why == "" and (not is_finite(height) or height <= 0.0):
		why = "the eye height is not usable"
	if why != "":
		Loader.last_error = why
		model.free()
		model = null
		skeleton = null
		return false
	fit_ref = head_rest.origin.y + view_offset.y
	hips_rest = skeleton.get_bone_rest(skeleton.find_bone("Hips")).origin
	if not hips_rest.is_finite() or hips_rest.y < 0.025:
		Loader.last_error = "the avatar's hips height is not usable"
		model.free()
		model = null
		skeleton = null
		return false
	model_scale = height / fit_ref
	model.scale = Vector3.ONE * model_scale
	_measure_arms()
	_prepare_meshes(model)
	add_child(model)
	bone_idx.resize(Wire.N)
	for i in Wire.N:
		bone_idx[i] = skeleton.find_bone(Wire.BONES[i])
	_build_ik(head_rest)
	skeleton.skeleton_updated.connect(_cache_poses)
	set_mode(Mode.IK)
	return true


## Skeleton modifiers (IK, fingers) write their result into the skeleton's output, and the bone poses
## read back from Skeleton3D afterwards are the pre-modifier ones. This runs on `skeleton_updated`, after
## the modifiers, and keeps the solved local and global poses; every reader below uses them in IK mode.
func _cache_poses() -> void:
	if mode != Mode.IK:
		return
	var n := skeleton.get_bone_count()
	if _cache_l.size() != n:
		_cache_l.resize(n)
		_cache_g.resize(n)
	for b in n:
		_cache_l[b] = skeleton.get_bone_pose(b)
		_cache_g[b] = skeleton.get_bone_global_pose(b)


func _lpose(b: int) -> Transform3D:
	return _cache_l[b] if mode == Mode.IK and b < _cache_l.size() else skeleton.get_bone_pose(b)


func _gpose(b: int) -> Transform3D:
	return _cache_g[b] if mode == Mode.IK and b < _cache_g.size() else skeleton.get_bone_global_pose(b)


func _prepare_meshes(node: Node) -> void:
	if node is VRMSecondary:
		spring_nodes.append(node)
	if node is MeshInstance3D:
		var first: bool = node.layers & 2 != 0
		var third: bool = node.layers & 4 != 0
		if is_local and fault_head_visible:
			first = true
			third = true
		node.layers = ((LOCAL_FIRST if first else 0) | (LOCAL_THIRD if third else 0)) if is_local else (REMOTE if third else 0)
		if first and not third:
			node.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	for child in node.get_children():
		_prepare_meshes(child)


func _marker(label: String, rest: Transform3D) -> Node3D:
	var t := Node3D.new()
	t.name = label
	skeleton.add_child(t)
	t.transform = rest
	return t


func _bone(n: String) -> int:
	return skeleton.find_bone(n)


func _build_ik(head_rest: Transform3D) -> void:
	head_target = _marker("HeadTarget", head_rest)
	hips_target = _marker("HipsTarget", skeleton.get_bone_global_rest(_bone("Hips")))
	for side in ["Left", "Right"]:
		hand_targets.append(_marker(side + "HandTarget", skeleton.get_bone_global_rest(_bone(side + "Hand"))))
		foot_targets.append(_marker(side + "FootTarget", skeleton.get_bone_global_rest(_bone(side + "Foot"))))
	var spine := Spine.new()
	spine.head_target = head_target
	spine.hip_target = hips_target
	skeleton.add_child(spine)
	spine_mod = spine
	for i in 2:
		_add_limb(i, false)
		_add_limb(i, true)
	finger_mod = FingerMod.new()
	finger_mod.gain = CURL_GAIN
	finger_mod.flip_fault = TestHook.get_hook("PRIM_FAULT") == "curl-flip"
	finger_mod.twist_fault = TestHook.get_hook("PRIM_FAULT") == "thumb-twist"
	for h in 2:
		var per_hand := []
		for f in 5:
			var ids := PackedInt32Array()
			for j in FINGER_JOINTS[f]:
				ids.append(_bone(("Left" if h == 0 else "Right") + FINGER_NAMES[f] + j))
			per_hand.append(ids)
		finger_mod.bones.append(per_hand)
	finger_mod.prepare(skeleton)
	skeleton.add_child(finger_mod)
	placement = Placement.new()
	placement.armature_skeleton_path = NodePath("..")
	placement.armature_head_target = NodePath("../HeadTarget")
	placement.armature_hip_target = NodePath("../HipsTarget")
	placement.armature_left_foot_target = NodePath("../LeftFootTarget")
	placement.armature_right_foot_target = NodePath("../RightFootTarget")
	placement.enable_hip_placement = true
	placement.collision_mask = 2 # the floor collider lives on layer 2 (avatar_manager.gd)
	skeleton.add_child(placement)
	# Scheduled here, once per physics tick; the built-in interpolation stays off so only
	# legs and hips lag the physics, and head and hands use this render frame's pose.
	placement.set_process_internal(false)
	placement.set_physics_process_internal(false)


func _add_limb(index: int, leg: bool) -> void:
	var side := "Left" if index == 0 else "Right"
	var limb := Limb.new()
	limb.preset = index + (2 if leg else 0)
	limb.leaf_bone = side + ("Foot" if leg else "Hand")
	limb.lower_bone = side + ("LowerLeg" if leg else "LowerArm")
	limb.upper_bone = side + ("UpperLeg" if leg else "UpperArm")
	limb.mirror = index == 1
	limb.target = foot_targets[index] if leg else hand_targets[index]
	if leg:
		limb.assign_leg_defaults.call()
		limb.has_shoulder = false
	else:
		limb.dynamic_pole_root_bone = "Hips"
		limb.dynamic_pole_head_bone = "Head"
		if TestHook.get_hook("PRIM_FAULT") != "arm-renik-defaults": # trial (claude/arm-twist-try): see hand_test.gd's arm sweep
			# RenIK's dynamic pole (0.5) moves the elbow with the hand's orientation: with the palm down it bent the wrist 31-44 deg
			# (6-8 deg at every other roll); off, 6-8 deg at every roll.
			limb.dynamic_pole_spine_length = 0.0
			# -90 left the hand twisted 40-50 deg against the forearm with the palm down; -110 brings that to 2-7 deg, and a palm
			# turned up to 63-68 (the forearm and upper arm take the rest).
			limb.lower_twist_offset = deg_to_rad(-110.0)
	skeleton.add_child(limb)
	limbs.append(limb)


func set_mode(m: int) -> void:
	mode = m
	var on := m == Mode.IK
	spine_mod.active = on
	for l in limbs:
		l.active = on
	finger_mod.active = on
	set_physics_process(on)
	if on:
		reset_pending = true # placement restarts from the current head


## The controller grip transform (the convention `member/<id>/pose` carries) -> the humanoid wrist.
## `k` is the world scale of the tracked space: the 6 cm is on the person's real hand, so it is 6 k cm in avatar space.
static func wrist_of(grip: Transform3D, left_hand: bool, k: float = 1.0) -> Transform3D:
	var side := 1.0 if left_hand else -1.0
	var t := grip
	t.origin += t.basis.y * 0.06 * k
	t.basis = t.basis * Basis(Vector3.BACK * side, Vector3.DOWN, Vector3.RIGHT * side)
	return t


## IK mode: pose the body from a head (the camera: eyes, room frame), two controller-grip
## transforms (`tracked` bit 0 left, bit 1 right; an untracked hand hangs by the side) and ten
## finger curls (left thumb..little, right thumb..little; 0 open, 1 closed).
func drive(head: Transform3D, left_grip: Transform3D, right_grip: Transform3D, tracked: int, curls: PackedFloat32Array) -> void:
	if skeleton == null or mode != Mode.IK:
		return
	if fault_ik_off:
		ready_pose = true
		return
	var reset := not ready_pose
	if ready_pose and last_head.origin.distance_to(head.origin) > 1.0:
		reset = true
	last_head = head
	global_position = Vector3(head.origin.x, 0.0, head.origin.z)
	var head_basis := head.basis * Basis(Vector3.UP, PI)
	head_target.global_transform = Transform3D(head_basis.scaled(Vector3.ONE * model_scale), head.origin - head_basis * (view_offset * model_scale))
	var grips := [left_grip, right_grip]
	for i in 2:
		var target: Transform3D
		if tracked & (1 << i) != 0:
			target = wrist_of(grips[i], i == 0, hand_k)
			if fault_hand_roll:
				target.basis = target.basis * Basis(Vector3.RIGHT, PI)
		else:
			var forward := -head.basis.z
			forward.y = 0.0
			if forward.length_squared() < 0.01:
				forward = Vector3.FORWARD
			var yaw := Basis.looking_at(forward.normalized())
			var x := -0.22 if i == 0 else 0.22
			target = Transform3D(yaw * Basis(Vector3.FORWARD, PI / 2 if i == 0 else -PI / 2),
				Vector3(head.origin.x, eye_height * 0.43, head.origin.z) + yaw * Vector3(x * eye_height / 1.6, 0.0, -0.04))
		hand_targets[i].global_transform = target
	tracked_mask = tracked
	if curls.size() == 10:
		finger_mod.curls = curls
	ready_pose = true
	if reset:
		reset_pending = true


func _physics_process(delta: float) -> void:
	if mode != Mode.IK or not ready_pose or not is_visible_in_tree():
		return
	if reset_pending:
		placement.foot_place(0.016, head_target.global_transform, get_world_3d(), true)
		placement.hip_place(0.016, head_target.global_transform, placement.target_left_foot, placement.target_right_foot, 0.0, true)
		placement.target_foot_is_valid = true
		placement.target_hip_is_valid = true
		reset_springs()
		reset_pending = false
	else:
		placement.update_placement(minf(delta, 0.05))
	placement.interpolate_transforms(1.0)


func reset_springs() -> void:
	resets += 1
	for secondary in spring_nodes:
		secondary.update_centers(skeleton.global_transform)
		for i in range(secondary.spring_bones_internal.size()):
			var center: int = secondary.springs_centers[i]
			secondary.spring_bones_internal[i].setup(secondary.center_transforms_inv[center], true)


## The solved pose as the datagram body wants it (call after this frame's modifiers have run).
func read_snapshot(seq: int) -> Dictionary:
	var rots: Array = []
	rots.resize(Wire.N)
	for i in Wire.N:
		var b := bone_idx[i]
		rots[i] = _lpose(b).basis.get_rotation_quaternion() if b >= 0 else Quaternion.IDENTITY
	var hips := bone_idx[0]
	# What goes on the wire is what the DEFAULT avatar (Alicia) needs for the same person: her scale for the tracked
	# eye height, and her hips: the sideways and fore-aft motion of the sender's hips relative to its own standing hips,
	# normalised by the sender's rest hip height, and the HEIGHT that puts her own toes on the floor with the leg
	# rotations being sent (_alicia_hips_y). That is the property peers see (her feet on the floor, any rig), where
	# a ratio of hip heights would depend on how each rig's solver places its pelvis. For Alicia herself it is her own
	# solved hips.
	var a_scale := eye_height / alicia_ref()
	var a_hips := alicia_hips_rest()
	var hp := a_hips
	if hips >= 0:
		var d := _lpose(hips).origin - hips_rest
		hp = a_hips + d * (a_hips.y / hips_rest.y)
	if not hp.is_finite():
		hp = a_hips
	hp.y = _alicia_hips_y(rots, hp.y)
	return {"seq": seq, "scale": a_scale, "root_pos": global_position,
		"root_rot": global_transform.basis.get_rotation_quaternion(),
		"hips_pos": hp, "rots": rots}


## The default avatar's hip height that puts her lower toe bone at its standing height with the leg rotations that
## are being sent (forward kinematics on her own proportions): feet on the floor whatever the sender's legs are, and a
## crouch of any rig lands as the same bend on her. `fallback` is used if the chain is not usable.
static func _alicia_hips_y(rots: Array, fallback: float) -> float:
	alicia_ref()
	if _alicia_legs.is_empty():
		return fallback
	var names := ["Hips", "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "LeftToes", "RightUpperLeg", "RightLowerLeg", "RightFoot", "RightToes"]
	var q := {}
	for n in names:
		var i: int = Wire.BONES.find(n)
		if i < 0 or i >= rots.size():
			return fallback
		q[n] = rots[i]
	var lowest := INF
	for si in 2:
		var side: String = ["Left", "Right"][si]
		var m := Transform3D(Basis(q["Hips"]), Vector3.ZERO)
		var o: Array = _alicia_legs[si]
		for bi in 4:
			var nm: String = side + ["UpperLeg", "LowerLeg", "Foot", "Toes"][bi]
			m = Transform3D(m.basis * Basis(q[nm]), m.origin + m.basis * o[bi])
		lowest = minf(lowest, m.origin.y)
	var y := _alicia_foot_y - lowest
	return y if is_finite(y) and y > 0.025 else fallback


## Head bone height plus eye offset of the default avatar (Alicia) at scale 1.
static func alicia_ref() -> float:
	_alicia_load()
	return _alicia_ref


## Rest position of Alicia's Hips bone at scale 1.
static func alicia_hips_rest() -> Vector3:
	_alicia_load()
	return _alicia_hips


static func _alicia_load() -> void:
	if _alicia_ref <= 0.0:
		var m := Loader.instantiate()
		var sk := Loader.find_skeleton(m)
		_alicia_ref = sk.get_bone_global_rest(sk.find_bone("Head")).origin.y + VIEW_OFFSET.y
		_alicia_hips = sk.get_bone_rest(sk.find_bone("Hips")).origin
		_alicia_legs = []
		for side in ["Left", "Right"]:
			var ids: Array = [sk.find_bone(side + "UpperLeg"), sk.find_bone(side + "LowerLeg"), sk.find_bone(side + "Foot"), sk.find_bone(side + "Toes")]
			if ids[3] < 0 or sk.get_bone_parent(ids[0]) != sk.find_bone("Hips") or sk.get_bone_parent(ids[1]) != ids[0] or sk.get_bone_parent(ids[2]) != ids[1] or sk.get_bone_parent(ids[3]) != ids[2]:
				_alicia_legs = []
				break
			_alicia_legs.append([sk.get_bone_rest(ids[0]).origin, sk.get_bone_rest(ids[1]).origin, sk.get_bone_rest(ids[2]).origin, sk.get_bone_rest(ids[3]).origin])
			_alicia_foot_y = sk.get_bone_global_rest(ids[3]).origin.y
		m.free()


## SNAPSHOT mode: put the bones where the sender solved them.
func apply_snapshot(s: Dictionary, reset: bool = false) -> void:
	if skeleton == null:
		return
	if mode != Mode.SNAPSHOT:
		set_mode(Mode.SNAPSHOT)
	var in_scale: float = s["scale"]
	if not is_finite(in_scale) or in_scale <= 0.0 or in_scale > 100.0:
		return
	# the sender's scale and hips are in the default avatar's terms; this rig converts to its own
	var own_scale := in_scale * alicia_ref() / fit_ref
	model_scale = own_scale
	model.scale = Vector3.ONE * model_scale
	global_transform = Transform3D(Basis(s["root_rot"] as Quaternion), s["root_pos"])
	var rots: Array = s["rots"]
	for i in Wire.N:
		var b := bone_idx[_mirror_index(i) if mirror_lr else i]
		if b >= 0:
			skeleton.set_bone_pose_rotation(b, rots[i])
	var hips := bone_idx[0]
	if hips >= 0:
		skeleton.set_bone_pose_position(hips, hips_rest + ((s["hips_pos"] as Vector3) - alicia_hips_rest()) * (hips_rest.y / alicia_hips_rest().y))
	if reset:
		reset_springs()
	ready_pose = true


static func _mirror_index(i: int) -> int:
	var n: String = Wire.BONES[i]
	var m := n.replace("Left", "@").replace("Right", "Left").replace("@", "Right")
	return Wire.BONES.find(m)


## The curl a finger shows, 0 to 1: its first joint's bend away from rest, over the gain.
func shown_curl(hand: int, finger: int) -> float:
	var b := bone_idx[Wire.BONES.find(("Left" if hand == 0 else "Right") + FINGER_NAMES[finger] + FINGER_JOINTS[finger][1])]
	if b < 0:
		return 0.0
	var rest := skeleton.get_bone_rest(b).basis.get_rotation_quaternion()
	var cur := _lpose(b).basis.get_rotation_quaternion()
	var g: float = CURL_GAIN if finger != 0 or (finger_mod != null and finger_mod.twist_fault) else float(THUMB_GAIN[1])
	return (rest.inverse() * cur).get_angle() / g


## The head position this body shows (the Head bone), room frame.
func head_bone_position() -> Vector3:
	return (skeleton.global_transform * _gpose(_bone("Head"))).origin


func bone_global(bone: String) -> Transform3D:
	return skeleton.global_transform * _gpose(_bone(bone))


## Refit the model to a different eye height (the person's own): scale only; IK targets follow.
func refit(height: float) -> void:
	var head_rest := skeleton.get_bone_global_rest(skeleton.find_bone("Head"))
	var ref := head_rest.origin.y + view_offset.y
	if Guard.eye_problem(ref) != "" or not is_finite(height) or height <= 0.0:
		return # keep the fit we have
	eye_height = height
	fit_ref = ref
	model_scale = height / ref
	model.scale = Vector3.ONE * model_scale
	reset_pending = true


## The avatar's own size, for the local body: scale 1, eye height what the rig's head bone and eye offset make it. The person's tracked space is
## scaled to the avatar (fit_scale.gd), never the avatar to the person.
func use_native_size() -> void:
	eye_height = fit_ref
	model_scale = 1.0
	model.scale = Vector3.ONE
	reset_pending = true


## Standing eye height of this rig at its current scale (metres).
func native_eye_height() -> float:
	return fit_ref * model_scale


func _measure_arms() -> void:
	var ul := _bone("LeftUpperArm")
	var ur := _bone("RightUpperArm")
	var ll := _bone("LeftLowerArm")
	var hl := _bone("LeftHand")
	if ul < 0 or ur < 0 or ll < 0 or hl < 0:
		return
	var g := func(b: int) -> Vector3: return skeleton.get_bone_global_rest(b).origin
	arm_len_ref = (g.call(ll) as Vector3).distance_to(g.call(ul)) + (g.call(hl) as Vector3).distance_to(g.call(ll))
	shoulder_w_ref = (g.call(ul) as Vector3).distance_to(g.call(ur))


## The arm fit this rig would use at its native size for a person (fit_scale.gd): 1.0 when it cannot be worked out.
func arm_fit_scale() -> float:
	return FitScale.arm_scale(native_eye_height(), shoulder_w_ref * model_scale, arm_len_ref * model_scale)


## Apply an arm scale (1 = none): the upper arm and forearm segments of both arms are that much longer, the hands as they were.
func set_arm_scale(s: float) -> void:
	if not is_finite(s):
		return
	s = clampf(s, 1.0 - FitScale.ARM_FIT_MAX, 1.0 + FitScale.ARM_FIT_MAX)
	arm_scale = s
	for i in limbs.size():
		if i % 2 == 0: # limbs are added arm, leg, arm, leg
			limbs[i].length_scale = s
