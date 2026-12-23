extends SceneTree
## Unit test for `PRIM_world.materials` `"shader": "rock_fracture"` ShaderMaterial conversion.
##   godot --headless --path client --script res://world/tests/run_rock_shader.gd
const PrimWorld := preload("res://world/prim_world.gd")
var fails := 0


func _png(c: Color) -> String:
	var img := Image.create(8, 8, false, Image.FORMAT_RGB8)
	img.fill(c)
	return "data:image/png;base64," + Marshalls.raw_to_base64(img.save_png_to_buffer())


func _make_fixture() -> String:
	var pos := PackedFloat32Array([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0])
	var nrm := PackedFloat32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1])
	var tan := PackedFloat32Array([1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1])
	var uv := PackedFloat32Array([0, 0, 1, 0, 1, 1, 0, 1])
	var idx := PackedInt32Array([0, 1, 2, 0, 2, 3])
	var buf := PackedByteArray()
	buf.append_array(pos.to_byte_array())
	buf.append_array(nrm.to_byte_array())
	buf.append_array(tan.to_byte_array())
	buf.append_array(uv.to_byte_array())
	var ib := PackedByteArray()
	for i in idx:
		ib.append(i & 255)
		ib.append(i >> 8)
	buf.append_array(ib)
	var ext := {
		"version": 1,
		"environment": {"ambient": [0.1, 0.1, 0.1]},
		"materials": {
			"RockWall": {
				"shader": "rock_fracture",
				"macro_normal_scale": 1.15,
				"micro_normal_strength": 0.45,
				"micro_scale": 20.0,
				"ao_strength": 0.9,
				"micro_normal": 3,
				"micro_tile": 0.4,
				"micro_tile_strength": 0.6,
			}
		}
	}
	var j := {
		"asset": {"version": "2.0"},
		"extensionsUsed": ["PRIM_world"],
		"extensions": {"PRIM_world": ext},
		"scene": 0,
		"scenes": [{"nodes": [0, 1, 2, 3]}],
		"nodes": [
			{"name": "WallA", "mesh": 0},
			{"name": "WallB", "mesh": 0},
			{"name": "Screen", "translation": [0, 1.8, -5.95], "extensions": {"PRIM_world": {"role": "screen", "width": 4.0, "height": 2.25}}},
			{"name": "Spawn", "extensions": {"PRIM_world": {"role": "spawn"}}},
		],
		"meshes": [{
			"primitives": [{
				"attributes": {"POSITION": 0, "NORMAL": 1, "TANGENT": 2, "TEXCOORD_0": 3},
				"indices": 4,
				"material": 0
			}]
		}],
		"materials": [{
			"name": "RockWall",
			"pbrMetallicRoughness": {
				"baseColorTexture": {"index": 0},
				"metallicRoughnessTexture": {"index": 2},
				"metallicFactor": 0.0,
				"roughnessFactor": 1.0
			},
			"normalTexture": {"index": 1, "scale": 1.15},
			"occlusionTexture": {"index": 2}
		}],
		"textures": [{"source": 0}, {"source": 1}, {"source": 2}, {"source": 3}],
		"images": [
			{"uri": _png(Color(0.25, 0.22, 0.20))},
			{"uri": _png(Color(0.5, 0.5, 1.0))},
			{"uri": _png(Color(0.8, 0.7, 0.5))},
			{"uri": _png(Color(0.5, 0.5, 1.0))},
		],
		"accessors": [
			{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
			{"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3"},
			{"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC4"},
			{"bufferView": 3, "componentType": 5126, "count": 4, "type": "VEC2"},
			{"bufferView": 4, "componentType": 5123, "count": 6, "type": "SCALAR"},
		],
		"bufferViews": [
			{"buffer": 0, "byteOffset": 0, "byteLength": 48},
			{"buffer": 0, "byteOffset": 48, "byteLength": 48},
			{"buffer": 0, "byteOffset": 96, "byteLength": 64},
			{"buffer": 0, "byteOffset": 160, "byteLength": 32},
			{"buffer": 0, "byteOffset": 192, "byteLength": 12},
		],
		"buffers": [{"byteLength": buf.size(), "uri": "data:application/octet-stream;base64," + Marshalls.raw_to_base64(buf)}],
	}
	var path := "user://rock_shader_fixture.gltf"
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
	_check("world loads cleanly", r.root != null)
	var wall_a := r.root.find_child("WallA", true, false) as MeshInstance3D
	var wall_b := r.root.find_child("WallB", true, false) as MeshInstance3D
	var mat_a := wall_a.mesh.surface_get_material(0)
	var mat_b := wall_b.mesh.surface_get_material(0)
	_check("RockWall converted to ShaderMaterial", mat_a is ShaderMaterial, str(mat_a))
	_check("shared surface reuses same ShaderMaterial", mat_a == mat_b)
	if mat_a is ShaderMaterial:
		var sm := mat_a as ShaderMaterial
		var t_alb := sm.get_shader_parameter("tex_albedo") as Texture2D
		var t_nrm := sm.get_shader_parameter("tex_normal") as Texture2D
		var t_orm := sm.get_shader_parameter("tex_orm") as Texture2D
		_check("albedo texture wired and mipmapped", t_alb != null and t_alb.get_image().has_mipmaps())
		_check("normal texture wired and mipmapped", t_nrm != null and t_nrm.get_image().has_mipmaps())
		_check("ORM+curvature texture wired and mipmapped", t_orm != null and t_orm.get_image().has_mipmaps())
		_check("micro_scale parameter applied", absf(float(sm.get_shader_parameter("micro_scale")) - 20.0) < 1e-4)
		_check("micro_normal_strength parameter applied", absf(float(sm.get_shader_parameter("micro_normal_strength")) - 0.45) < 1e-4)
	if mat_a is ShaderMaterial:
		var sm2 := mat_a as ShaderMaterial
		var t_micro := sm2.get_shader_parameter("tex_micro") as Texture2D
		_check("micro normal texture wired and mipmapped", t_micro != null and t_micro.get_image().has_mipmaps())
		_check("micro normal switched on with its tile and strength", bool(sm2.get_shader_parameter("use_micro_tex"))
			and absf(float(sm2.get_shader_parameter("micro_tile")) - 0.4) < 1e-4 and absf(float(sm2.get_shader_parameter("micro_tile_strength")) - 0.6) < 1e-4)
		_check("no emission texture: nothing in the rock glows", sm2.get_shader_parameter("tex_emissive") == null)
	var mat_warns := []
	for w in r.placement.warnings:
		if "RockWall" in str(w):
			mat_warns.append(w)
	_check("no spurious unused-material warning for RockWall", mat_warns.is_empty(), str(mat_warns))
	print("rock_shader: %d failure(s)" % fails)
	quit(fails)
