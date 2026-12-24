extends Node3D
## Concept stills: loads a PRIM_world with the client's own loader (res://world is a copy of client/world), swaps in a concept's shaders, puts
## a film frame on the screen and its area light exactly as media/room_video.gd does, and saves the named views. No daemon, no video player.
## Env: C4_JOB = JSON {world, out, frames: {name: png}, views: [[name, from, to, fov]], rock_layer: gdshader snippet path, params: {}, meshes: {node: shader path}}

const PrimWorld := preload("res://world/prim_world.gd")
const RockShader := preload("res://world/rock_shader.gd")


func _ready() -> void:
	_go.call_deferred()


func _fail(msg: String) -> void:
	print("concept-stills: FAIL ", msg)
	get_tree().quit(1)


func _shader(code: String) -> Shader:
	var s := Shader.new()
	s.code = code
	return s


func _go() -> void:
	var job = JSON.parse_string(OS.get_environment("C4_JOB"))
	var r := PrimWorld.load_file(job.world)
	if r.root == null:
		return _fail("world")
	add_child(r.root)
	var texs: Array = r.root.get_meta("prim_world_textures", [])
	var params: Dictionary = job.get("params", {})
	# rock: the client's shader with one extra layer spliced in just before its lichen layer
	for mi in r.root.find_children("*", "MeshInstance3D", true, false):
		var mesh: Mesh = (mi as MeshInstance3D).mesh
		for i in mesh.get_surface_count():
			var m := mesh.surface_get_material(i)
			if m is ShaderMaterial and str(job.get("rock_layer", "")) != "":
				var layer := FileAccess.get_file_as_string(job.rock_layer).split("//---FRAGMENT---")
				var code: String = RockShader.ROCK_SHADER_CODE
				var a := "\t\t\tif (use_lichen && debug_view == 0) {"
				if code.count(a) != 1 or layer.size() != 2:
					return _fail("splice point")
				code = code.replace(a, layer[1] + "\n" + a).replace("void vertex() {", layer[0] + "\nvoid vertex() {")
				(m as ShaderMaterial).shader = _shader(code)
				_apply_params(m, params, texs)
			elif m is ShaderMaterial and params.has("use_lichen"):
				(m as ShaderMaterial).set_shader_parameter("use_lichen", params.use_lichen)
			var ms: Dictionary = job.get("meshes", {})
			if ms.has(str(mi.name)):
				var sm := ShaderMaterial.new()
				sm.shader = _shader(FileAccess.get_file_as_string(ms[str(mi.name)]))
				_apply_params(sm, params, texs)
				mesh.surface_set_material(i, sm)
	for l in r.root.find_children("*", "DirectionalLight3D", true, false):
		(l as DirectionalLight3D).light_energy = 0.0
	var screen := get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	var al := screen.get_node("ScreenLight") as AreaLight3D
	var sm2 := StandardMaterial3D.new()
	sm2.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	sm2.albedo_texture_force_srgb = true
	screen.material_override = sm2
	var cam := Camera3D.new()
	cam.near = 0.03
	cam.far = 60.0
	add_child(cam)
	cam.current = true
	for fname in job.frames:
		var img := Image.load_from_file(job.frames[fname])
		img.convert(Image.FORMAT_RGB8)
		var tex := ImageTexture.create_from_image(img)
		sm2.albedo_texture = tex
		al.area_texture = tex
		for v in job.views:
			cam.fov = float(v[3])
			cam.global_position = Vector3(v[1][0], v[1][1], v[1][2])
			cam.look_at(Vector3(v[2][0], v[2][1], v[2][2]), Vector3.UP)
			for k in int(job.get("settle", 4)):
				await get_tree().process_frame
			await RenderingServer.frame_post_draw
			get_viewport().get_texture().get_image().save_png("%s/%s-%s.png" % [job.out, v[0], fname])
			print("concept-stills: ", v[0], "-", fname, " ", Time.get_ticks_msec() / 1000.0, "s")
	print("concept-stills: DONE")
	get_tree().quit(0)


func _apply_params(m: ShaderMaterial, params: Dictionary, texs: Array) -> void:
	for k in params:
		var v = params[k]
		if v is Dictionary and v.has("tex"): # index of a glTF texture
			var t := texs[int(v.tex)] as Texture2D
			var im := t.get_image()
			if bool(v.get("mips", true)) and not im.has_mipmaps():
				im = im.duplicate()
				im.generate_mipmaps()
			m.set_shader_parameter(k, ImageTexture.create_from_image(im))
		elif v is Array and v.size() == 3:
			m.set_shader_parameter(k, Vector3(v[0], v[1], v[2]))
		else:
			m.set_shader_parameter(k, v)
