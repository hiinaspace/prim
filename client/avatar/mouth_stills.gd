extends SceneTree
## What a mouth-open number looks like on the in-tree Alicia: stills at chosen viseme weights, and the blend shape values the
## expression table applies for them. A windowed run (software Vulkan in a private headless sway, tools/test-mouth-stills.py).
##
##   godot --path client -s res://avatar/mouth_stills.gd -- --out DIR [--side 1|-1]
##
## Each case sets one viseme weight (the others zero) through avatar/expressions.gd, settles it, writes DIR/<case>.png (face crop) and
## the shape values to DIR/stills.json: {case: {weight, shapes: {mesh/shape: value}}}. No microphone, no voice client.

const Loader := preload("res://avatar/alicia_loader.gd")
const Expressions := preload("res://avatar/expressions.gd")
var args := {}

# case name, weights as {viseme index: value}
const CASES := [
	["rest", {}],
	["aa_0.2", {10: 0.2}],
	["aa_0.4", {10: 0.4}],
	["aa_0.8", {10: 0.8}],
	["oh_0.4", {13: 0.4}],
	["ee_0.4", {11: 0.4}],
	["aa_1.0", {10: 1.0}],
]


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _run() -> void:
	var out := str(args.get("out", "/tmp"))
	var side := float(args.get("side", "1"))
	root.size = Vector2i(1280, 720)
	var model: Node3D = Loader.instantiate()
	root.add_child(model)
	var env := Environment.new()
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.55, 0.6, 0.65)
	env.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
	env.ambient_light_color = Color(1, 1, 1)
	env.ambient_light_energy = 0.7
	var we := WorldEnvironment.new()
	we.environment = env
	root.add_child(we)
	var light := DirectionalLight3D.new()
	light.rotation_degrees = Vector3(-25, 20 * side, 0)
	root.add_child(light)
	var cam := Camera3D.new()
	cam.fov = 28
	root.add_child(cam)
	await process_frame
	var head := Vector3(0, 1.45, 0)
	for sk in model.find_children("*", "Skeleton3D", true, false):
		var b: int = sk.find_bone("Head")
		if b >= 0:
			head = (sk as Skeleton3D).global_transform * (sk as Skeleton3D).get_bone_global_pose(b).origin
	cam.global_position = head + Vector3(0, 0.06, 0.65 * side)
	cam.look_at(head + Vector3(0, 0.04, 0), Vector3.UP)
	var ex = Expressions.new()
	ex.configure(model)
	var report := {"bound_shapes": ex.owned.size(), "binds": {}, "cases": {}}
	for i in range(15):
		var d := []
		for bind in ex.binds[i]:
			d.append({"mesh": str(bind[0].name), "shape": bind[0].mesh.get_blend_shape_name(bind[1]), "scale": snappedf(bind[2], 0.001)})
		if not d.is_empty():
			report["binds"][Expressions.NAMES[i]] = d
	for c in CASES:
		var w := PackedFloat32Array()
		w.resize(15)
		for k in c[1]:
			w[k] = c[1][k]
		for _n in range(4):
			ex.apply(w, 1.0) # a long frame: the one-pole lands on the target
			await process_frame
		await RenderingServer.frame_post_draw
		var img: Image = root.get_texture().get_image()
		var crop := img.get_region(Rect2i(280, 60, 720, 600))
		crop.save_png(out.path_join(str(c[0]) + ".png"))
		var shapes := {}
		for b in ex.owned:
			var v: float = b[0].get_blend_shape_value(b[1])
			if absf(v - b[2]) > 0.0005:
				shapes[str(b[0].name) + "/" + b[0].mesh.get_blend_shape_name(b[1])] = snappedf(v, 0.001)
		report["cases"][c[0]] = {"weights": c[1], "shapes": shapes}
		print("stills: ", c[0], " ", JSON.stringify(shapes))
	var f := FileAccess.open(out.path_join("stills.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify(report, "  "))
	f.close()
	quit(0)
