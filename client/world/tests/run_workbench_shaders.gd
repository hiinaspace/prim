extends SceneTree
## Unit test for workbench PRIM_world.materials extensions:
##   - rock_fracture with triplanar Turing lichen + dual-channel dimmable bounce
##   - frond_sdf (Alpha-to-Coverage SDF fractal fronds)
##   - baffle_coral (solid non-porous acoustic shelf-coral baffles)
## Run: godot --headless --path client -s res://world/tests/run_workbench_shaders.gd
const PrimWorld := preload("res://world/prim_world.gd")
const RockShader := preload("res://world/rock_shader.gd")
var fails := 0


func _png(c: Color) -> String:
	var img := Image.create(8, 8, false, Image.FORMAT_RGBA8)
	img.fill(c)
	return "data:image/png;base64," + Marshalls.raw_to_base64(img.save_png_to_buffer())


func _make_fixture() -> String:
	var pos := PackedFloat32Array([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0])
	var nrm := PackedFloat32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1])
	var uv := PackedFloat32Array([0, 0, 1, 0, 1, 1, 0, 1])
	var idx := PackedInt32Array([0, 1, 2, 0, 2, 3])
	var buf := PackedByteArray()
	buf.append_array(pos.to_byte_array())
	buf.append_array(nrm.to_byte_array())
	buf.append_array(uv.to_byte_array())
	for i in idx:
		buf.append(i & 255)
		buf.append(i >> 8)
	var ext := {
		"version": 1,
		"environment": {"ambient": [0.1, 0.1, 0.1]},
		"materials": {
			"TheaterRock": {
				"shader": "rock_fracture",
				"normal_space": "object",
				"use_dual_bounce": true,
				"warm_cove_strength": 0.45,
				"frond_bounce_strength": 0.75,
				"lichen_tile": 3,
				"lichen_mask": 4,
				"lichen_strength": 1.0,
				"lichen_rim_glow": 0.65,
			},
			"TheaterFronds": {
				"shader": "frond_sdf",
				"glow_strength": 0.85,
				"cutoff": 0.5,
			},
			"TheaterBaffles": {
				"shader": "baffle_coral",
				"cove_glow_strength": 0.55,
				"normal_depth": 1.15,
			},
		},
	}
	var j := {
		"asset": {"version": "2.0"},
		"extensionsUsed": ["PRIM_world"],
		"extensions": {"PRIM_world": ext},
		"scene": 0,
		"scenes": [{"nodes": [0, 1, 2, 3, 4]}],
		"nodes": [
			{"name": "TheaterRock", "mesh": 0},
			{"name": "Ornament_fronds", "mesh": 1},
			{"name": "Ornament_baffles", "mesh": 2},
			{"name": "Screen", "translation": [0, 1.8, -5.95], "extensions": {"PRIM_world": {"role": "screen", "width": 4.0, "height": 2.25}}},
			{"name": "Spawn", "extensions": {"PRIM_world": {"role": "spawn"}}},
		],
		"meshes": [
			{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "material": 0}]},
			{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "material": 1}]},
			{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "material": 2}]},
		],
		"materials": [
			{
				"name": "TheaterRock",
				"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicRoughnessTexture": {"index": 2}, "metallicFactor": 0.0, "roughnessFactor": 1.0},
				"normalTexture": {"index": 1},
				"occlusionTexture": {"index": 2},
				"emissiveTexture": {"index": 5},
				"emissiveFactor": [1, 1, 1],
			},
			{
				"name": "TheaterFronds",
				"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0.0, "roughnessFactor": 0.5},
				"normalTexture": {"index": 1},
				"doubleSided": true,
			},
			{
				"name": "TheaterBaffles",
				"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicRoughnessTexture": {"index": 2}, "metallicFactor": 0.0, "roughnessFactor": 1.0},
				"normalTexture": {"index": 1},
				"occlusionTexture": {"index": 2},
			},
		],
		"textures": [{"source": 0}, {"source": 1}, {"source": 2}, {"source": 3}, {"source": 4}, {"source": 5}],
		"images": [
			{"uri": _png(Color(0.2, 0.2, 0.2, 1.0))},
			{"uri": _png(Color(0.5, 0.5, 1.0, 1.0))},
			{"uri": _png(Color(0.8, 0.8, 0.5, 1.0))},
			{"uri": _png(Color(0.6, 0.5, 0.5, 0.5))},
			{"uri": _png(Color(0.7, 0.4, 0.0, 1.0))},
			{"uri": _png(Color(0.4, 0.6, 0.1, 1.0))},
		],
		"accessors": [
			{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
			{"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3"},
			{"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC2"},
			{"bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR"},
		],
		"bufferViews": [
			{"buffer": 0, "byteOffset": 0, "byteLength": 48},
			{"buffer": 0, "byteOffset": 48, "byteLength": 48},
			{"buffer": 0, "byteOffset": 96, "byteLength": 32},
			{"buffer": 0, "byteOffset": 128, "byteLength": 12},
		],
		"buffers": [{"byteLength": buf.size(), "uri": "data:application/octet-stream;base64," + Marshalls.raw_to_base64(buf)}],
	}
	var path := "user://workbench_shaders_fixture.gltf"
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_string(JSON.stringify(j))
	f.close()
	return ProjectSettings.globalize_path(path)


func _check(label: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", label, detail if not ok else ""])
	if not ok:
		fails += 1


func _init() -> void:
	var r := PrimWorld.load_file(_make_fixture())
	_check("workbench fixture loads", r.root != null)
	var rock := r.root.find_child("TheaterRock", true, false) as MeshInstance3D
	var fronds := r.root.find_child("Ornament_fronds", true, false) as MeshInstance3D
	var baffles := r.root.find_child("Ornament_baffles", true, false) as MeshInstance3D
	var rm := rock.mesh.surface_get_material(0) as ShaderMaterial
	var fm := fronds.mesh.surface_get_material(0) as ShaderMaterial
	var bm := baffles.mesh.surface_get_material(0) as ShaderMaterial
	_check("rock uses rock_fracture shader", rm != null and rm.shader == RockShader.get_shader())
	_check("rock lichen enabled & mipmapped", rm != null and bool(rm.get_shader_parameter("use_lichen")) and (rm.get_shader_parameter("tex_lichen_tile") as Texture2D) != null and (rm.get_shader_parameter("tex_lichen_mask") as Texture2D) != null)
	_check("rock dual bounce enabled", rm != null and bool(rm.get_shader_parameter("use_dual_bounce")) and absf(float(rm.get_shader_parameter("warm_cove_strength")) - 0.45) < 1e-4)
	_check("fronds use frond_sdf shader", fm != null and fm.shader == RockShader.get_frond_shader() and (fm.get_shader_parameter("tex_sdf") as Texture2D) != null)
	_check("baffles use baffle_coral shader", bm != null and bm.shader == RockShader.get_baffle_shader() and absf(float(bm.get_shader_parameter("cove_glow_strength")) - 0.55) < 1e-4)
	print("workbench_shaders: %d failure(s)" % fails)
	quit(fails)
