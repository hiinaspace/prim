extends RefCounted
## Loads a PRIM_world glTF (docs/PRIM_WORLD.md) and reports where the screen, speakers and
## spawn point are. `load_file` builds the scene; `place` is pure (scene in, placement out)
## so the golden test can run it on a fixture.

const TONEMAPS := {"linear": Environment.TONE_MAPPER_LINEAR, "reinhard": Environment.TONE_MAPPER_REINHARDT,
	"filmic": Environment.TONE_MAPPER_FILMIC, "aces": Environment.TONE_MAPPER_ACES, "agx": Environment.TONE_MAPPER_AGX}
const GROUP_SCREEN := "prim_screen"
const GROUP_SPEAKER := "prim_speaker"
const GROUP_SPAWN := "prim_spawn"
const GROUP_VIDEO_PANEL := "prim_video_panel"

const Extension := preload("res://world/prim_world_extension.gd")
const RockShader := preload("res://world/rock_shader.gd")
static var _ext: GLTFDocumentExtension


## Registers the PRIM_world extension, once. Call it on the main thread before loading on a thread.
static func ensure_extension() -> void:
	if _ext == null:
		_ext = Extension.new()
		GLTFDocument.register_gltf_document_extension(_ext)


## Local catalog options for a loaded world (world_catalog.gd, not part of the glTF): `hide` is node names to hide,
## `shader_params` is {name: value} set on every ShaderMaterial the world uses (a variant of one file).
static func apply_options(root: Node, entry: Dictionary) -> void:
	for n in entry.get("hide", []):
		var node := root.find_child(str(n), true, false)
		if node is Node3D:
			(node as Node3D).visible = false
	var params: Dictionary = entry.get("shader_params", {})
	if params.is_empty():
		return
	var seen := {}
	for mi in root.find_children("*", "MeshInstance3D", true, false):
		var mesh: Mesh = (mi as MeshInstance3D).mesh
		if mesh == null:
			continue
		for i in mesh.get_surface_count():
			var m := mesh.surface_get_material(i) as ShaderMaterial
			if m != null and not seen.has(m):
				seen[m] = true
				for k in params:
					m.set_shader_parameter(k, params[k])


## Returns {root: Node3D, placement: Dictionary}; root is null and placement empty on failure.
static func load_file(path: String) -> Dictionary:
	ensure_extension()
	var doc := GLTFDocument.new()
	var state := GLTFState.new()
	var err := doc.append_from_file(path, state)
	if err != OK:
		push_error("PrimWorld: cannot read %s (error %d)" % [path, err])
		return {"root": null, "placement": {}}
	var root: Node = doc.generate_scene(state)
	if root == null:
		return {"root": null, "placement": {}}
	var placement := place(root)
	_apply(root, placement)
	return {"root": root, "placement": placement}


## The world file a developer asked for: `--world PATH` (user args) beats $PRIM_WORLD; "" means the default room.
static func requested_path(cli: PackedStringArray, env: String) -> String:
	var i := cli.find("--world")
	if i >= 0 and i + 1 < cli.size():
		return cli[i + 1]
	return env.strip_edges()


## load_file(requested) when one was asked for, else (or when it is missing or does not load) load_file(default_path).
## Adds `used` (the path actually loaded) and `fallback_reason` ("" when nothing went wrong). Local dev option only.
static func load_requested(requested: String, default_path: String) -> Dictionary:
	var reason := ""
	if requested != "":
		if not FileAccess.file_exists(requested):
			reason = "--world/PRIM_WORLD file not found: %s" % requested
		else:
			var r := load_file(requested)
			if r.root != null:
				r["used"] = requested
				r["fallback_reason"] = ""
				return r
			reason = "--world/PRIM_WORLD file is not a loadable glTF: %s" % requested
		push_warning("PrimWorld: %s; using the default room %s" % [reason, default_path])
		print("PrimWorld: %s; using the default room %s" % [reason, default_path])
	var d := load_file(default_path)
	d["used"] = default_path
	d["fallback_reason"] = reason
	return d


## Placement dictionary, world space relative to `root`:
## {version, screen: {path, pos, basis_z, size}|null, speakers: [{path, channel, pos}],
##  spawn: {path, pos, yaw}|null, video_panel: {path, pos, normal, width}|null (the marker is the panel's centre, +Z toward the
##  viewers; width in metres, 0 = the client's default), environment: {...}, scale_marks: {...}, warnings: [String]}
static func place(root: Node3D) -> Dictionary:
	var out := {"version": 0, "screen": null, "speakers": [], "spawn": null, "video_panel": null,
		"environment": {}, "scale_marks": {}, "warnings": []}
	var rootmeta: Dictionary = root.get_meta("prim_world_root", {})
	out.version = int(rootmeta.get("version", 0))
	out.environment = rootmeta.get("environment", {})
	out.scale_marks = rootmeta.get("scale_marks", {})
	if out.version != 1:
		out.warnings.append("PRIM_world version %s, expected 1" % out.version)
	_walk(root, root, Transform3D.IDENTITY, out)
	if out.screen == null:
		out.warnings.append("no screen node")
	if out.spawn == null:
		out.warnings.append("no spawn node")
	if (out.speakers as Array).size() < 2:
		out.warnings.append("fewer than two speakers")
	(out.speakers as Array).sort_custom(func(a, b): return str(a.channel) < str(b.channel))
	return out


static func _walk(root: Node3D, n: Node, xf: Transform3D, out: Dictionary) -> void:
	for c in n.get_children():
		if not c is Node3D:
			continue
		var cxf: Transform3D = xf * (c as Node3D).transform
		var m = c.get_meta("prim_world") if c.has_meta("prim_world") else null
		if m is Dictionary:
			var path := str(root.get_path_to(c))
			match str(m.get("role", "")):
				"screen":
					if out.screen != null:
						out.warnings.append("second screen %s ignored" % path)
					else:
						out.screen = {"path": path, "pos": cxf.origin, "normal": cxf.basis.z.normalized(),
							"size": Vector2(float(m.get("width", 0)), float(m.get("height", 0))),
							"light": m.get("light", null)}
				"video_panel":
					if out.video_panel != null:
						out.warnings.append("second video_panel %s ignored" % path)
					else:
						out.video_panel = {"path": path, "pos": cxf.origin, "normal": cxf.basis.z.normalized(), "width": float(m.get("width", 0))}
				"speaker":
					out.speakers.append({"path": path, "channel": str(m.get("channel", "")), "pos": cxf.origin})
				"spawn":
					if out.spawn != null:
						out.warnings.append("second spawn %s ignored" % path)
					else:
						# yaw of -Z (the facing direction), radians, 0 = looking down -Z
						out.spawn = {"path": path, "pos": cxf.origin, "yaw": cxf.basis.get_euler().y}
				var other:
					out.warnings.append("unknown role '%s' on %s" % [other, path])
		_walk(root, c, cxf, out)


## Applies loader policy to the scene: groups for roles, environment, directional shadows.
static func _apply(root: Node3D, placement: Dictionary) -> void:
	for key in ["screen", "spawn", "video_panel"]:
		if placement[key] != null:
			root.get_node(placement[key].path).add_to_group({"screen": GROUP_SCREEN, "spawn": GROUP_SPAWN, "video_panel": GROUP_VIDEO_PANEL}[key])
	for s in placement.speakers:
		root.get_node(s.path).add_to_group(GROUP_SPEAKER)
	var env: Dictionary = placement.environment
	if not env.is_empty():
		var sky_mat := ProceduralSkyMaterial.new()
		sky_mat.sky_horizon_color = _color(env.get("sky_horizon"), sky_mat.sky_horizon_color)
		sky_mat.ground_horizon_color = _color(env.get("ground_horizon"), sky_mat.ground_horizon_color)
		var sky := Sky.new()
		sky.sky_material = sky_mat
		var e := Environment.new()
		e.background_mode = Environment.BG_SKY
		e.sky = sky
		e.tonemap_mode = TONEMAPS.get(str(env.get("tonemap", "linear")), Environment.TONE_MAPPER_LINEAR)
		e.glow_enabled = bool(env.get("glow", false))
		if env.has("ambient"): # a flat ambient light instead of the sky's: neutral in a closed room
			e.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
			e.ambient_light_color = _color(env.get("ambient"), Color.GRAY)
			e.ambient_light_energy = float(env.get("ambient_energy", 1.0))
		var we := WorldEnvironment.new()
		we.name = "WorldEnvironment"
		we.environment = e
		root.add_child(we)
		e.ssr_enabled = bool(env.get("ssr", false)) # opt-in: screen-space reflections cost GPU time (Forward+ only)
		if e.ssr_enabled:
			e.ssr_max_steps = 64
			e.ssr_fade_in = 0.1
			e.ssr_fade_out = 2.0
			e.ssr_depth_tolerance = 0.3
	if placement.screen != null:
		var warn := ensure_screen_uvs(root.get_node(placement.screen.path))
		if warn != "":
			(placement.warnings as Array).append(warn)
	if placement.screen != null and placement.screen.get("light") is Dictionary:
		add_screen_light(root.get_node(placement.screen.path) as Node3D, placement.screen)
	var shadows := bool(env.get("shadows", true))
	for l in root.find_children("*", "DirectionalLight3D", true, false):
		(l as DirectionalLight3D).shadow_enabled = shadows # glTF has no shadow flag
	var mats = rootmeta_materials(root)
	if mats is Dictionary and not (mats as Dictionary).is_empty():
		for w in apply_material_markup(root, mats, root.get_meta("prim_world_textures", [])):
			(placement.warnings as Array).append(w)
	_filter_textures(root)


static func rootmeta_materials(root: Node) -> Variant:
	var rm: Dictionary = root.get_meta("prim_world_root", {})
	return rm.get("materials", null)


## `PRIM_world.materials` (docs/PRIM_WORLD.md): {material name: {detail: {uv, normal, albedo, albedo_gain, blend}, clearcoat, clearcoat_roughness}}.
## Maps glTF-inexpressible features onto built-in StandardMaterial3D settings only. Returns warnings (a named material that no mesh uses).
static func apply_material_markup(root: Node, markup: Dictionary, textures: Array) -> Array:
	var seen := {}
	var shader_replacements := {}
	var mip_done := {}
	for mi in root.find_children("*", "MeshInstance3D", true, false):
		var mesh: Mesh = (mi as MeshInstance3D).mesh
		if mesh == null:
			continue
		for i in mesh.get_surface_count():
			var raw_mat := mesh.surface_get_material(i)
			if shader_replacements.has(raw_mat):
				mesh.surface_set_material(i, shader_replacements[raw_mat])
				continue
			var m := raw_mat as BaseMaterial3D
			if m == null or seen.has(m) or not markup.has(m.resource_name):
				continue
			seen[m] = true
			var cfg = markup[m.resource_name]
			if cfg is Dictionary and str(cfg.get("shader", "")) in ["rock_fracture", "filigree_sdf"]:
				var sm := RockShader.from_standard_material(m, cfg, func(t, nm): return _mipped(t, mip_done, nm))
				shader_replacements[m] = sm
				mesh.surface_set_material(i, sm)
			else:
				_configure_material(m, cfg, textures)
	var warns := []
	for name in markup:
		if not _has_material(seen, name):
			warns.append("materials markup names '%s', which no mesh uses" % name)
	return warns


static func _has_material(seen: Dictionary, name: String) -> bool:
	for m in seen:
		if (m as Material).resource_name == name:
			return true
	return false


static func _configure_material(m: BaseMaterial3D, cfg, textures: Array) -> void:
	if not cfg is Dictionary:
		return
	var d = cfg.get("detail", null)
	if d is Dictionary:
		var n = d.get("normal", null)
		if n is String and n == "normalTexture":
			m.detail_normal = m.normal_texture # the glTF normal texture is the detail's (its TEXCOORD_1 tiles; Godot reads it on UV1, so move it)
			m.normal_texture = null
			m.normal_enabled = false
		elif n != null and int(n) >= 0 and int(n) < textures.size():
			m.detail_normal = textures[int(n)]
		var a = d.get("albedo", null)
		if a != null and int(a) >= 0 and int(a) < textures.size():
			m.detail_albedo = textures[int(a)]
		m.detail_uv_layer = BaseMaterial3D.DETAIL_UV_2 if int(d.get("uv", 1)) == 1 else BaseMaterial3D.DETAIL_UV_1
		m.detail_blend_mode = {"mix": BaseMaterial3D.BLEND_MODE_MIX, "add": BaseMaterial3D.BLEND_MODE_ADD,
			"sub": BaseMaterial3D.BLEND_MODE_SUB, "mul": BaseMaterial3D.BLEND_MODE_MUL}.get(str(d.get("blend", "mul")), BaseMaterial3D.BLEND_MODE_MUL)
		m.detail_enabled = true
	var gain := float(cfg.get("albedo_gain", 1.0))
	if gain != 1.0:
		var lin := m.albedo_color.srgb_to_linear()
		m.albedo_color = Color(lin.r * gain, lin.g * gain, lin.b * gain, lin.a).linear_to_srgb()
	if cfg.has("clearcoat"):
		m.clearcoat_enabled = float(cfg.clearcoat) > 0.0
		m.clearcoat = float(cfg.clearcoat)
		m.clearcoat_roughness = float(cfg.get("clearcoat_roughness", 0.5))


## The screen's mesh needs texture coordinates: the film is a texture on it, and a quad with none samples one texel at (0, 0), so the whole
## screen shows a single colour (while the screen light, which has its own mapping, shows the moving picture). A surface without UV0 gets
## the screen's own: u runs left to right and v top to bottom over the surface's extent in the screen plane (local X and Y, the screen
## faces +Z), the way the greybox quad is authored. Returns a warning text when it had to do this ("" when the mesh was fine).
static func ensure_screen_uvs(node: Node) -> String:
	if not node is MeshInstance3D or (node as MeshInstance3D).mesh == null:
		return ""
	var mi := node as MeshInstance3D
	var src: Mesh = mi.mesh
	var missing := false
	for i in src.get_surface_count():
		var tex = src.surface_get_arrays(i)[Mesh.ARRAY_TEX_UV]
		if not (tex is PackedVector2Array) or (tex as PackedVector2Array).is_empty():
			missing = true
	if not missing:
		return ""
	var out := ArrayMesh.new()
	out.resource_name = src.resource_name
	for i in src.get_surface_count():
		var arrays: Array = src.surface_get_arrays(i)
		var tex = arrays[Mesh.ARRAY_TEX_UV]
		if not (tex is PackedVector2Array) or (tex as PackedVector2Array).is_empty():
			var verts: PackedVector3Array = arrays[Mesh.ARRAY_VERTEX]
			var lo := Vector2(INF, INF)
			var hi := Vector2(-INF, -INF)
			for v in verts:
				lo = Vector2(minf(lo.x, v.x), minf(lo.y, v.y))
				hi = Vector2(maxf(hi.x, v.x), maxf(hi.y, v.y))
			var span := Vector2(maxf(hi.x - lo.x, 1e-6), maxf(hi.y - lo.y, 1e-6))
			var uv := PackedVector2Array()
			uv.resize(verts.size())
			for j in verts.size():
				uv[j] = Vector2((verts[j].x - lo.x) / span.x, 1.0 - (verts[j].y - lo.y) / span.y)
			arrays[Mesh.ARRAY_TEX_UV] = uv
		out.add_surface_from_arrays(src.surface_get_primitive_type(i), arrays)
		out.surface_set_material(out.get_surface_count() - 1, src.surface_get_material(i))
		out.surface_set_name(out.get_surface_count() - 1, src.surface_get_name(i))
	mi.mesh = out
	return "screen mesh %s has no texture coordinates; mapped the film over its extent" % mi.name


## Optional `light` on the screen role ({energy, range}): an AreaLight3D the size of the screen, facing the room (the screen quad faces +Z, a
## light emits down -Z, so it is turned half a turn). room_video.gd sets its area_texture to the video, so the film's light and colour reach the room.
static func add_screen_light(screen_node: Node3D, screen: Dictionary) -> AreaLight3D:
	var cfg: Dictionary = screen.light
	var l := AreaLight3D.new()
	l.name = "ScreenLight"
	l.area_size = screen.size
	l.area_range = float(cfg.get("range", 12.0))
	l.light_energy = float(cfg.get("energy", 1.0))
	l.rotation = Vector3(0, PI, 0)
	l.position = Vector3(0, 0, 0.02)
	screen_node.add_child(l)
	return l


## Mipmaps and anisotropic filtering on every albedo texture, so thin lines (a metre grid) fade
## with distance instead of shimmering, on a desktop window and more so in a headset.
static func _filter_textures(root: Node) -> void:
	var done := {}
	for mi in root.find_children("*", "MeshInstance3D", true, false):
		var mesh: Mesh = (mi as MeshInstance3D).mesh
		if mesh == null:
			continue
		for i in mesh.get_surface_count():
			var m := mesh.surface_get_material(i) as BaseMaterial3D
			if m == null:
				continue
			m.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR_WITH_MIPMAPS_ANISOTROPIC
			m.albedo_texture = _mipped(m.albedo_texture, done, false)
			if m.detail_enabled: # a tiling detail set at ~1000 texels/m aliases without mips
				m.detail_albedo = _mipped(m.detail_albedo, done, false)
				m.detail_normal = _mipped(m.detail_normal, done, true)


static func _mipped(t: Texture2D, done: Dictionary, normal_map: bool) -> Texture2D:
	if t == null:
		return null
	if not done.has(t):
		var img := t.get_image()
		if img != null and not img.has_mipmaps():
			img = img.duplicate()
			img.generate_mipmaps(normal_map)
			done[t] = ImageTexture.create_from_image(img)
		else:
			done[t] = t
	return done[t]


static func _color(v, fallback: Color) -> Color:
	if v is Array and v.size() >= 3:
		return Color(float(v[0]), float(v[1]), float(v[2]))
	return fallback
