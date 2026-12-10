extends SceneTree
## Unit test: a screen quad authored without TEXCOORD_0 gets texture coordinates over its extent (one flat colour otherwise).
##   godot --headless --path client --script res://world/tests/run_screen_uv.gd
const PrimWorld := preload("res://world/prim_world.gd")
var fails := 0


func _fixture(name: String, with_uv: bool) -> String:
	var pos := PackedFloat32Array([-2, -1.125, 0, 2, -1.125, 0, 2, 1.125, 0, -2, 1.125, 0])
	var nrm := PackedFloat32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1])
	var uv := PackedFloat32Array([0, 1, 1, 1, 1, 0, 0, 0])
	var buf := PackedByteArray()
	buf.append_array(pos.to_byte_array())
	buf.append_array(nrm.to_byte_array())
	buf.append_array(uv.to_byte_array())
	for i in [0, 1, 2, 0, 2, 3]:
		buf.append(i)
		buf.append(0)
	var attrs := {"POSITION": 0, "NORMAL": 1}
	if with_uv:
		attrs["TEXCOORD_0"] = 2
	var j := {
		"asset": {"version": "2.0"},
		"extensionsUsed": ["PRIM_world"],
		"extensions": {"PRIM_world": {"version": 1}},
		"scene": 0,
		"scenes": [{"nodes": [0, 1]}],
		"nodes": [
			{"name": "Screen", "mesh": 0, "extensions": {"PRIM_world": {"role": "screen", "width": 4.0, "height": 2.25}}},
			{"name": "Spawn", "extensions": {"PRIM_world": {"role": "spawn"}}},
		],
		"meshes": [{"primitives": [{"attributes": attrs, "indices": 3}]}],
		"accessors": [
			{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-2, -1.125, 0], "max": [2, 1.125, 0]},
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
	var path := "user://" + name + ".gltf"
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_string(JSON.stringify(j))
	f.close()
	return ProjectSettings.globalize_path(path)


func _check(label: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", label, detail if not ok else ""])
	if not ok:
		fails += 1


func _uv_of(root: Node, vert: Vector3) -> Variant:
	var mi := root.find_child("Screen", true, false) as MeshInstance3D
	var arrays := mi.mesh.surface_get_arrays(0)
	var verts: PackedVector3Array = arrays[Mesh.ARRAY_VERTEX]
	var uvs = arrays[Mesh.ARRAY_TEX_UV]
	if not (uvs is PackedVector2Array) or (uvs as PackedVector2Array).size() != verts.size():
		return null
	for i in verts.size():
		if verts[i].is_equal_approx(vert):
			return uvs[i]
	return null


func _warned(r) -> bool:
	for w in r.placement.warnings:
		if "no texture coordinates" in str(w):
			return true
	return false


func _init() -> void:
	var r := PrimWorld.load_file(_fixture("screen_uv_none", false))
	_check("world without screen UVs loads", r.root != null)
	_check("bottom-left maps to (0,1)", _uv_of(r.root, Vector3(-2, -1.125, 0)) == Vector2(0, 1), str(_uv_of(r.root, Vector3(-2, -1.125, 0))))
	_check("top-right maps to (1,0)", _uv_of(r.root, Vector3(2, 1.125, 0)) == Vector2(1, 0), str(_uv_of(r.root, Vector3(2, 1.125, 0))))
	_check("a warning names the missing coordinates", _warned(r))
	var r2 := PrimWorld.load_file(_fixture("screen_uv_has", true))
	_check("authored UVs are kept", _uv_of(r2.root, Vector3(-2, -1.125, 0)) == Vector2(0, 1))
	_check("no warning when authored", not _warned(r2))
	print("screen_uv: %d failure(s)" % fails)
	quit(fails)
