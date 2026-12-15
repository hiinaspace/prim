extends Node3D
## Interactive Live Hot-Reload Procgen Workbench for Prim's Fractured-Rock Theater.
## Pairs 0-ms Godot shader/lighting sliders (including Video Playing vs House Lights warm cove dimmer)
## with a local Python procgen sidecar (`worlds/grown-theater/workbench_sidecar.py`) that regenerates
## rock, digital 45/90 lichen, SDF fractal fronds, solid gill-fluted coral baffles, and floor tiles
## on the fly and hot-swaps the loaded .glb without moving the camera.
##
## Launch via: ./worlds/grown-theater/view-workbench.sh
## Keys:
##   Tab           : Toggle UI cursor vs FPS mouse-look
##   WASD / QE     : Fly (Shift = faster)
##   1..6          : Camera presets (Seat, Left Wall Graze, 0.5m Lichen+Fronds, 0.7m Baffles, Back Vault, Floor)
##   P             : Toggle Video Playing vs House Lights (Paused) warm cove dimmer
##   R             : Regenerate from Python sidecar with current procgen sliders
##   F             : Toggle wireframe
##   H             : Toggle UI drawer
##   Esc           : Release mouse -> Quit

const PrimWorld := preload("res://world/prim_world.gd")
const RockShader := preload("res://world/rock_shader.gd")

const FILM_MODES := [
	"Alpine Lake (Daylight)",
	"Animated Video Proxy",
	"Warm Cinema",
	"Cool Sci-Fi",
	"Dark Scene",
	"Screen Off (Paused)",
]
const DEBUG_NAMES := [
	"0: Full Hybrid",
	"1: Macro Bake Only",
	"2: Raw Low-Poly Clay",
	"3: AO + Curvature",
	"4: World Normals",
]

var sidecar_url := "http://127.0.0.1:8765"
var world_path := ""
var world_root: Node3D
var rock_mats: Array[ShaderMaterial] = []
var frond_mats: Array[ShaderMaterial] = []
var baffle_mats: Array[ShaderMaterial] = []
var floor_mats: Array[BaseMaterial3D] = []
var layer_nodes: Dictionary = {}

var screen_mat: StandardMaterial3D
var screen_light: AreaLight3D
var env: Environment
var cam: Camera3D

var http_req: HTTPRequest
var generating := false
var hero_frond_pos := Vector3(-3.3, 1.7, -1.2)
var hero_frond_nrm := Vector3(1.0, 0.0, 0.0)
var hero_baffle_pos := Vector3(-3.2, 2.6, -1.8)

# Live 0-ms playback/lighting state
var video_playing := true
var house_blend := 0.0       # 0 = Film Playing, 1 = House Lights (Paused)
var film_mode := 0
var debug_mode := 0
var wireframe := false
var mouse_look := false
var yaw := 0.0
var pitch := 0.0

var live_vals := {
	"screen_energy": 14.0,
	"warm_cove_play": 0.14,
	"warm_cove_house": 1.35,
	"frond_glow": 0.65,
	"frond_bounce": 0.55,
	"lichen_strength": 1.00,
	"lichen_threshold": 0.42,
	"lichen_rim_glow": 0.65,
	"micro_tile_strength": 0.72,
	"floor_roughness": 0.46,
}

# Sidecar procgen parameters (sent to POST /generate)
var gen_params := {
	"rock_seed": 2026,
	"quality": "fast",
	"dip_deg": 24.0,
	"plunge_deg": 6.5,
	"shelf_depth": 0.34,
	"block_sharpness": 0.65,
	"meso_warp": 0.055,
	"screen_surround": 0.34,
	"lichen_seed": 101,
	"lichen_manhattan": 0.72,
	"lichen_density": 0.58,
	"lichen_scale": 0.42,
	"frond_seed": 202,
	"frond_digital": 0.65,
	"frond_clusters": 28,
	"frond_scale": 1.0,
	"baffle_seed": 303,
	"baffle_chamfer": 0.55,
	"baffle_clusters": 12,
	"baffle_overhang": 0.50,
	"baffle_tiers": 6,
	"floor_tile_m": 0.60,
	"floor_roughness": 0.46,
	"screen_energy": 14.0,
}

# Film textures
var film_noise: FastNoiseLite
var anim_img: Image
var anim_tex: ImageTexture
var film_time := 0.0
var film_accum := 0.0
var static_frames: Dictionary = {}

# UI handles
var ui_layer: CanvasLayer
var drawer: PanelContainer
var status_lbl: Label
var play_btn: Button
var regen_btn: Button
var fps_lbl: Label


func _ready() -> void:
	RenderingServer.set_debug_generate_wireframes(true)
	var uargs := OS.get_cmdline_user_args()
	world_path = PrimWorld.requested_path(uargs, OS.get_environment("PRIM_WORLD"))
	if world_path == "":
		world_path = ProjectSettings.globalize_path("res://../worlds/grown-theater/workbench_out/theater_workbench.glb")
	var pu := uargs.find("--sidecar")
	if pu >= 0 and pu + 1 < uargs.size():
		sidecar_url = uargs[pu + 1]
	var stills_dir := ""
	var si := uargs.find("--stills")
	if si >= 0 and si + 1 < uargs.size():
		stills_dir = uargs[si + 1]

	http_req = HTTPRequest.new()
	add_child(http_req)
	http_req.request_completed.connect(_on_sidecar_done)

	_init_film_textures()

	cam = Camera3D.new()
	cam.near = 0.03
	cam.far = 65.0
	add_child(cam)
	cam.current = true

	_build_ui()
	_load_world_glb(world_path, true)

	if stills_dir != "":
		drawer.visible = false
		fps_lbl.visible = false
		_run_stills.call_deferred(stills_dir)
	else:
		_set_mouse_capture(false)


func _init_film_textures() -> void:
	film_noise = FastNoiseLite.new()
	film_noise.noise_type = FastNoiseLite.TYPE_SIMPLEX_SMOOTH
	film_noise.fractal_type = FastNoiseLite.FRACTAL_FBM
	film_noise.fractal_octaves = 3
	film_noise.frequency = 0.065
	anim_img = Image.create(96, 54, false, Image.FORMAT_RGB8)
	anim_tex = ImageTexture.create_from_image(anim_img)
	_update_animated_film(0.0)
	static_frames[0] = _make_alpine_lake_frame()
	static_frames[2] = _make_gradient_frame(Color(1.0, 0.72, 0.36), Color(0.75, 0.34, 0.14), Color(1.0, 0.94, 0.78))
	static_frames[3] = _make_gradient_frame(Color(0.22, 0.62, 0.98), Color(0.08, 0.24, 0.45), Color(0.76, 0.95, 1.0))
	static_frames[4] = _make_gradient_frame(Color(0.09, 0.12, 0.18), Color(0.03, 0.04, 0.06), Color(0.26, 0.32, 0.42))
	static_frames[5] = _make_gradient_frame(Color(0.02, 0.025, 0.03), Color(0.015, 0.018, 0.022), Color(0.03, 0.035, 0.04))


func _make_alpine_lake_frame() -> ImageTexture:
	# Neutral daylight alpine mountain-lake film still (warm sunlit snow/meadow + sky blue + calm teal lake -> balanced cinema bounce)
	var w := 480
	var h := 270
	var img := Image.create(w, h, false, Image.FORMAT_RGB8)
	for y in h:
		var vy := float(y) / float(h - 1)
		for x in w:
			var vx := float(x) / float(w - 1)
			var peak := 0.30 + 0.12 * sin(vx * 6.8 + 0.4) + 0.06 * sin(vx * 17.0) + 0.025 * cos(vx * 29.0)
			var shore := 0.58 + 0.025 * sin(vx * 8.0)
			var c: Color
			if vy < peak:
				var t := clampf(vy / maxf(peak, 0.01), 0.0, 1.0)
				c = Color(0.46 + 0.40 * t, 0.68 + 0.24 * t, 0.94)
			elif vy < shore:
				var t := (vy - peak) / maxf(shore - peak, 0.01)
				if t < 0.52:
					var snow := clampf(0.55 + 0.45 * sin(vx * 24.0 + vy * 10.0), 0.0, 1.0)
					c = Color(0.52, 0.54, 0.56).lerp(Color(0.96, 0.95, 0.92), snow * (1.0 - t * 0.75))
				else:
					var pine := 0.86 + 0.14 * sin(vx * 55.0)
					c = Color(0.24 * pine, 0.42 * pine, 0.22 * pine)
			else:
				var t := (vy - shore) / maxf(1.0 - shore, 0.01)
				c = Color(0.32, 0.64, 0.68).lerp(Color(0.18, 0.38, 0.46), t * 0.55)
			img.set_pixel(x, y, c)
	return ImageTexture.create_from_image(img)


func _make_gradient_frame(top_c: Color, bot_c: Color, hi_c: Color) -> ImageTexture:
	var img := Image.create(320, 180, false, Image.FORMAT_RGB8)
	for y in 180:
		var t := float(y) / 179.0
		img.fill_rect(Rect2i(0, y, 320, 1), top_c.lerp(bot_c, t))
	img.fill_rect(Rect2i(105, 40, 110, 100), hi_c)
	return ImageTexture.create_from_image(img)


func _update_animated_film(t: float) -> void:
	var base_hue := fposmod(0.52 + 0.24 * sin(t * 0.14) + 0.35 * (0.5 + 0.5 * sin(t * 0.07)), 1.0)
	var sat_base := 0.48 + 0.32 * (0.5 + 0.5 * sin(t * 0.18 + 1.0))
	var val_scene := 0.64 + 0.32 * (0.5 + 0.5 * sin(t * 0.11 + 0.4))
	var z_off := t * 6.0
	for y in 54:
		for x in 96:
			var n_h := film_noise.get_noise_3d(float(x) * 0.55, float(y) * 0.55, z_off)
			var n_v := film_noise.get_noise_3d(float(x) * 1.15 + 140.0, float(y) * 1.15, z_off * 1.3)
			var h := fposmod(base_hue + n_h * 0.38 + float(x) * 0.0018, 1.0)
			var s := clampf(sat_base + n_h * 0.28, 0.18, 0.94)
			var v := clampf(val_scene * (0.35 + 0.85 * clampf(n_v * 0.95 + 0.52, 0.0, 1.0)), 0.08, 1.0)
			anim_img.set_pixel(x, y, Color.from_hsv(h, s, v))
	anim_tex.update(anim_img)


func _load_stats_sidecar_json(glb_path: String) -> void:
	var jpath := glb_path.get_basename() + ".json"
	if not FileAccess.file_exists(jpath):
		return
	var txt := FileAccess.get_file_as_string(jpath)
	var parsed = JSON.parse_string(txt)
	if parsed is Dictionary:
		if parsed.has("hero_frond_pos") and parsed.hero_frond_pos is Array and parsed.hero_frond_pos.size() == 3:
			var p: Array = parsed.hero_frond_pos
			hero_frond_pos = Vector3(float(p[0]), float(p[1]), float(p[2]))
		if parsed.has("hero_frond_nrm") and parsed.hero_frond_nrm is Array and parsed.hero_frond_nrm.size() == 3:
			var n: Array = parsed.hero_frond_nrm
			hero_frond_nrm = Vector3(float(n[0]), float(n[1]), float(n[2])).normalized()
		if parsed.has("hero_baffle_pos") and parsed.hero_baffle_pos is Array and parsed.hero_baffle_pos.size() == 3:
			var bp: Array = parsed.hero_baffle_pos
			hero_baffle_pos = Vector3(float(bp[0]), float(bp[1]), float(bp[2]))


func _load_world_glb(path: String, reset_cam: bool) -> void:
	if not FileAccess.file_exists(path):
		_set_status("Waiting for GLB: %s (click Regenerate)" % path)
		return
	var loaded := PrimWorld.load_file(path)
	if loaded.root == null:
		_set_status("Failed to load GLB: %s" % path)
		return

	if world_root != null:
		remove_child(world_root)
		world_root.queue_free()
	world_root = loaded.root
	add_child(world_root)
	_load_stats_sidecar_json(path)

	rock_mats.clear()
	frond_mats.clear()
	baffle_mats.clear()
	floor_mats.clear()
	layer_nodes.clear()

	for lname in ["TheaterRock", "Floor", "Ornament_fronds", "Ornament_baffles"]:
		var n := world_root.find_child(lname, true, false) as Node3D
		if n != null:
			layer_nodes[lname] = n

	for mi in world_root.find_children("*", "MeshInstance3D", true, false):
		var mesh_inst := mi as MeshInstance3D
		var msh: Mesh = mesh_inst.mesh
		if msh == null:
			continue
		for s in msh.get_surface_count():
			var mat := msh.surface_get_material(s)
			if mat is ShaderMaterial:
				var sm := mat as ShaderMaterial
				if sm.shader == RockShader.get_shader() and not rock_mats.has(sm):
					rock_mats.append(sm)
				elif sm.shader == RockShader.get_frond_shader() and not frond_mats.has(sm):
					frond_mats.append(sm)
				elif sm.shader == RockShader.get_baffle_shader() and not baffle_mats.has(sm):
					baffle_mats.append(sm)
			elif mat is BaseMaterial3D and mesh_inst.name == "Floor":
				floor_mats.append(mat as BaseMaterial3D)

	var screen_node := world_root.find_child("Screen", true, false) as MeshInstance3D
	if screen_node == null:
		screen_node = get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	screen_mat = StandardMaterial3D.new()
	screen_mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	if screen_node != null:
		screen_node.material_override = screen_mat
		screen_light = screen_node.get_node_or_null("ScreenLight") as AreaLight3D

	var we := world_root.get_node_or_null("WorldEnvironment") as WorldEnvironment
	if we != null:
		env = we.environment
		env.ssao_enabled = true
		env.ssao_radius = 0.85
		env.ssao_intensity = 2.0
		env.glow_enabled = true
		env.glow_intensity = 0.35
		env.glow_bloom = 0.08
		env.glow_hdr_threshold = 1.05
		env.tonemap_mode = Environment.TONE_MAPPER_ACES
		env.background_mode = Environment.BG_COLOR
		env.background_color = Color(0.012, 0.014, 0.018)

	for l in world_root.find_children("*", "DirectionalLight3D", true, false):
		(l as DirectionalLight3D).light_energy = 0.0

	_apply_live_shaders()
	if reset_cam:
		_apply_view(0)
	_set_status("Loaded %s (%d rock, %d frond, %d baffle mats)" % [path.get_file(), rock_mats.size(), frond_mats.size(), baffle_mats.size()])


func _apply_live_shaders() -> void:
	var tex: Texture2D = anim_tex if film_mode == 1 else static_frames.get(film_mode, static_frames[0])
	if screen_mat != null:
		var scr_dim := lerpf(1.0, 0.18, house_blend)
		if film_mode == 5:
			scr_dim = 0.08
		screen_mat.albedo_texture = tex
		screen_mat.albedo_color = Color(scr_dim, scr_dim, scr_dim)
	if screen_light != null:
		screen_light.area_texture = tex
		var e_base := float(live_vals["screen_energy"])
		if film_mode == 5:
			e_base = 0.0
		screen_light.light_energy = lerpf(e_base, e_base * 0.06, house_blend)

	var warm_k := lerpf(float(live_vals["warm_cove_play"]), float(live_vals["warm_cove_house"]), house_blend)
	if env != null:
		env.ambient_light_color = Color(0.20, 0.22, 0.26).lerp(Color(0.32, 0.27, 0.21), house_blend)
		env.ambient_light_energy = lerpf(0.11, 0.22, house_blend)

	for sm in rock_mats:
		sm.set_shader_parameter("debug_view", debug_mode)
		sm.set_shader_parameter("warm_cove_strength", warm_k)
		sm.set_shader_parameter("frond_bounce_strength", float(live_vals["frond_bounce"]))
		sm.set_shader_parameter("lichen_strength", float(live_vals["lichen_strength"]))
		sm.set_shader_parameter("lichen_threshold", float(live_vals["lichen_threshold"]))
		sm.set_shader_parameter("lichen_rim_glow", float(live_vals["lichen_rim_glow"]))
		sm.set_shader_parameter("micro_tile_strength", float(live_vals["micro_tile_strength"]))
	for fm in frond_mats:
		fm.set_shader_parameter("glow_strength", float(live_vals["frond_glow"]))
	for bm in baffle_mats:
		bm.set_shader_parameter("cove_glow_strength", warm_k * 0.95)
	for flm in floor_mats:
		flm.roughness = clampf(float(live_vals["floor_roughness"]) / 0.46, 0.25, 1.8)


func _apply_view(idx: int) -> void:
	match idx:
		0: # Seated eye-level looking slightly left toward screen + left diagonal wall + vault + floor
			cam.position = Vector3(0.85, 1.18, 1.45)
			cam.fov = 68.0
			cam.look_at(Vector3(-0.75, 1.72, -5.85), Vector3.UP)
		1: # Left diagonal wall graze (2 m)
			cam.position = Vector3(-0.85, 1.55, -2.35)
			cam.fov = 66.0
			cam.look_at(Vector3(-3.85, 1.90, 1.65), Vector3.UP)
		2: # 0.55 m close-up on hero fronds + digital lichen in diagonal crevice
			var d := hero_frond_nrm
			if d.length_squared() < 0.1:
				d = Vector3(1.0, 0.0, 0.0)
			cam.position = hero_frond_pos + d.normalized() * 0.68 + Vector3(0.0, 0.04, 0.14)
			cam.fov = 58.0
			cam.look_at(hero_frond_pos, Vector3.UP)
		3: # 0.85 m upward-grazing close-up on hero solid gill-fluted coral baffles
			var to_in := Vector3(-signf(hero_baffle_pos.x), -0.32, 0.35).normalized()
			cam.position = hero_baffle_pos + to_in * 1.10
			cam.fov = 60.0
			cam.look_at(hero_baffle_pos + Vector3(0.0, 0.05, 0.0), Vector3.UP)
		4: # Back wall & vaulted ceiling overview
			cam.position = Vector3(0.0, 1.55, -1.60)
			cam.fov = 74.0
			cam.look_at(Vector3(0.15, 2.35, 5.80), Vector3.UP)
		5: # Floor 45-degree reflection check
			cam.position = Vector3(0.65, 1.45, 1.30)
			cam.fov = 66.0
			cam.look_at(Vector3(0.0, 0.0, -2.10), Vector3.UP)
	var e := cam.global_rotation
	yaw = e.y
	pitch = e.x


func _trigger_regenerate() -> void:
	if generating:
		return
	generating = true
	if regen_btn != null:
		regen_btn.disabled = true
		regen_btn.text = "Regenerating..."
	_set_status("Calling sidecar %s/generate ..." % sidecar_url)
	var body := JSON.stringify(gen_params)
	var err := http_req.request(sidecar_url + "/generate", ["Content-Type: application/json"], HTTPClient.METHOD_POST, body)
	if err != OK:
		generating = false
		if regen_btn != null:
			regen_btn.disabled = false
			regen_btn.text = "Regenerate [R]"
		_set_status("Sidecar request failed (err %d) — is workbench_sidecar.py running?" % err)


func _on_sidecar_done(result: int, response_code: int, _headers: PackedStringArray, body: PackedByteArray) -> void:
	generating = false
	if regen_btn != null:
		regen_btn.disabled = false
		regen_btn.text = "Regenerate [R]"
	if result != HTTPRequest.RESULT_SUCCESS or response_code != 200:
		_set_status("Sidecar error (result=%d, http=%d): %s" % [result, response_code, body.get_string_from_utf8().left(160)])
		return
	var parsed = JSON.parse_string(body.get_string_from_utf8())
	if parsed is Dictionary and bool(parsed.get("ok", false)):
		var glb := str(parsed.get("glb_path", world_path))
		_load_world_glb(glb, false)
		_set_status("Hot-reloaded in %.1fs (rock=%.1fs, %d tris, %.1f MB)" % [
			float(parsed.get("elapsed_s", 0.0)),
			float(parsed.get("rock_s", 0.0)),
			int(parsed.get("total_tris", 0)),
			float(parsed.get("glb_mb", 0.0)),
		])
	else:
		_set_status("Sidecar returned error: %s" % body.get_string_from_utf8().left(160))


func _set_status(msg: String) -> void:
	if status_lbl != null:
		status_lbl.text = msg


func _set_mouse_capture(captured: bool) -> void:
	mouse_look = captured
	Input.mouse_mode = Input.MOUSE_MODE_CAPTURED if captured else Input.MOUSE_MODE_VISIBLE


# -------------------------------------------------------------------------------------------------
# UI Drawer (collapsible, clean dark slate theme)

func _build_ui() -> void:
	ui_layer = CanvasLayer.new()
	add_child(ui_layer)

	fps_lbl = Label.new()
	fps_lbl.position = Vector2(360, 12)
	fps_lbl.add_theme_font_size_override("font_size", 13)
	fps_lbl.add_theme_color_override("font_color", Color(0.86, 0.90, 0.95))
	ui_layer.add_child(fps_lbl)

	drawer = PanelContainer.new()
	drawer.position = Vector2(10, 10)
	drawer.custom_minimum_size = Vector2(336, 690)
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.05, 0.06, 0.08, 0.86)
	sb.border_color = Color(0.20, 0.25, 0.30, 0.8)
	sb.set_border_width_all(1)
	sb.set_corner_radius_all(6)
	sb.content_margin_left = 10
	sb.content_margin_right = 10
	sb.content_margin_top = 8
	sb.content_margin_bottom = 8
	drawer.add_theme_stylebox_override("panel", sb)
	ui_layer.add_child(drawer)

	var scroll := ScrollContainer.new()
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	drawer.add_child(scroll)

	var vb := VBoxContainer.new()
	vb.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	vb.add_theme_constant_override("separation", 5)
	scroll.add_child(vb)

	var title := Label.new()
	title.text = "Prim Theater Procgen Workbench"
	title.add_theme_font_size_override("font_size", 15)
	title.add_theme_color_override("font_color", Color(0.75, 0.95, 0.96))
	vb.add_child(title)

	var hint := Label.new()
	hint.text = "[Tab] Mouse-look  [1-6] Views  [P] House Lights  [R] Regen  [H] Hide"
	hint.add_theme_font_size_override("font_size", 11)
	hint.add_theme_color_override("font_color", Color(0.68, 0.72, 0.78))
	hint.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	vb.add_child(hint)

	status_lbl = Label.new()
	status_lbl.text = "Ready"
	status_lbl.add_theme_font_size_override("font_size", 11)
	status_lbl.add_theme_color_override("font_color", Color(0.60, 0.88, 0.72))
	status_lbl.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	vb.add_child(status_lbl)

	# Quick camera buttons
	var cam_row := HBoxContainer.new()
	for ci in [["1 Seat", 0], ["2 Wall", 1], ["3 Frond", 2], ["4 Baffle", 3], ["5 Back", 4], ["6 Floor", 5]]:
		var b := Button.new()
		b.text = ci[0]
		b.add_theme_font_size_override("font_size", 11)
		b.pressed.connect(func(): _apply_view(ci[1]))
		cam_row.add_child(b)
	vb.add_child(cam_row)

	# Section 1: Instant 0-ms Lighting & Shaders
	_add_section(vb, "LIVE SHADER & LIGHTING (0 ms)")

	play_btn = Button.new()
	play_btn.text = "Mode: VIDEO PLAYING (Warm Cove Dimmed)  [P]"
	play_btn.pressed.connect(_toggle_video_mode)
	vb.add_child(play_btn)

	var film_opt := OptionButton.new()
	for fm in FILM_MODES:
		film_opt.add_item(fm)
	film_opt.item_selected.connect(func(i): film_mode = i; _apply_live_shaders())
	vb.add_child(film_opt)

	var dbg_opt := OptionButton.new()
	for dn in DEBUG_NAMES:
		dbg_opt.add_item(dn)
	dbg_opt.item_selected.connect(func(i): debug_mode = i; _apply_live_shaders())
	vb.add_child(dbg_opt)

	_add_live_slider(vb, "Screen Energy", "screen_energy", 0.0, 26.0, 0.5)
	_add_live_slider(vb, "Warm Cove (Playing)", "warm_cove_play", 0.0, 2.5, 0.05)
	_add_live_slider(vb, "Warm Cove (Paused)", "warm_cove_house", 0.0, 3.0, 0.05)
	_add_live_slider(vb, "Frond Glow", "frond_glow", 0.0, 2.5, 0.05)
	_add_live_slider(vb, "Frond Rock Bounce", "frond_bounce", 0.0, 2.5, 0.05)
	_add_live_slider(vb, "Lichen Strength", "lichen_strength", 0.0, 1.0, 0.05)
	_add_live_slider(vb, "Lichen Threshold", "lichen_threshold", 0.20, 0.78, 0.02)
	_add_live_slider(vb, "Lichen Rim Glow", "lichen_rim_glow", 0.0, 2.5, 0.05)
	_add_live_slider(vb, "Rock Micro Normal", "micro_tile_strength", 0.0, 1.5, 0.05)

	# Layer visibility toggles
	var lrow := HBoxContainer.new()
	for ln in [["Rock", "TheaterRock"], ["Fronds", "Ornament_fronds"], ["Baffles", "Ornament_baffles"], ["Floor", "Floor"]]:
		var cb := CheckBox.new()
		cb.text = ln[0]
		cb.button_pressed = true
		cb.add_theme_font_size_override("font_size", 11)
		cb.toggled.connect(func(on):
			if layer_nodes.has(ln[1]):
				(layer_nodes[ln[1]] as Node3D).visible = on
		)
		lrow.add_child(cb)
	vb.add_child(lrow)

	# Section 2: Python Sidecar Procgen (hot-reload!)
	_add_section(vb, "PROCGEN SIDECAR (cached rock ~1.5s, rock ~7s)")

	regen_btn = Button.new()
	regen_btn.text = "Regenerate [R]"
	regen_btn.pressed.connect(_trigger_regenerate)
	vb.add_child(regen_btn)

	var hi_cb := CheckBox.new()
	hi_cb.text = "High-Res Rock Mesh (128k tris, ~18s)"
	hi_cb.button_pressed = false
	hi_cb.toggled.connect(func(on): gen_params["quality"] = "high" if on else "fast")
	vb.add_child(hi_cb)

	_add_gen_slider(vb, "Rock Dip Deg", "dip_deg", 0.0, 38.0, 1.0)
	_add_gen_slider(vb, "Rock Shelf Depth", "shelf_depth", 0.10, 0.55, 0.02)
	_add_gen_slider(vb, "Rock Sharpness", "block_sharpness", 0.0, 1.0, 0.05)
	_add_gen_slider(vb, "Rock Seed", "rock_seed", 2000, 2100, 1)

	_add_gen_slider(vb, "Lichen 45/90 Manhattan", "lichen_manhattan", 0.0, 1.0, 0.05)
	_add_gen_slider(vb, "Lichen Density", "lichen_density", 0.0, 1.0, 0.05)
	_add_gen_slider(vb, "Lichen Colony Scale", "lichen_scale", 0.18, 0.85, 0.02)

	_add_gen_slider(vb, "Frond 45/90 Digital", "frond_digital", 0.0, 1.0, 0.05)
	_add_gen_slider(vb, "Frond Clusters", "frond_clusters", 0, 56, 2)
	_add_gen_slider(vb, "Frond Scale", "frond_scale", 0.5, 1.7, 0.05)

	_add_gen_slider(vb, "Baffle 45/90 Chamfer", "baffle_chamfer", 0.0, 1.0, 0.05)
	_add_gen_slider(vb, "Baffle Clusters", "baffle_clusters", 0, 24, 1)
	_add_gen_slider(vb, "Baffle Overhang (m)", "baffle_overhang", 0.25, 0.85, 0.02)
	_add_gen_slider(vb, "Baffle Tiers", "baffle_tiers", 3, 10, 1)
	_add_gen_slider(vb, "Floor Roughness", "floor_roughness", 0.22, 0.78, 0.02)


func _add_section(parent: VBoxContainer, text: String) -> void:
	var sep := HSeparator.new()
	parent.add_child(sep)
	var lbl := Label.new()
	lbl.text = text
	lbl.add_theme_font_size_override("font_size", 12)
	lbl.add_theme_color_override("font_color", Color(0.95, 0.84, 0.58))
	parent.add_child(lbl)


func _add_live_slider(parent: VBoxContainer, label: String, key: String, lo: float, hi: float, step: float) -> void:
	var row := HBoxContainer.new()
	var lbl := Label.new()
	lbl.custom_minimum_size = Vector2(142, 0)
	lbl.add_theme_font_size_override("font_size", 11)
	var val := float(live_vals[key])
	lbl.text = "%s: %.2f" % [label, val]
	var sl := HSlider.new()
	sl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	sl.min_value = lo
	sl.max_value = hi
	sl.step = step
	sl.value = val
	sl.value_changed.connect(func(v):
		live_vals[key] = v
		lbl.text = "%s: %.2f" % [label, v]
		_apply_live_shaders()
	)
	row.add_child(lbl)
	row.add_child(sl)
	parent.add_child(row)


func _add_gen_slider(parent: VBoxContainer, label: String, key: String, lo: float, hi: float, step: float) -> void:
	var row := HBoxContainer.new()
	var lbl := Label.new()
	lbl.custom_minimum_size = Vector2(150, 0)
	lbl.add_theme_font_size_override("font_size", 11)
	var is_int := gen_params[key] is int
	var val := float(gen_params[key])
	lbl.text = ("%s: %d" % [label, int(val)]) if is_int else ("%s: %.2f" % [label, val])
	var sl := HSlider.new()
	sl.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	sl.min_value = lo
	sl.max_value = hi
	sl.step = step
	sl.value = val
	sl.value_changed.connect(func(v):
		if is_int:
			gen_params[key] = int(round(v))
			lbl.text = "%s: %d" % [label, int(gen_params[key])]
		else:
			gen_params[key] = float(v)
			lbl.text = "%s: %.2f" % [label, v]
		if key == "floor_roughness":
			live_vals["floor_roughness"] = float(v)
			_apply_live_shaders()
	)
	row.add_child(lbl)
	row.add_child(sl)
	parent.add_child(row)


func _toggle_video_mode() -> void:
	video_playing = not video_playing
	if play_btn != null:
		play_btn.text = ("Mode: VIDEO PLAYING (Warm Cove Dimmed)  [P]" if video_playing else "Mode: HOUSE LIGHTS / PAUSED (Warm Cove ON)  [P]")


func _unhandled_input(event: InputEvent) -> void:
	if event is InputEventMouseMotion and mouse_look:
		yaw -= event.relative.x * 0.0026
		pitch = clampf(pitch - event.relative.y * 0.0026, -1.48, 1.48)
		cam.rotation = Vector3(pitch, yaw, 0.0)
	elif event is InputEventKey and event.pressed and not event.echo:
		match event.keycode:
			KEY_1: _apply_view(0)
			KEY_2: _apply_view(1)
			KEY_3: _apply_view(2)
			KEY_4: _apply_view(3)
			KEY_5: _apply_view(4)
			KEY_6: _apply_view(5)
			KEY_P: _toggle_video_mode()
			KEY_R: _trigger_regenerate()
			KEY_F:
				wireframe = not wireframe
				get_viewport().debug_draw = Viewport.DEBUG_DRAW_WIREFRAME if wireframe else Viewport.DEBUG_DRAW_DISABLED
			KEY_H:
				drawer.visible = not drawer.visible
			KEY_TAB:
				_set_mouse_capture(not mouse_look)
			KEY_ESCAPE:
				if mouse_look:
					_set_mouse_capture(false)
				else:
					get_tree().quit(0)


func _process(delta: float) -> void:
	# Smoothly crossfade Video Playing <-> House Lights (Paused) warm cove dimmer
	var target_h := 0.0 if video_playing else 1.0
	if absf(house_blend - target_h) > 0.001:
		house_blend = move_toward(house_blend, target_h, delta * 2.2)
		_apply_live_shaders()

	if film_mode == 1:
		film_time += delta
		film_accum += delta
		if film_accum >= 0.05:
			film_accum = 0.0
			_update_animated_film(film_time)

	if fps_lbl != null and fps_lbl.visible:
		fps_lbl.text = "%.0f FPS | %s" % [Engine.get_frames_per_second(), "MOUSE-LOOK (Tab=UI)" if mouse_look else "UI CURSOR (Tab=Fly)"]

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

	# 1. Video Playing (Alpine Lake daylight film, warm cove dimmed to 0.16)
	video_playing = true
	house_blend = 0.0
	film_mode = 0
	_apply_live_shaders()

	_apply_view(0)
	await _snap(out_dir, "01_seat_video_playing")

	# Measure GPU frame time from seat
	for _w in 15:
		await get_tree().process_frame
	var gpu_sum := 0.0
	var cpu_sum := 0.0
	for _f in 60:
		await get_tree().process_frame
		gpu_sum += RenderingServer.viewport_get_measured_render_time_gpu(vp)
		cpu_sum += RenderingServer.viewport_get_measured_render_time_cpu(vp)

	_apply_view(1)
	await _snap(out_dir, "02_wall_graze")

	_apply_view(2)
	await _snap(out_dir, "03_closeup_lichen_fronds")

	_apply_view(3)
	await _snap(out_dir, "04_closeup_baffles")

	_apply_view(4)
	await _snap(out_dir, "05_back_vault")

	# 2. House Lights / Paused (warm ivory cove glow ON, screen dimmed)
	video_playing = false
	house_blend = 1.0
	_apply_live_shaders()
	_apply_view(0)
	await _snap(out_dir, "06_seat_house_lights")

	_apply_view(3)
	await _snap(out_dir, "07_baffles_house_lights")

	var sf := FileAccess.open(out_dir.path_join("frametime.json"), FileAccess.WRITE)
	sf.store_string(JSON.stringify({"seat_gpu_ms": gpu_sum / 60.0, "seat_cpu_ms": cpu_sum / 60.0}, "  "))
	sf.close()
	var df := FileAccess.open(out_dir.path_join("stills.done"), FileAccess.WRITE)
	df.store_string("rc=0\n")
	df.close()
	print("TheaterWorkbench: stills complete -> %s" % out_dir)
	get_tree().quit(0)
