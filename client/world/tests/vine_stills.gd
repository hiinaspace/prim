extends Node
## Vine-audition stills of a PRIM_world through the real client (`--avatar-test vinestills --test-dir DIR --world PATH`,
## tools/grown-stills.py --mode vinestills). The views come from PATH + ".focus.json" (worlds/grown-theater/vines_r1): "room" (about 4 m
## from the wall) and "close" (0.5 m). The screen shows a dim warm film frame; the world's own materials and area light are used as loaded;
## ambient is low, the sun is off. DIR/<view>.png.

const Body := preload("res://avatar/body.gd")
var app
var dir := ""
var world_path := ""


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "VineStills"
	var args := OS.get_cmdline_user_args()
	var i := args.find("--world")
	if i >= 0 and i + 1 < args.size():
		world_path = args[i + 1]
	_go.call_deferred()


func _frame() -> ImageTexture:
	var img := Image.create(1280, 720, false, Image.FORMAT_RGB8)
	for y in 720:
		var t := float(y) / 719.0
		img.fill_rect(Rect2i(0, y, 1280, 1), Color(0.50 + 0.12 * (1.0 - t), 0.58 + 0.12 * (1.0 - t), 0.70 + 0.10 * (1.0 - t)))
	img.fill_rect(Rect2i(440, 170, 400, 380), Color(0.92, 0.95, 1.0))
	return ImageTexture.create_from_image(img)


func _snap(n: String) -> void:
	for i in 10:
		await get_tree().process_frame
	await RenderingServer.frame_post_draw
	get_viewport().get_texture().get_image().save_png(dir.path_join(n + ".png"))
	print("vinestills: saved %s" % n)


func _go() -> void:
	# the default room is placed first; the --world file is swapped in once its thread finishes: wait for the swap (a node named TheaterRock)
	var end := Time.get_ticks_msec() + 120000
	while Time.get_ticks_msec() < end and not (app.view != null and app.view.placement.get("screen") != null and app.view.world != null and app.view.world.find_child("TheaterRock", true, false) != null):
		await get_tree().process_frame
	if app.view == null or app.view.world == null or app.view.world.find_child("TheaterRock", true, false) == null:
		print("vinestills: FAIL world not placed")
		_done(1)
		return
	var view = app.view
	for cl in app.find_children("*", "CanvasLayer", true, false):
		cl.visible = false
	for lb in app.find_children("*", "Label3D", true, false):
		lb.visible = false
	if app.local_body != null and app.local_body.body != null:
		app.local_body.body.visible = false
	var focus = JSON.parse_string(FileAccess.get_file_as_string(world_path + ".focus.json"))
	var screen_node := get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	var sm := StandardMaterial3D.new()
	sm.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	screen_node.material_override = sm
	var al := screen_node.get_node_or_null("ScreenLight") as AreaLight3D
	var we := view.world.get_node_or_null("WorldEnvironment") as WorldEnvironment
	var env := we.environment
	env.ssao_enabled = true
	env.ssao_radius = 0.5
	env.ssao_intensity = 1.5
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.02, 0.02, 0.025)
	env.ambient_light_energy = 0.12
	env.tonemap_mode = Environment.TONE_MAPPER_FILMIC
	for l in view.world.find_children("*", "DirectionalLight3D", true, false):
		(l as DirectionalLight3D).light_energy = 0.0
	var tex := _frame()
	sm.albedo_texture = tex
	sm.albedo_color = Color(0.6, 0.6, 0.6)  # a dim film frame
	var base_energy := al.light_energy if al else 0.0
	if al:
		al.light_energy = base_energy * 6.0
		al.area_texture = tex
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	cam.near = 0.02
	cam.far = 60.0
	add_child(cam)
	cam.current = true
	for v in ["room", "close", "mid"]:
		if not focus.has(v):
			continue
		var f: Dictionary = focus[v]
		cam.fov = float(f.get("fov", 70))
		cam.global_position = Vector3(f.pos[0], f.pos[1], f.pos[2])
		cam.look_at(Vector3(f.look[0], f.look[1], f.look[2]), Vector3.UP)
		await _snap(v)
	var inf := FileAccess.open(dir.path_join("info.json"), FileAccess.WRITE)
	inf.store_string(JSON.stringify({"area_light": al != null, "light_energy": base_energy * 3.0, "ssr": env.ssr_enabled}))
	inf.close()
	_done(0)


func _done(code: int) -> void:
	var f := FileAccess.open(dir.path_join("worldstills.done"), FileAccess.WRITE)
	f.store_string("rc=%d\n" % code)
	f.close()
	get_tree().quit()
