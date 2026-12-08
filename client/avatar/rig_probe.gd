extends SceneTree
## AV2 rig-mapping probe: no headset, no window, no daemon. Loads an avatar the way the client does, puts it
## through scripted poses and a seeded sweep with the real IK, and measures the engine's own skeleton.
##
##   godot --headless --fixed-fps 60 --path client -s res://avatar/rig_probe.gd -- \
##       [--avatar PATH|alicia] [--scramble SEED] [--out FILE]      (tools/test-avatar-rig.py drives it)
##
## Checks (every number comes from bones read back after the modifiers, and the intents are restated here):
##   coverage   the 15 required humanoid bones and the 30 finger bones are present (missing fingers are listed)
##   rest       humanoid bones sit on the profile's rest orientations (what the IK expects)
##   sides      left bones on the person's left, in every pose
##   scale      the eye point lands on the head target (5 cm), the eye offset is sane and, without a sidecar, matches the eye bones (6 cm), the avatar's height is believable
##   reach      each hand bone reaches its wrist target (5 cm) in the scripted poses
##   palm       drawn palm normal and finger direction within 25 degrees of the intended flat hand
##   joints     in a seeded sweep of 24 poses: no elbow more than 15 cm above its shoulder-hand line, no knee behind its hip-foot line,
##              segment lengths constant (2 %)
##   layers     a first-person variant (no head) and a third-person variant exist
##   materials  with a sidecar: every surface has a toon material, no texture file missing
## Faults (PRIM_FAULT): no-normalize (rest orientations left as exported), bad-eye (eye point 12 cm off).

const Body := preload("res://avatar/body.gd")
const Motion := preload("res://avatar/motion.gd")
const Wire := preload("res://avatar/body_wire.gd")
const Loader := preload("res://avatar/alicia_loader.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")

var checks: Array = []
var args := {}


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("rig-probe: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _frames(n: int) -> void:
	for _i in n:
		await physics_frame
		await process_frame


func _run() -> void:
	var report := {"avatar": "alicia" if args.get("avatar", "alicia") == "alicia" else "local", "fault": OS.get_environment("PRIM_FAULT"), "scramble": args.get("scramble", "")}
	var path := Loader.ALICIA
	var opts := {}
	var sidecar := ""
	if args.get("avatar", "alicia") != "alicia":
		var c := LocalAvatar.resolve(args["avatar"], "")
		if not c["ok"]:
			_check("the avatar resolves", false, {"notice": LocalAvatar.notice})
			_finish(report)
			return
		path = c["path"]
		opts = LocalAvatar.load_options(c)
		sidecar = c["sidecar"]
	if args.has("scramble"):
		opts["scramble"] = int(args["scramble"])
		opts["normalize"] = true
	var floor_body := StaticBody3D.new()
	floor_body.collision_layer = 2
	var shape := CollisionShape3D.new()
	var box := BoxShape3D.new()
	box.size = Vector3(200, 0.2, 200)
	shape.shape = box
	shape.position = Vector3(0, -0.1, 0)
	floor_body.add_child(shape)
	root.add_child(floor_body)
	var b := Body.new()
	var t0 := Time.get_ticks_msec()
	var loaded := b.setup(true, 1.7, path, opts)
	report["load_ms"] = Time.get_ticks_msec() - t0
	_check("the avatar loads", loaded, {"error": Loader.last_error})
	if not loaded:
		_finish(report)
		return
	root.add_child(b)
	var sk: Skeleton3D = b.skeleton
	report["normalize"] = b.model.get_meta("prim_normalize", {})
	# coverage
	var missing := []
	for nm in Wire.BONES:
		if sk.find_bone(nm) < 0:
			missing.append(nm)
	var req_missing := missing.filter(func(n): return Loader.REQUIRED.has(n))
	_check("coverage: all required humanoid bones present", req_missing.is_empty(), {"missing": req_missing})
	var fingers_missing := missing.filter(func(n): return n.contains("Thumb") or n.contains("Index") or n.contains("Middle") or n.contains("Ring") or n.contains("Little"))
	report["finger_bones_missing"] = fingers_missing
	_check("coverage: all 30 finger bones present (else those fingers stay straight)", fingers_missing.is_empty(), {"missing": fingers_missing})
	# rest orientations
	var prof := SkeletonProfileHumanoid.new()
	var pg := {}
	for i in prof.bone_size:
		var p := prof.find_bone(prof.get_bone_parent(i))
		var bs := prof.get_reference_pose(i).basis
		pg[prof.get_bone_name(i)] = (pg[prof.get_bone_name(p)] * bs) if p >= 0 else bs
	var worst := 0.0
	var worst_bone := ""
	for nm in pg:
		var bi := sk.find_bone(nm)
		if bi < 0:
			continue
		var d := rad_to_deg((sk.get_bone_global_rest(bi).basis.orthonormalized().inverse() * (pg[nm] as Basis)).get_rotation_quaternion().get_angle())
		if d > worst:
			worst = d
			worst_bone = nm
	report["rest_worst_deg"] = worst
	_check("rest: humanoid bones on the profile's rest orientations (within 1 degree)", worst <= 1.0, {"worst_deg": snappedf(worst, 0.01), "bone": worst_bone})
	var vo: Vector3 = b.view_offset
	_check("scale: the eye offset from the head bone is sane (up 0 to 15 cm, forward -5 to 15 cm, centred)", vo.y >= 0.0 and vo.y <= 0.15 and vo.z >= -0.05 and vo.z <= 0.15 and absf(vo.x) <= 0.03, {"offset": [vo.x, vo.y, vo.z]})
	await _frames(5)
	# scripted poses
	var scn := [["stand_pose", "pose", Vector3(0, 1.7, 3.5), 0.0], ["turned_pose", "pose", Vector3(-3.0, 1.7, -1.0), deg_to_rad(110.0)],
		["crouch_reach", "reach", Vector3(-1.0, 1.15, 2.5), deg_to_rad(-40.0)]]
	var height := -1.0
	for sc in scn:
		var s := Motion.sample(sc[1], 0.0, sc[2], sc[3])
		await _pose(b, s)
		await _frames(150)
		if height < 0.0:
			height = _height(b)
		var head: Transform3D = s["head"]
		var lbl: String = sc[0]
		var eye_err := _eye_error(b, head)
		_check("scale: %s: the drawn eye point is on the head target (5 cm: the spine solve leaves 2 to 3 cm)" % lbl, eye_err["target"] <= 0.05, eye_err)
		if eye_err.has("eye_bones") and b.model.get_meta("prim_view_source", "") != "sidecar": # a sidecar's own view position beats eye bones (Sana's are mis-mapped)
			_check("scale: %s: the drawn eye point is within 6 cm of the avatar's own eye bones" % lbl, eye_err["eye_bones"] <= 0.06, eye_err)
		for side in ["Left", "Right"]:
			var grip: Transform3D = s["left"] if side == "Left" else s["right"]
			var want := grip.origin + grip.basis.y * 0.06
			var hb: Vector3 = b.bone_global(side + "Hand").origin
			_check("reach: %s: %s hand within 5 cm of its target" % [lbl, side], hb.distance_to(want) <= 0.05, {"err_m": snappedf(hb.distance_to(want), 0.001)})
			var rel := head.basis.inverse() * (hb - head.origin)
			_check("sides: %s: %s hand on the %s of the head" % [lbl, side, side.to_lower()], (rel.x < 0.0) if side == "Left" else (rel.x > 0.0), {"x": snappedf(rel.x, 0.001)})
			var g := _hand_geom(b, side)
			var flat: Transform3D = s["left_flat"] if side == "Left" else s["right_flat"]
			var fa := rad_to_deg(g["finger"].angle_to(flat.basis * Vector3.FORWARD))
			var pa := rad_to_deg(g["palm"].angle_to(flat.basis * Vector3.DOWN))
			_check("palm: %s: %s fingers and palm face the intended way (25 degrees)" % [lbl, side], fa <= 25.0 and pa <= 25.0, {"finger_deg": snappedf(fa, 0.1), "palm_deg": snappedf(pa, 0.1)})
	report["height_m"] = height
	_check("scale: standing height plausible for a 1.7 m eye height (1.4 to 2.1 m)", height >= 1.4 and height <= 2.1, {"height_m": snappedf(height, 0.01), "model_scale": snappedf(b.model_scale, 0.001)})
	# sweep
	var rng := RandomNumberGenerator.new()
	rng.seed = 20261207
	var bad := {"elbow": 0, "knee": 0, "length": 0, "side": 0}
	var rest_len := {}
	var worst_len := 0.0
	var N := 24
	for k in N:
		var hy := rng.randf_range(1.25, 1.75)
		var yaw := rng.randf_range(-PI, PI)
		var head := Transform3D(Basis(Vector3.UP, yaw), Vector3(rng.randf_range(-2, 2), hy, rng.randf_range(-2, 2)))
		var sd := Motion.sample("reach", 0.0, head.origin, yaw)
		sd["head"] = head
		for side in ["left", "right"]:
			var sgn := -1.0 if side == "left" else 1.0
			var off := Vector3(sgn * rng.randf_range(0.12, 0.38), rng.randf_range(-0.55, -0.12), -rng.randf_range(0.18, 0.5))
			sd[side] = Transform3D(sd[side].basis, head.origin + head.basis * off)
		await _pose(b, sd)
		await _frames(120)
		var fwd := -head.basis.z
		fwd.y = 0.0
		fwd = fwd.normalized()
		for side in ["Left", "Right"]:
			var sh: Vector3 = b.bone_global(side + "UpperArm").origin
			var el: Vector3 = b.bone_global(side + "LowerArm").origin
			var ha: Vector3 = b.bone_global(side + "Hand").origin
			var d := ha - sh
			var along := clampf((el - sh).dot(d) / maxf(d.length_squared(), 1e-6), 0.0, 1.0)
			var pole := el - (sh + d * along)
			if pole.y > 0.15: # calibrated on the sample avatar (worst 0.135 over the sweep); an inverted elbow is far above
				bad["elbow"] += 1
				report["elbow_fail_%d_%s" % [k, side]] = {"pole": [snappedf(pole.x, 0.001), snappedf(pole.y, 0.001), snappedf(pole.z, 0.001)], "hand_rel_head": [snappedf((ha - head.origin).x, 0.01), snappedf((ha - head.origin).y, 0.01), snappedf((ha - head.origin).z, 0.01)], "len": snappedf(d.length(), 0.001)}
			var hip: Vector3 = b.bone_global(side + "UpperLeg").origin
			var kn: Vector3 = b.bone_global(side + "LowerLeg").origin
			var an: Vector3 = b.bone_global(side + "Foot").origin
			var ld := an - hip
			var lalong := clampf((kn - hip).dot(ld) / maxf(ld.length_squared(), 1e-6), 0.0, 1.0)
			var kpole := kn - (hip + ld * lalong)
			var body_fwd := (b.global_transform.basis * Vector3.FORWARD) # the body's own facing
			if kpole.dot(fwd) < -0.02 and kpole.dot(body_fwd) < -0.02:
				bad["knee"] += 1
			for seg in [[side + "UpperArm", side + "LowerArm"], [side + "LowerArm", side + "Hand"], [side + "UpperLeg", side + "LowerLeg"], [side + "LowerLeg", side + "Foot"]]:
				var l: float = b.bone_global(seg[0]).origin.distance_to(b.bone_global(seg[1]).origin)
				if not rest_len.has(seg[0]):
					rest_len[seg[0]] = l
				else:
					var r := absf(l / rest_len[seg[0]] - 1.0)
					worst_len = maxf(worst_len, r)
					if r > 0.02:
						bad["length"] += 1
	_check("joints: no elbow above its shoulder-hand line in %d poses" % N, bad["elbow"] == 0, {"count": bad["elbow"]})
	_check("joints: no knee bent backwards in %d poses" % N, bad["knee"] == 0, {"count": bad["knee"]})
	_check("joints: segment lengths constant to 2 %% across %d poses" % N, bad["length"] == 0, {"count": bad["length"], "worst": snappedf(worst_len, 0.0001)})
	# layers
	var first := 0
	var third := 0
	for mi in b.model.find_children("*", "MeshInstance3D", true, false):
		if (mi as MeshInstance3D).layers & Body.LOCAL_FIRST != 0:
			first += 1
		if (mi as MeshInstance3D).layers & Body.LOCAL_THIRD != 0:
			third += 1
	_check("layers: a first-person variant and a third-person variant exist", first > 0 and third > 0, {"first": first, "third": third})
	if sidecar != "":
		var info: Dictionary = b.model.get_meta("prim_materials", {})
		var rep: Dictionary = info.get("report", {})
		var unmatched: Array = rep.get("unmatched_vrm_materials", [])
		var missing_tex: Array = rep.get("missing_texture_files", [])
		var surfaces := 0
		var toon := 0
		for mi in b.model.find_children("*", "MeshInstance3D", true, false):
			var m: Mesh = (mi as MeshInstance3D).mesh
			if m == null:
				continue
			for si in m.get_surface_count():
				surfaces += 1
				var mat := (mi as MeshInstance3D).get_surface_override_material(si)
				if mat is ShaderMaterial and (mat as ShaderMaterial).has_meta("liltoon_variant"):
					toon += 1
		# counts only: material and texture names come from the owner's files and stay out of the report and the log
		report["materials"] = {"surfaces": surfaces, "toon": toon, "unmatched": unmatched.size(), "missing_tex": missing_tex.size()}
		_check("materials: every surface has a toon material, none unmatched, no texture file missing", toon == surfaces and surfaces > 0 and unmatched.is_empty() and missing_tex.is_empty(), report["materials"])
	_finish(report)


func _pose(b, s: Dictionary) -> void:
	var tracked := 3
	b.drive(s["head"], s["left"], s["right"], tracked, PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0]))
	# the real client calls drive every frame
	for _i in 2:
		await process_frame
		b.drive(s["head"], s["left"], s["right"], tracked, PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0]))


func _eye_error(b, head: Transform3D) -> Dictionary:
	# The drawn eye point = head bone + the avatar's eye offset, turned with the head bone and scaled.
	var hb: Transform3D = b.bone_global("Head")
	var rest_head: Basis = b.skeleton.global_transform.basis.orthonormalized() * b.skeleton.get_bone_global_rest(b.skeleton.find_bone("Head")).basis.orthonormalized()
	var model_frame: Basis = b.model.global_transform.basis.orthonormalized()
	var eye: Vector3 = hb.origin + hb.basis.orthonormalized() * rest_head.inverse() * (model_frame * b.view_offset) * b.model_scale
	var out := {"target": snappedf(eye.distance_to(head.origin), 0.001)}
	if b.skeleton.find_bone("LeftEye") >= 0 and b.skeleton.find_bone("RightEye") >= 0:
		var mid: Vector3 = (b.bone_global("LeftEye").origin + b.bone_global("RightEye").origin) * 0.5
		out["eye_bones"] = snappedf(eye.distance_to(mid), 0.001)
	return out


func _height(b) -> float:
	# crown estimate: the head bone plus the head-to-eye distance again, from the floor
	return b.bone_global("Head").origin.y + b.view_offset.y * b.model_scale + 0.12


func _hand_geom(b, side: String) -> Dictionary:
	var hand: Vector3 = b.bone_global(side + "Hand").origin
	var mid: Vector3 = b.bone_global(side + "MiddleProximal").origin
	var idx: Vector3 = b.bone_global(side + "IndexProximal").origin
	var lit: Vector3 = b.bone_global(side + "LittleProximal").origin
	var finger := (mid - hand).normalized()
	var sgn := 1.0 if side == "Left" else -1.0
	var palm := (finger.cross((idx - lit).normalized()) * sgn).normalized()
	return {"finger": finger, "palm": palm}


func _finish(report: Dictionary) -> void:
	var fails := 0
	for c in checks:
		if not c["pass"]:
			fails += 1
	report["checks"] = checks
	report["failures"] = fails
	var f := FileAccess.open(args.get("out", "/tmp/rig-probe.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify(report, "\t"))
	f.close()
	print("rig-probe: %d checks, %d failed" % [checks.size(), fails])
	quit(1 if fails > 0 else 0)
