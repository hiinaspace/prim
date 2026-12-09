extends RefCounted
## Toon materials for a local avatar: the avatar's sidecar JSON (lilToon material values written beside the VRM)
## -> liltoon-godot ShaderMaterials, replacing the VRM's own (MToon) materials on every mesh surface.
## From the avatar probe's "candidate" path (prim-avatar-probe, godot/scripts/candidate.gd, SSIM .99 against Unity).
## Property mapping follows liltoon-godot's unity_material_importer.gd (floats, colors, <tex>_ST, <tex>_Used,
## cutout render priority, outline as next_pass), but reads the sidecar instead of a .mat file.
## Textures are read from `raw_dir` (the sidecar's "file" paths are relative to it). Nothing here is the avatar's data.

const Guard := preload("res://avatar/avatar_guard.gd")
const Classifier := preload("res://addons/liltoon_godot/importer/liltoon_classifier.gd")

var sidecar: Dictionary
var raw_dir: String
var tex_cache: Dictionary = {}
var report: Dictionary = {"matched": [], "unmatched_vrm_materials": [], "unused_sidecar_materials": [],
	"unsupported_flags": {}, "cull": {}, "unknown_shader_names": [], "missing_texture_files": [], "skipped_textures": 0, "skipped_by_reason": {}}
var decoded_total := 0 # bytes of textures decoded so far (see Guard.MAX_DECODED_TOTAL)

func _init(p_sidecar: Dictionary, p_raw_dir: String) -> void:
	sidecar = p_sidecar
	raw_dir = p_raw_dir

static func classify_name(shader_name: String) -> Dictionary:
	# lilToon 2.x: the inspector swaps between Hidden/lilToon* shaders. Mode and outline come from the name.
	var n := shader_name
	var recognized := n.contains("lilToon") and not (n.contains("Fur") or n.contains("Refraction") or n.contains("Gem") or n.contains("Overlay") or n.contains("Multi") or n.contains("Tessellation"))
	var mode := "opaque"
	if n.contains("Cutout"):
		mode = "cutout"
	elif n.contains("Transparent") or n.contains("Trans"):
		mode = "transparent"
	return {"recognized": recognized, "shader_name": n, "render_mode": mode,
		"has_outline": n.contains("Outline"), "is_lite": n.contains("Lite")}

func _strip(n: String) -> String:
	var s := n
	for suf in [" (Instance)", " (Clone)"]:
		if s.ends_with(suf):
			s = s.substr(0, s.length() - suf.length())
	return s

func _find_sidecar_mat(vrm_name: String) -> Variant:
	var want := _strip(vrm_name)
	for m in sidecar["materials"]:
		if m["key"] == want:
			return m
	# VRM exporter may uniquify names ("name.001", "name_1")
	for m in sidecar["materials"]:
		if want.begins_with(m["key"]) and want.length() - m["key"].length() <= 4:
			return m
	return null

func _skip_tex(rel: String, why: String) -> Texture2D:
	# Only a count and a fixed reason are logged: the file name comes from the owner's files.
	report["skipped_textures"] += 1
	report["skipped_by_reason"][why] = int(report["skipped_by_reason"].get(why, 0)) + 1
	report["missing_texture_files"].append(rel)
	tex_cache[rel] = null
	push_warning("avatar: a texture named by the sidecar was skipped (%s)" % why)
	return null


func _load_tex(rel: String) -> Texture2D:
	if tex_cache.has(rel):
		return tex_cache[rel]
	if tex_cache.size() >= Guard.MAX_TEXTURES:
		return _skip_tex(rel, "too many textures")
	var p := Guard.contained(raw_dir, rel)
	if p == "":
		return _skip_tex(rel, "outside the avatar folder")
	var why := Guard.file_problem(p, Guard.MAX_TEXTURE_FILE_BYTES)
	if why != "":
		return _skip_tex(rel, why)
	var bytes := FileAccess.get_file_as_bytes(p)
	var info := Guard.image_info(bytes, p.get_extension().to_lower())
	if info.is_empty():
		return _skip_tex(rel, "format not supported")
	var w: int = info["w"]
	var h: int = info["h"]
	if w <= 0 or h <= 0 or w > Guard.MAX_TEXTURE_SIDE or h > Guard.MAX_TEXTURE_SIDE or w * h > Guard.MAX_TEXTURE_PIXELS:
		return _skip_tex(rel, "too large")
	var cost := w * h * 4 * 4 / 3
	if decoded_total + cost > Guard.MAX_DECODED_TOTAL:
		return _skip_tex(rel, "too much memory together")
	var img := Guard.decode(bytes, info["fmt"])
	if img == null or img.get_width() != w or img.get_height() != h:
		return _skip_tex(rel, "cannot decode")
	decoded_total += cost
	if not img.is_compressed() and not img.has_mipmaps():
		img.generate_mipmaps()
	var t := ImageTexture.create_from_image(img)
	tex_cache[rel] = t
	return t

func _uniform_types(sh: Shader) -> Dictionary:
	var d := {}
	for u in sh.get_shader_uniform_list(false):
		d[u["name"]] = u["type"]
	return d

func _setp(mat: ShaderMaterial, types: Dictionary, name: String, value: Variant) -> bool:
	if not types.has(name):
		return false
	match types[name]:
		TYPE_FLOAT:
			mat.set_shader_parameter(name, float(value))
		TYPE_INT:
			mat.set_shader_parameter(name, int(value))
		TYPE_BOOL:
			mat.set_shader_parameter(name, float(value) != 0.0)
		TYPE_COLOR:
			var a: Array = value
			mat.set_shader_parameter(name, Color(a[0], a[1], a[2], a[3]))
		TYPE_VECTOR4:
			var a2: Array = value
			mat.set_shader_parameter(name, Vector4(a2[0], a2[1], a2[2], a2[3]))
		_:
			return false
	return true

func build(sm: Dictionary) -> ShaderMaterial:
	var floats: Dictionary = sm["floats"]
	var cls := classify_name(sm["shader"])
	if not cls["recognized"]:
		report["unknown_shader_names"].append(sm["shader"])
	var parsed := {"floats": floats}
	var variant: Dictionary = Classifier.resolve_variant(cls, parsed)
	var shader: Shader = load(Classifier.resolve_shader_path(variant["variant"], variant["cull_off"]))
	var mat := ShaderMaterial.new()
	mat.shader = shader
	mat.resource_name = sm["key"]
	# lilToon _Cull 0 Off / 1 Front / 2 Back -> liltoon-godot shader variant (cull_disabled / cull_back); Front has no variant (unused by Sana)
	var cull_v := int(floats.get("_Cull", 2))
	report["cull"][sm["key"]] = {"_Cull": cull_v, "godot_cull_mode": ["cull_disabled", "UNSUPPORTED cull_front", "cull_back"][clampi(cull_v, 0, 2)],
		"_OutlineCull": int(floats.get("_OutlineCull", 1)), "outline_pass": "cull_front (inverted hull)" if variant["outline"] else "none"}
	if cull_v == 1:
		push_warning("avatar: a material in the sidecar uses front-face culling, which is not supported")
	mat.render_priority = -10 if variant["variant"] == "cutout" else 0
	var mats: Array = [mat]
	if variant["outline"]:
		var osh: Shader = load(Classifier.resolve_outline_shader_path(variant["cull_off"]))
		var om := ShaderMaterial.new()
		om.shader = osh
		om.resource_name = sm["key"] + "_Outline"
		om.render_priority = mat.render_priority
		mat.next_pass = om
		mats.append(om)
	var consumed := {}
	for m in mats:
		var types := _uniform_types((m as ShaderMaterial).shader)
		for k in floats:
			if _setp(m, types, k, floats[k]):
				consumed[k] = true
		for k in sm["colors"]:
			if _setp(m, types, k, sm["colors"][k]):
				consumed[k] = true
		for k in sm["vectors"]:
			if _setp(m, types, k, sm["vectors"][k]):
				consumed[k] = true
		for tn in sm["textures"]:
			var td: Dictionary = sm["textures"][tn]
			var sc: Array = td["scale"]
			var of: Array = td["offset"]
			_setp(m, types, tn + "_ST", [sc[0], sc[1], of[0], of[1]])
			var has_tex = td["texture"] != null
			if types.has(tn + "_Used"):
				m.set_shader_parameter(tn + "_Used", 1.0 if has_tex else 0.0)
			if has_tex and td["texture"].get("file") != null and types.has(tn):
				var t := _load_tex(td["texture"]["file"])
				if t != null:
					m.set_shader_parameter(tn, t)
					consumed[tn] = true
	# features switched on in Unity but absent from the Godot shader (_Use*, nonzero)
	var unsup: Array = []
	for k in floats:
		if (k as String).begins_with("_Use") and float(floats[k]) != 0.0 and not consumed.has(k):
			unsup.append(k)
	for tn in sm["textures"]:
		if sm["textures"][tn]["texture"] != null and not consumed.has(tn):
			unsup.append("tex:" + tn)
	report["unsupported_flags"][sm["key"]] = unsup
	mat.set_meta("liltoon_variant", variant)
	mat.set_meta("liltoon_sidecar_key", sm["key"])
	return mat

# Replace materials on every MeshInstance3D surface; returns number replaced.
func apply(model: Node3D) -> int:
	var cache := {}
	var meshes: Array = []
	_collect(model, meshes)
	var used := {}
	var n := 0
	for mi: MeshInstance3D in meshes:
		if mi.mesh == null:
			continue
		for s in range(mi.mesh.get_surface_count()):
			var orig := mi.get_active_material(s)
			var nm: String = orig.resource_name if orig != null else ""
			var sm = _find_sidecar_mat(nm)
			if sm == null:
				if not report["unmatched_vrm_materials"].has(nm):
					report["unmatched_vrm_materials"].append(nm)
				continue
			if not cache.has(sm["key"]):
				cache[sm["key"]] = build(sm)
				report["matched"].append({"vrm": nm, "sidecar": sm["key"], "shader": sm["shader"], "variant": (cache[sm["key"]].get_meta("liltoon_variant"))})
			mi.set_surface_override_material(s, cache[sm["key"]])
			used[sm["key"]] = true
			n += 1
	for sm in sidecar["materials"]:
		if not used.has(sm["key"]):
			report["unused_sidecar_materials"].append(sm["key"])
	return n

func _collect(n: Node, out: Array) -> void:
	if n is MeshInstance3D:
		out.append(n)
	for c in n.get_children():
		_collect(c, out)
