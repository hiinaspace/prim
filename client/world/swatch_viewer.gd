extends Node3D
## Lightweight standalone Godot 4.7 viewer for Prim's procedural fractured-rock wall swatches.
## Runs directly via `worlds/grown-theater/view-swatches.sh` with NO daemon/session/mpv requirement.
##
## Interactive keys:
##   Click window / Tab : Toggle FPS mouse-capture mouselook (Esc releases mouse; Esc again quits)
##   WASD / QE          : Move / fly (Shift = faster)
##   1..5               : Switch rock archetype (when viewing multi-swatch pack)
##   M                  : Cycle shader inspection mode (Full Hybrid -> Macro Bake -> Low-Poly Clay -> AO+Curvature -> World Normals)
##   L                  : Cycle lighting (Film Warm -> Film Cool -> Grazing Raking -> Work Light)
##   V                  : Cycle camera preset
##   F                  : Toggle wireframe
##   H                  : Toggle HUD text
##
## Headless / batch capture:
##   ... -- --world /abs/rock_swatches.glb --stills /abs/out_dir

const PrimWorld := preload("res://world/prim_world.gd")
const RockShader := preload("res://world/rock_shader.gd")

const ARCHETYPES := ["rhombohedral", "tabular", "polyhedral", "equidimensional", "stratified"]
const DEBUG_NAMES := [
	"0: Full Hybrid (High-to-Low Bake + Procedural Micro-Cleavage)",
	"1: High-to-Low Bake Only (No Shader Micro-Detail)",
	"2: Raw Low-Poly Geometry (~14k tris Clay)",
	"3: Baked Volumetric SDF AO (R) + 3D Curvature (B)",
	"4: Final World-Space Normals",
]
const LIGHT_NAMES := ["Film Animated (Simplex Video Proxy)", "Film Warm (Static)", "Film Cool (Static)", "Grazing Raking Probe", "Bright Work Light"]
const ORNAMENT_GROUPS := ["none", "girih_filigree", "muqarnas_ca"]
const ORNAMENT_LABELS := ["0: Pure Cave Rock Only", "1: Girih Vault Ribs + SDF Filigree Webs", "2: Recursive Muqarnas / CA Acoustic Baffles"]
const VIEWS := [
	["graze", Vector3(-1.35, 1.65, -2.05), Vector3(-3.35, 1.72, 0.85), 65.0],
	["closeup", Vector3(-2.32, 1.68, -0.55), Vector3(-3.32, 1.62, 0.22), 60.0],
	["vault", Vector3(-1.45, 1.45, 0.90), Vector3(-3.10, 2.85, -0.55), 68.0],
	["screen", Vector3(0.0, 1.70, 0.80), Vector3(-1.45, 1.72, -5.80), 72.0],
]

const FULL_THEATER_VIEWS := [
	["screen", Vector3(0.0, 1.70, 0.50), Vector3(0.0, 1.80, -5.95), 72.0],
	["graze_left", Vector3(-1.30, 1.68, -2.20), Vector3(-3.95, 1.90, 2.20), 68.0],
	["closeup_wall", Vector3(-2.65, 1.65, 0.55), Vector3(-4.10, 1.65, 0.80), 60.0],
	["back_vault", Vector3(0.0, 1.70, -0.50), Vector3(0.40, 2.45, 6.00), 75.0],
	["floor_reflect", Vector3(0.80, 1.70, 1.50), Vector3(0.80, 0.0, -0.30), 70.0],
]

var active_views: Array = VIEWS
var world_root: Node3D
var swatch_nodes: Dictionary = {}
var ornament_nodes: Dictionary = {}
var rock_materials: Array[ShaderMaterial] = []
var screen_mat: StandardMaterial3D
var screen_light: AreaLight3D
var raking_light: OmniLight3D
var env: Environment
var sun_lights: Array = []

var cam: Camera3D
var hud_panel: PanelContainer
var hud_label: Label
var cur_arch := 0
var cur_orn := 1
var cur_debug := 0
var cur_light := 0
var cur_view := 0
var wireframe := false
var mouse_look := false
var yaw := 0.0
var pitch := 0.0

# Slowly evolving simplex-noise video proxy for realistic dynamic film bounce on rock + floor
var film_noise: FastNoiseLite
var film_img: Image
var film_tex: ImageTexture
var film_time := 0.0
var film_accum := 0.0


func _ready() -> void:
	RenderingServer.set_debug_generate_wireframes(true)
	var uargs := OS.get_cmdline_user_args()
	var world_path := PrimWorld.requested_path(uargs, OS.get_environment("PRIM_WORLD"))
	if world_path == "":
		world_path = ProjectSettings.globalize_path("res://../worlds/grown-theater/swatches/rock_swatches.glb")
	var stills_dir := ""
	var si := uargs.find("--stills")
	if si >= 0 and si + 1 < uargs.size():
		stills_dir = uargs[si + 1]

	var loaded := PrimWorld.load_file(world_path)
	if loaded.root == null:
		push_error("SwatchViewer: failed to load world: %s" % world_path)
		get_tree().quit(2)
		return
	world_root = loaded.root
	add_child(world_root)

	for arch in ARCHETYPES:
		var n := world_root.find_child("Swatch_" + arch, true, false) as Node3D
		if n != null:
			swatch_nodes[arch] = n
	for og in ORNAMENT_GROUPS:
		if og == "none":
			continue
		var onode := world_root.find_child("Ornament_" + og, true, false) as Node3D
		if onode != null:
			ornament_nodes[og] = onode
	for mi in world_root.find_children("*", "MeshInstance3D", true, false):
		var msh: Mesh = (mi as MeshInstance3D).mesh
		if msh == null:
			continue
		for s in msh.get_surface_count():
			var mat := msh.surface_get_material(s)
			if mat is ShaderMaterial and mat.shader == RockShader.get_shader() and not rock_materials.has(mat):
				rock_materials.append(mat)

	film_noise = FastNoiseLite.new()
	film_noise.noise_type = FastNoiseLite.TYPE_SIMPLEX_SMOOTH
	film_noise.fractal_type = FastNoiseLite.FRACTAL_FBM
	film_noise.fractal_octaves = 3
	film_noise.frequency = 0.065
	film_img = Image.create(96, 54, false, Image.FORMAT_RGB8)
	film_tex = ImageTexture.create_from_image(film_img)
	_update_animated_film(0.0)

	var screen_node := get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	screen_mat = StandardMaterial3D.new()
	screen_mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	if screen_node != null:
		screen_node.material_override = screen_mat
		screen_light = screen_node.get_node_or_null("ScreenLight") as AreaLight3D

	raking_light = OmniLight3D.new()
	raking_light.name = "RakingProbeLight"
	raking_light.position = Vector3(-2.75, 2.95, -2.55)
	raking_light.omni_range = 9.0
	raking_light.light_color = Color(1.0, 0.88, 0.74)
	raking_light.light_energy = 0.0
	add_child(raking_light)

	var we := world_root.get_node_or_null("WorldEnvironment") as WorldEnvironment
	if we != null:
		env = we.environment
		env.ssao_enabled = true
		env.ssao_radius = 0.85
		env.ssao_intensity = 2.2
		env.tonemap_mode = Environment.TONE_MAPPER_FILMIC
		env.background_mode = Environment.BG_COLOR
		env.background_color = Color(0.015, 0.016, 0.02)
	sun_lights = world_root.find_children("*", "DirectionalLight3D", true, false)

	cam = Camera3D.new()
	cam.near = 0.03
	cam.far = 60.0
	add_child(cam)
	cam.current = true

	if swatch_nodes.is_empty():
		active_views = FULL_THEATER_VIEWS
	else:
		active_views = VIEWS
	_build_hud()
	if not swatch_nodes.is_empty():
		_set_archetype(0)
	if not ornament_nodes.is_empty():
		_set_ornament(1)
	_set_debug(0)
	_set_lighting(0)
	_apply_view(0)

	if stills_dir != "":
		hud_panel.visible = false
		_run_stills.call_deferred(stills_dir)
	else:
		_set_mouse_capture(true)


func _build_hud() -> void:
	var cl := CanvasLayer.new()
	add_child(cl)
	hud_panel = PanelContainer.new()
	hud_panel.position = Vector2(14, 14)
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.04, 0.05, 0.07, 0.78)
	sb.set_corner_radius_all(6)
	sb.content_margin_left = 12
	sb.content_margin_right = 12
	sb.content_margin_top = 8
	sb.content_margin_bottom = 8
	hud_panel.add_theme_stylebox_override("panel", sb)
	hud_label = Label.new()
	hud_label.add_theme_font_size_override("font_size", 14)
	hud_label.add_theme_color_override("font_color", Color(0.92, 0.93, 0.96))
	hud_panel.add_child(hud_label)
	cl.add_child(hud_panel)


func _update_animated_film(t: float) -> void:
	# Slowly evolving multi-scale simplex-noise cinema proxy (rich color gradients + moving highlights)
	var base_hue := fposmod(0.06 + 0.22 * sin(t * 0.14) + 0.45 * (0.5 + 0.5 * sin(t * 0.065)), 1.0)
	var sat_base := 0.52 + 0.34 * (0.5 + 0.5 * sin(t * 0.19 + 1.2))
	var val_scene := 0.62 + 0.36 * (0.5 + 0.5 * sin(t * 0.11 + 0.4))
	var z_off := t * 6.0
	for y in 54:
		for x in 96:
			var n_h := film_noise.get_noise_3d(float(x) * 0.55, float(y) * 0.55, z_off)
			var n_v := film_noise.get_noise_3d(float(x) * 1.15 + 140.0, float(y) * 1.15, z_off * 1.3)
			var h := fposmod(base_hue + n_h * 0.42 + float(x) * 0.0018, 1.0)
			var s := clampf(sat_base + n_h * 0.30, 0.18, 0.96)
			var v := clampf(val_scene * (0.35 + 0.85 * clampf(n_v * 0.95 + 0.52, 0.0, 1.0)), 0.08, 1.0)
			film_img.set_pixel(x, y, Color.from_hsv(h, s, v))
	film_tex.update(film_img)


func _set_ornament(idx: int) -> void:
	cur_orn = posmod(idx, ORNAMENT_GROUPS.size())
	var active_og: String = ORNAMENT_GROUPS[cur_orn]
	for og in ornament_nodes:
		(ornament_nodes[og] as Node3D).visible = (og == active_og)
	# Also scale baked ornament bounce light on rock when pure rock (0) is selected
	var bounce_k := 0.0 if cur_orn == 0 else 1.0
	for sm in rock_materials:
		sm.set_shader_parameter("baked_light_strength", bounce_k)
	_update_hud()


func _screen_frame(kind: String) -> ImageTexture:
	var img := Image.create(640, 360, false, Image.FORMAT_RGB8)
	for y in 360:
		var t := float(y) / 359.0
		var c := Color(1.0, 0.56 + 0.30 * (1.0 - t), 0.20 + 0.25 * (1.0 - t)) if kind == "warm" else Color(0.18 + 0.20 * t, 0.58 + 0.28 * (1.0 - t), 1.0)
		img.fill_rect(Rect2i(0, y, 640, 1), c)
	var hi := Color(1.0, 0.95, 0.82) if kind == "warm" else Color(0.86, 0.97, 1.0)
	img.fill_rect(Rect2i(210, 80, 220, 200), hi)
	return ImageTexture.create_from_image(img)


func _set_archetype(idx: int) -> void:
	cur_arch = posmod(idx, ARCHETYPES.size())
	var active_name: String = ARCHETYPES[cur_arch]
	for arch in swatch_nodes:
		(swatch_nodes[arch] as Node3D).visible = (arch == active_name)
	_update_hud()


func _set_debug(mode: int) -> void:
	cur_debug = posmod(mode, DEBUG_NAMES.size())
	for sm in rock_materials:
		sm.set_shader_parameter("debug_view", cur_debug)
	_update_hud()


func _set_lighting(mode: int) -> void:
	cur_light = posmod(mode, LIGHT_NAMES.size())
	var tex: ImageTexture
	if cur_light == 0:
		tex = film_tex
	else:
		tex = _screen_frame("cool" if cur_light == 2 else "warm")
	screen_mat.albedo_texture = tex
	screen_mat.albedo_color = Color.WHITE
	if screen_light != null:
		screen_light.area_texture = tex
	if cur_light <= 2:
		if env != null:
			env.ambient_light_color = Color(0.20, 0.26, 0.34) if cur_light == 2 else Color(0.25, 0.24, 0.27)
			env.ambient_light_energy = 0.16
		for l in sun_lights:
			(l as DirectionalLight3D).light_energy = 0.0
		if screen_light != null:
			screen_light.light_energy = 6.8
		raking_light.light_energy = 0.0
	elif cur_light == 3:
		if env != null:
			env.ambient_light_color = Color(0.22, 0.24, 0.28)
			env.ambient_light_energy = 0.20
		for l in sun_lights:
			(l as DirectionalLight3D).light_energy = 0.0
		if screen_light != null:
			screen_light.light_energy = 2.5
		raking_light.light_energy = 2.8
	else:
		if env != null:
			env.ambient_light_color = Color(0.65, 0.67, 0.72)
			env.ambient_light_energy = 1.4
		for l in sun_lights:
			(l as DirectionalLight3D).light_energy = 1.1
		if screen_light != null:
			screen_light.light_energy = 2.0
		raking_light.light_energy = 0.8
	_update_hud()


func _apply_view(idx: int) -> void:
	cur_view = posmod(idx, active_views.size())
	var v: Array = active_views[cur_view]
	cam.position = v[1]
	cam.fov = v[3]
	cam.look_at(v[2], Vector3.UP)
	var e := cam.global_rotation
	yaw = e.y
	pitch = e.x
	_update_hud()


func _set_mouse_capture(captured: bool) -> void:
	mouse_look = captured
	Input.mouse_mode = Input.MOUSE_MODE_CAPTURED if captured else Input.MOUSE_MODE_VISIBLE
	_update_hud()


func _update_hud() -> void:
	if hud_label == null:
		return
	var top_extra := ""
	if not swatch_nodes.is_empty():
		var arch_name: String = ARCHETYPES[cur_arch]
		top_extra = "  [1-5] Archetype: %d=%s" % [cur_arch + 1, arch_name.to_upper()]
	elif not ornament_nodes.is_empty():
		top_extra = "  [0/1/2] Ornament: %s" % ORNAMENT_LABELS[cur_orn]
	hud_label.text = (
		"Prim Theater Rock Viewer%s\n" % top_extra +
		"[M] Material: %s\n" % DEBUG_NAMES[cur_debug] +
		"[L] Lighting: %s   |   [V] Camera: %s   |   [F] Wireframe: %s\n" % [LIGHT_NAMES[cur_light], active_views[cur_view][0], "ON" if wireframe else "off"] +
		"Move: WASD/QE (Shift fast)   |   Mouse: %s (Click/Tab toggle, Esc release/quit)   |   [H] HUD" % ("CAPTURED" if mouse_look else "FREE")
	)


func _unhandled_input(event: InputEvent) -> void:
	if event is InputEventMouseButton and event.pressed and event.button_index == MOUSE_BUTTON_LEFT and not mouse_look:
		_set_mouse_capture(true)
	elif event is InputEventMouseMotion and mouse_look:
		yaw -= event.relative.x * 0.0026
		pitch = clampf(pitch - event.relative.y * 0.0026, -1.48, 1.48)
		cam.rotation = Vector3(pitch, yaw, 0.0)
	elif event is InputEventKey and event.pressed and not event.echo:
		match event.keycode:
			KEY_0:
				if not ornament_nodes.is_empty(): _set_ornament(0)
			KEY_1:
				if not swatch_nodes.is_empty(): _set_archetype(0)
				elif not ornament_nodes.is_empty(): _set_ornament(1)
			KEY_2:
				if not swatch_nodes.is_empty(): _set_archetype(1)
				elif not ornament_nodes.is_empty(): _set_ornament(2)
			KEY_3:
				if not swatch_nodes.is_empty(): _set_archetype(2)
			KEY_4:
				if not swatch_nodes.is_empty(): _set_archetype(3)
			KEY_5:
				if not swatch_nodes.is_empty(): _set_archetype(4)
			KEY_M: _set_debug(cur_debug + 1)
			KEY_L: _set_lighting(cur_light + 1)
			KEY_V: _apply_view(cur_view + 1)
			KEY_F:
				wireframe = not wireframe
				get_viewport().debug_draw = Viewport.DEBUG_DRAW_WIREFRAME if wireframe else Viewport.DEBUG_DRAW_DISABLED
				_update_hud()
			KEY_H:
				hud_panel.visible = not hud_panel.visible
			KEY_TAB:
				_set_mouse_capture(not mouse_look)
			KEY_ESCAPE:
				if mouse_look:
					_set_mouse_capture(false)
				else:
					get_tree().quit(0)


func _process(delta: float) -> void:
	if cur_light == 0:
		film_time += delta
		film_accum += delta
		if film_accum >= 0.05:
			film_accum = 0.0
			_update_animated_film(film_time)
	var dir := Vector3.ZERO
	if Input.is_key_pressed(KEY_W): dir.z -= 1.0
	if Input.is_key_pressed(KEY_S): dir.z += 1.0
	if Input.is_key_pressed(KEY_A): dir.x -= 1.0
	if Input.is_key_pressed(KEY_D): dir.x += 1.0
	if Input.is_key_pressed(KEY_E): dir.y += 1.0
	if Input.is_key_pressed(KEY_Q): dir.y -= 1.0
	if dir.length_squared() > 0.0:
		var spd := 4.5 if Input.is_key_pressed(KEY_SHIFT) else 1.8
		cam.global_position += (cam.global_transform.basis * dir.normalized()) * (spd * delta)


func _snap(out_dir: String, fname: String) -> void:
	for _i in 6:
		await get_tree().process_frame
	await RenderingServer.frame_post_draw
	var img := get_viewport().get_texture().get_image()
	img.save_png(out_dir.path_join(fname + ".png"))


func _run_stills(out_dir: String) -> void:
	DirAccess.make_dir_recursive_absolute(out_dir)
	DisplayServer.window_set_vsync_mode(DisplayServer.VSYNC_DISABLED)
	Engine.max_fps = 0
	var vp := get_viewport().get_viewport_rid()
	RenderingServer.viewport_set_measure_render_time(vp, true)
	var stats := {}

	if swatch_nodes.is_empty():
		# Full theater stills capture across ornament auditions (if present) + lighting modes
		_set_debug(0)
		_set_lighting(1) # Film Warm for consistent stills
		if ornament_nodes.is_empty():
			for vi in active_views.size():
				_apply_view(vi)
				await _snap(out_dir, "theater_film_%s" % active_views[vi][0])
		else:
			for oi in ORNAMENT_GROUPS.size():
				var og: String = ORNAMENT_GROUPS[oi]
				_set_ornament(oi)
				for vi in [0, 1, 2, 3]:
					_apply_view(vi)
					await _snap(out_dir, "orn_%s_%s" % [og, active_views[vi][0]])
			_set_ornament(1)
			_set_lighting(0) # Animated simplex noise snapshot
			_update_animated_film(4.2)
			_apply_view(0)
			await _snap(out_dir, "orn_girih_filigree_simplex_screen")
			_set_lighting(2) # Film Cool
			_apply_view(3)
			await _snap(out_dir, "orn_girih_filigree_cool_back")
		_set_lighting(1)
		_apply_view(1)
		for _w in 20:
			await get_tree().process_frame
		var gpu_sum := 0.0
		var cpu_sum := 0.0
		for _f in 60:
			await get_tree().process_frame
			gpu_sum += RenderingServer.viewport_get_measured_render_time_gpu(vp)
			cpu_sum += RenderingServer.viewport_get_measured_render_time_cpu(vp)
		stats["theater_r3"] = {"gpu_ms": gpu_sum / 60.0, "cpu_ms": cpu_sum / 60.0}
		_set_lighting(3) # Raking probe
		_apply_view(2)
		await _snap(out_dir, "theater_raking_closeup")
		_set_lighting(1)
		_apply_view(2)
		for dm in [2, 1, 0, 3]:
			_set_debug(dm)
			await _snap(out_dir, "theater_ablation_mode%d" % dm)
	else:
		# 1. Capture all 5 archetypes in Film-Warm & Grazing-Probe across Graze (2.1m), Close-Up (0.55m), and Screen views
		for ai in ARCHETYPES.size():
			var arch: String = ARCHETYPES[ai]
			if not swatch_nodes.has(arch):
				continue
			_set_archetype(ai)
			_set_debug(0)
			_set_lighting(0) # Film Warm
			for vi in [0, 1, 2, 3]:
				_apply_view(vi)
				await _snap(out_dir, "%s_film_%s" % [arch, active_views[vi][0]])
			# Measure GPU frame time on 2.1m graze view
			_apply_view(0)
			for _w in 20:
				await get_tree().process_frame
			var gpu_sum := 0.0
			var cpu_sum := 0.0
			for _f in 60:
				await get_tree().process_frame
				gpu_sum += RenderingServer.viewport_get_measured_render_time_gpu(vp)
				cpu_sum += RenderingServer.viewport_get_measured_render_time_cpu(vp)
			stats[arch] = {"gpu_ms": gpu_sum / 60.0, "cpu_ms": cpu_sum / 60.0}

			# Raking grazing probe at 0.55m close-up
			_set_lighting(2)
			_apply_view(1)
			await _snap(out_dir, "%s_raking_closeup" % arch)

		# 2. Ablation / Pipeline Breakdown on Rhombohedral (showing Raw Low-Poly Clay -> Macro Bake -> Full Hybrid -> AO/Curvature)
		_set_archetype(0)
		_set_lighting(0)
		_apply_view(1) # 0.55m close-up
		for dm in [2, 1, 0, 3]:
			_set_debug(dm)
			await _snap(out_dir, "ablation_rhombohedral_mode%d" % dm)

	var sf := FileAccess.open(out_dir.path_join("frametime.json"), FileAccess.WRITE)
	sf.store_string(JSON.stringify(stats, "  "))
	sf.close()
	var df := FileAccess.open(out_dir.path_join("stills.done"), FileAccess.WRITE)
	df.store_string("rc=0\n")
	df.close()
	print("SwatchViewer: stills complete -> %s" % out_dir)
	get_tree().quit(0)
