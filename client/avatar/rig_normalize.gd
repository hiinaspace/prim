extends RefCounted
## Puts the humanoid bones of a loaded avatar on the rest orientations the IK expects (Godot's humanoid
## profile reference pose, the same ones godot-vrm gives an already-normalised VRM such as Alicia), without
## moving a joint or changing the mesh at rest.
##
## Why: RenIK treats every humanoid bone's rest rotation as the profile's. An avatar exported with its own
## Unity bone orientations (ndmf-vrm-exporter, Sana) loads with godot-vrm's retarget switched off (the retarget
## collapses its skirt and twist bones, see alicia_loader.gd), so its humanoid bones keep orientations the IK
## does not expect. This pass rotates only the humanoid bones to the profile orientation and gives every other
## bone the local rest that keeps its own global rest transform; joint positions are unchanged, and each skin
## bind is compensated by new_rest^-1 * old_rest, so a mesh at rest is bit-for-bit where it was.
## Idempotent: on a rig that already matches (Alicia) it changes nothing.

## Returns {changed: bones whose orientation changed, humanoid: profile bones found, max_deg: largest change}.
static func normalize(model: Node, skeleton: Skeleton3D) -> Dictionary:
	var profile := SkeletonProfileHumanoid.new()
	var prof_g := {} # profile bone name -> global basis
	for i in profile.bone_size:
		var b := profile.get_reference_pose(i).basis
		var p := profile.find_bone(profile.get_bone_parent(i))
		prof_g[profile.get_bone_name(i)] = (prof_g[profile.get_bone_name(p)] * b) if p >= 0 else b
	return apply_bases(model, skeleton, prof_g)


## Test helper: the inverse situation. Gives every humanoid bone a random (seeded) extra orientation of up to
## `max_deg`, mesh unchanged at rest, the way an exporter's own bone axes differ from the profile's.
static func scramble(model: Node, skeleton: Skeleton3D, seed_value: int, max_deg: float) -> Dictionary:
	var rng := RandomNumberGenerator.new()
	rng.seed = seed_value
	var target := {}
	var profile := SkeletonProfileHumanoid.new()
	for i in profile.bone_size:
		var nm := profile.get_bone_name(i)
		if skeleton.find_bone(nm) < 0:
			continue
		var axis := Vector3(rng.randf_range(-1, 1), rng.randf_range(-1, 1), rng.randf_range(-1, 1)).normalized()
		target[nm] = Basis(axis, deg_to_rad(rng.randf_range(0.3, 1.0) * max_deg)) * skeleton.get_bone_global_rest(skeleton.find_bone(nm)).basis
	return apply_bases(model, skeleton, target)


## Sets the global rest orientation of the bones named in `target` (name -> Basis); every other bone keeps its
## own global rest transform. Joint positions and the mesh at rest do not change.
static func apply_bases(model: Node, skeleton: Skeleton3D, target: Dictionary) -> Dictionary:
	var n := skeleton.get_bone_count()
	var order := PackedInt32Array(skeleton.get_parentless_bones())
	var k := 0
	while k < order.size():
		for c in skeleton.get_bone_children(order[k]):
			order.push_back(c)
		k += 1
	var old_g: Array[Transform3D] = []
	old_g.resize(n)
	for i in n:
		old_g[i] = skeleton.get_bone_global_rest(i)
	var new_g: Array[Transform3D] = []
	new_g.resize(n)
	var changed := 0
	var humanoid := 0
	var max_deg := 0.0
	for i in order:
		var nm := String(skeleton.get_bone_name(i))
		var basis := old_g[i].basis
		if target.has(nm):
			humanoid += 1
			basis = target[nm]
			var d := rad_to_deg((old_g[i].basis.orthonormalized().inverse() * basis).get_rotation_quaternion().get_angle())
			if d > 0.01:
				changed += 1
				max_deg = maxf(max_deg, d)
		new_g[i] = Transform3D(basis, old_g[i].origin)
		var par := skeleton.get_bone_parent(i)
		var local := new_g[par].affine_inverse() * new_g[i] if par >= 0 else new_g[i]
		skeleton.set_bone_rest(i, local)
	for i in n:
		var r := skeleton.get_bone_rest(i)
		skeleton.set_bone_pose_position(i, r.origin)
		skeleton.set_bone_pose_rotation(i, r.basis.get_rotation_quaternion())
		skeleton.set_bone_pose_scale(i, r.basis.get_scale())
	if changed > 0:
		var done := {}
		for mi in model.find_children("*", "MeshInstance3D", true, false):
			var skin: Skin = (mi as MeshInstance3D).skin
			if skin == null or done.has(skin):
				continue
			done[skin] = true
			for j in skin.get_bind_count():
				var bn := skin.get_bind_name(j)
				var bi := skeleton.find_bone(bn) if bn != &"" else skin.get_bind_bone(j)
				if bi >= 0:
					skin.set_bind_pose(j, new_g[bi].affine_inverse() * old_g[bi] * skin.get_bind_pose(j))
		for ch in skeleton.get_children():
			if ch is BoneAttachment3D:
				var bi2: int = ch.bone_idx if ch.bone_idx >= 0 else skeleton.find_bone(ch.bone_name)
				if bi2 >= 0:
					for cc in ch.get_children():
						if cc is Node3D:
							cc.transform = new_g[bi2].affine_inverse() * old_g[bi2] * cc.transform
	return {"changed": changed, "humanoid": humanoid, "max_deg": max_deg}
