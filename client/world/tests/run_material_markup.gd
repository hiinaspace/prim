extends SceneTree
## `PRIM_world.materials` markup (docs/PRIM_WORLD.md): per-material Godot features a glTF cannot express, mapped onto built-in StandardMaterial3D
## only. A material named in the markup gets a detail layer (a tiling normal, optionally a multiplied albedo, on UV2), an albedo gain and a
## clearcoat; a material not named is left as imported; naming a material that is absent warns.
##   godot --headless --path client --script res://world/tests/run_material_markup.gd
const PrimWorld := preload("res://world/prim_world.gd")
var fails := 0


func _png(c: Color) -> String:
	var img := Image.create(4, 4, false, Image.FORMAT_RGB8)
	img.fill(c)
	return "data:image/png;base64," + Marshalls.raw_to_base64(img.save_png_to_buffer())


func _world(markup) -> String:
	var pos := PackedFloat32Array([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0])
	var uv := PackedFloat32Array([0, 0, 1, 0, 1, 1, 0, 1])
	var uv2 := PackedFloat32Array([0, 0, 3, 0, 3, 3, 0, 3])
	var idx := PackedInt32Array([0, 1, 2, 0, 2, 3])
	var buf := PackedByteArray()
	buf.append_array(pos.to_byte_array())
	buf.append_array(uv.to_byte_array())
	buf.append_array(uv2.to_byte_array())
	var ib := PackedByteArray()
	for i in idx:
		ib.append(i & 255)
		ib.append(i >> 8)
	buf.append_array(ib)
	var ext := {"version": 1, "environment": {"ambient": [0.1, 0.1, 0.1]}}
	if markup != null:
		ext["materials"] = markup
	var j := {"asset": {"version": "2.0"}, "extensionsUsed": ["PRIM_world"], "extensions": {"PRIM_world": ext},
		"scene": 0, "scenes": [{"nodes": [0, 1, 2, 3]}],
		"nodes": [{"name": "Quad", "mesh": 0},
			{"name": "Screen", "translation": [0, 1.8, -5.95], "extensions": {"PRIM_world": {"role": "screen", "width": 4.0, "height": 2.25}}},
			{"name": "Spawn", "extensions": {"PRIM_world": {"role": "spawn"}}},
			{"name": "Other", "mesh": 1}],
		"meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1, "TEXCOORD_1": 2}, "indices": 3, "material": 0}]},
			{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 3, "material": 1}]}],
		"materials": [
			{"name": "Rock", "pbrMetallicRoughness": {"baseColorFactor": [0.5, 0.5, 0.5, 1], "baseColorTexture": {"index": 1}, "roughnessFactor": 1.0},
				"normalTexture": {"index": 0, "texCoord": 1}},
			{"name": "Plain", "pbrMetallicRoughness": {"baseColorFactor": [0.2, 0.3, 0.4, 1]}}],
		"textures": [{"source": 0}, {"source": 1}, {"source": 2}],
		"images": [{"uri": _png(Color(0.5, 0.5, 1.0))}, {"uri": _png(Color(0.4, 0.4, 0.4))}, {"uri": _png(Color(0.8, 0.2, 0.2))}],
		"accessors": [
			{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
			{"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2"},
			{"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC2"},
			{"bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR"}],
		"bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48}, {"buffer": 0, "byteOffset": 48, "byteLength": 32},
			{"buffer": 0, "byteOffset": 80, "byteLength": 32}, {"buffer": 0, "byteOffset": 112, "byteLength": 12}],
		"buffers": [{"byteLength": buf.size(), "uri": "data:application/octet-stream;base64," + Marshalls.raw_to_base64(buf)}]}
	var path := "user://material_markup_%d.gltf" % (0 if markup == null else 1)
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_string(JSON.stringify(j))
	f.close()
	return ProjectSettings.globalize_path(path)


func _mat(root: Node, node: String) -> BaseMaterial3D:
	var mi := root.find_child(node, true, false) as MeshInstance3D
	return mi.mesh.surface_get_material(0) as BaseMaterial3D


func _init() -> void:
	var r := PrimWorld.load_file(_world({
		"Rock": {"detail": {"uv": 1, "normal": "normalTexture", "albedo": 2}, "albedo_gain": 1.25, "clearcoat": 0.8, "clearcoat_roughness": 0.05},
		"Missing": {"clearcoat": 1.0}}))
	check("world loads", r.root != null)
	var rock := _mat(r.root, "Quad")
	check("Rock keeps a material", rock != null)
	check("detail layer on", rock.detail_enabled)
	check("detail UVs are the second set (TEXCOORD_1)", rock.detail_uv_layer == BaseMaterial3D.DETAIL_UV_2)
	check("the glTF normal texture became the detail normal", rock.detail_normal != null)
	check("main normal map removed (it was the detail's)", rock.normal_texture == null and not rock.normal_enabled)
	check("detail albedo is glTF texture 2 (red)", rock.detail_albedo != null and rock.detail_albedo.get_image().get_pixel(0, 0).r > 0.7)
	check("detail albedo multiplies", rock.detail_blend_mode == BaseMaterial3D.BLEND_MODE_MUL)
	check("albedo gain applied to the colour factor", absf(rock.albedo_color.srgb_to_linear().r - 0.625) < 0.01, str(rock.albedo_color))
	check("clearcoat on, with its roughness", rock.clearcoat_enabled and absf(rock.clearcoat - 0.8) < 1e-4 and absf(rock.clearcoat_roughness - 0.05) < 1e-4)
	check("second UV set reaches the mesh", (((r.root.find_child("Quad", true, false) as MeshInstance3D).mesh as ArrayMesh).surface_get_arrays(0)[Mesh.ARRAY_TEX_UV2] as PackedVector2Array).size() == 4)
	var plain := _mat(r.root, "Other")
	check("unnamed material untouched", not plain.detail_enabled and not plain.clearcoat_enabled and plain.detail_albedo == null)
	var warned := false
	for w in r.placement.warnings:
		if "Missing" in str(w):
			warned = true
	check("markup naming an absent material warns", warned, str(r.placement.warnings))
	var r2 := PrimWorld.load_file(_world(null))
	var rock2 := _mat(r2.root, "Quad")
	check("no markup: nothing changed", not rock2.detail_enabled and rock2.normal_texture != null and not rock2.clearcoat_enabled)
	print("material_markup: %d failure(s)" % fails)
	quit(fails)


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail if not ok else ""])
	if not ok:
		fails += 1
