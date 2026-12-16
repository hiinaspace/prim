extends SceneTree
## Frame-stepped lip sync recording, for `tools/viseme-eval/lipsync_video.py` (Godot Movie Maker, fixed 60 fps).
##
##   godot --path client --write-movie out.avi --fixed-fps 60 -s res://avatar/lipsync_video.gd -- \
##       --avatar alicia|PATH_TO_VRM_FOLDER_OR_FILE --weights W.f32 --frames N --log log.json --caption TEXT [--table current|reference]
##
## W.f32 holds N x 15 float32 viseme weights, one row per video frame: what `prim voice` published (recorded at 90 Hz by
## tools/viseme-eval/live.py), already shifted by the chain's measured latency. Each frame the row goes through the real file
## reader and mouth path: PrimMouth.test_publish writes the VIS1 file, avatar/mouth.gd reads it with PrimMouth.weights() and
## avatar/expressions.gd (as committed) sets the blend shapes. `--table reference` swaps the consonant rows of the expression table
## for the CATS plugin's mixtures after the avatar is bound: a test-only override, nothing committed. No microphone, no audio here.

const Loader := preload("res://avatar/alicia_loader.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const MouthNode := preload("res://avatar/mouth.gd")

# columns: aa ih ou ee oh (expressions.gd VOWELS order); rows from the CATS Blender plugin (MIT) tools/viseme.py, "ch" = I
const REF := {2: [0.2, 0.4, 0, 0, 0], 3: [0.4, 0, 0, 0, 0.15], 4: [0.3, 0.7, 0, 0, 0], 5: [0.7, 0.4, 0, 0, 0],
	6: [0, 1.0, 0, 0, 0], 7: [0, 0.8, 0, 0, 0], 8: [0.2, 0.7, 0, 0, 0], 9: [0, 0.5, 0, 0, 0.3]}
const VOWELS := [10, 12, 14, 11, 13]

class FakeBody extends RefCounted:
	var model: Node3D

class FakeLocal extends Node:
	signal body_replaced
	var body = FakeBody.new()

var args := {}


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _load_model() -> Node3D:
	var who := str(args.get("avatar", "alicia"))
	if who == "alicia":
		return Loader.instantiate()
	var c := LocalAvatar.resolve(who, "")
	if not c["ok"]:
		push_error("avatar not usable: " + LocalAvatar.notice)
		return null
	return Loader.instantiate(c["path"], LocalAvatar.load_options(c))


func _run() -> void:
	var f := FileAccess.open(str(args["weights"]), FileAccess.READ)
	var flat := f.get_buffer(f.get_length()).to_float32_array()
	f.close()
	var n := mini(int(args.get("frames", "0")), flat.size() / 15)
	var model := _load_model()
	if model == null:
		quit(2)
		return
	DisplayServer.window_set_size(Vector2i(1920, 1080))
	root.size = Vector2i(1920, 1080)
	await process_frame
	print("lipsync: window ", DisplayServer.window_get_size(), " root ", root.size, " content_scale ", root.content_scale_mode)
	root.add_child(model)
	var env := Environment.new() # the avatar picker's light: one soft key, a fill, linear tonemap
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.55, 0.6, 0.65)
	env.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
	env.ambient_light_color = Color(0.92, 0.92, 0.95)
	env.ambient_light_energy = 0.4
	env.tonemap_mode = Environment.TONE_MAPPER_LINEAR
	var ls := float(args.get("light", "1"))
	env.ambient_light_energy *= ls
	var we := WorldEnvironment.new()
	we.environment = env
	root.add_child(we)
	var key := DirectionalLight3D.new()
	key.rotation = Vector3(deg_to_rad(-30.0), deg_to_rad(20.0), 0.0)
	key.light_energy = 0.7 * ls
	key.light_color = Color(1.0, 0.98, 0.96)
	root.add_child(key)
	var fill := DirectionalLight3D.new()
	fill.rotation = Vector3(deg_to_rad(-10.0), deg_to_rad(-140.0), 0.0)
	fill.light_energy = 0.25 * ls
	fill.light_color = Color(0.9, 0.93, 1.0)
	root.add_child(fill)
	var cam := Camera3D.new()
	cam.fov = 30
	cam.near = 0.05
	root.add_child(cam)
	await process_frame
	# Framing from the skeleton: collarbone (upper chest) to the top of the head, three-quarter view from the avatar's left.
	var sk := Loader.find_skeleton(model)
	var bone := func(nm: String) -> Vector3:
		var b := sk.find_bone(nm)
		return sk.global_transform * sk.get_bone_global_pose(b).origin if b >= 0 else Vector3.ZERO
	var head: Vector3 = bone.call("Head")
	var neck: Vector3 = bone.call("Neck")
	var chest: Vector3 = bone.call("UpperChest") if sk.find_bone("UpperChest") >= 0 else bone.call("Chest")
	var top := head.y * float(args.get("top", "1.22")) # the head bone's height scaled: hair bows and ears stay out of the measure
	var bottom := neck.y - 0.03 + float(args.get("bottom", "0")) # about the collarbones
	var mid := Vector3(head.x, (top + bottom) * 0.5, head.z + (head.y - neck.y) * 0.3)
	var span := top - bottom
	var dist := span * 0.5 / tan(deg_to_rad(cam.fov * 0.5)) * 1.05
	var yaw := deg_to_rad(float(args.get("yaw", "28")))
	cam.global_position = mid + Vector3(sin(yaw), 0.0, cos(yaw)) * dist
	cam.look_at(mid, Vector3.UP)
	var label := Label.new()
	label.text = str(args.get("caption", ""))
	label.add_theme_font_size_override("font_size", 24)
	label.add_theme_color_override("font_color", Color(1, 1, 1))
	label.add_theme_color_override("font_outline_color", Color(0, 0, 0))
	label.add_theme_constant_override("outline_size", 6)
	label.position = Vector2(450, 24)
	var layer := CanvasLayer.new()
	layer.add_child(label)
	root.add_child(layer)

	var vfile := str(args["log"]).get_base_dir().path_join("voice.visemes")
	var local := FakeLocal.new()
	root.add_child(local)
	local.body.model = model
	var node = MouthNode.new()
	root.add_child(node)
	node.setup(local, str(args["log"]).get_base_dir().path_join("room.sock"))
	node.use_file(vfile)
	var pm = ClassDB.instantiate("PrimMouth")
	pm.test_publish(vfile, PackedFloat32Array([1,0,0,0,0,0,0,0,0,0,0,0,0,0,0]), true, 1)
	await process_frame
	await process_frame
	var ex = node.expr
	var report := {"avatar": str(args.get("avatar", "alicia")) if str(args.get("avatar", "")) == "alicia" else "local", "table": str(args.get("table", "current")),
		"authored": Array(ex.authored), "owned": ex.owned.size(), "binds": {}, "frames": n}
	for i in range(15):
		var d := []
		for bind in ex.binds[i]:
			d.append([str(bind[0].name), bind[0].mesh.get_blend_shape_name(bind[1]), snappedf(bind[2], 0.001)])
		report["binds"][ex.NAMES[i]] = d
	if str(args.get("table", "current")) == "reference":
		for i in REF:
			if ex.authored[i]:
				continue
			ex.binds[i] = []
			for v in range(5):
				var amount: float = REF[i][v]
				if amount == 0:
					continue
				for bind in ex.binds[VOWELS[v]]:
					ex.binds[i].append([bind[0], bind[1], bind[2] * amount])
	var base := {}
	for b in ex.owned:
		base[str(b[0].get_instance_id()) + ":" + str(b[1])] = b[2]
	var spread: Array = []
	var stale := 0
	for k in range(n):
		var w := flat.slice(k * 15, k * 15 + 15)
		pm.test_publish(vfile, w, true, k + 2)
		var got: PackedFloat32Array = node.mouth.weights()
		var same := got.size() == 15
		for q in range(mini(15, got.size())):
			if absf(got[q] - w[q]) > 1e-4:
				same = false
		if not same:
			stale += 1
		await process_frame
		var m := 0.0 # the largest change of any shape the open classes drive (sil and PP are the closed mouth, not an opening)
		for cls in range(2, 15):
			for bind in ex.binds[cls]:
				m = maxf(m, absf(bind[0].get_blend_shape_value(bind[1]) - base[str(bind[0].get_instance_id()) + ":" + str(bind[1])]))
		spread.append(snappedf(m, 0.0001))
	report["spread"] = spread
	report["publish_read_mismatch_frames"] = stale
	var o := FileAccess.open(str(args["log"]), FileAccess.WRITE)
	o.store_string(JSON.stringify(report))
	o.close()
	quit(0)
