extends Node
## Iteration-4 stills of a PRIM_world through the real client (`--avatar-test worldstills4 --test-dir DIR --world PATH`, tools/grown-stills.py --mode worldstills4).
## The world's own materials, area light (PrimWorld.add_screen_light) and SSR setting are used as loaded; only the ambient, the sun and the
## screen picture are set per state: film-warm and film-cool (room dark, screen bright, the area light carries the picture's colour into the room)
## and work (neutral light). Five fixed views (same for every world, so before/after pairs match): 1-screen from spawn, 2-back from spawn turned around, 3-rock 0.5 m from a rock face, 4-floor from eye height looking down 45 degrees, 5-glow a closer look at the back wall (iteration 5). One state (film-warm). DIR/<n>-<view>.png.

const Body := preload("res://avatar/body.gd")
const PrimWorld := preload("res://world/prim_world.gd")
var app
var dir := ""


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "WorldStills4"
	_go.call_deferred()


func _frame(kind: String) -> ImageTexture:
	var img := Image.create(1280, 720, false, Image.FORMAT_RGB8)
	for y in 720:
		var t := float(y) / 719.0
		var c := Color(1.0, 0.55 + 0.3 * (1.0 - t), 0.18 + 0.25 * (1.0 - t)) if kind == "warm" else Color(0.15 + 0.2 * t, 0.55 + 0.3 * (1.0 - t), 1.0)
		img.fill_rect(Rect2i(0, y, 1280, 1), c)
	var hi := Color(1.0, 0.95, 0.8) if kind == "warm" else Color(0.85, 0.97, 1.0)
	img.fill_rect(Rect2i(440, 170, 400, 380), hi)
	img.fill_rect(Rect2i(0, 0, 1280, 8), Color.WHITE)
	return ImageTexture.create_from_image(img)


func _snap(n: String) -> void:
	for i in 8:
		await get_tree().process_frame
	await RenderingServer.frame_post_draw
	var img := get_viewport().get_texture().get_image()
	img.save_png(dir.path_join(n + ".png"))
	print("worldstills4: saved %s" % n)


func _go() -> void:
	var end := Time.get_ticks_msec() + 60000
	while Time.get_ticks_msec() < end and not (app.view != null and app.view.placement.get("screen") != null):
		await get_tree().process_frame
	if app.view == null or app.view.placement.get("screen") == null:
		print("worldstills4: FAIL world not placed")
		_done(1)
		return
	var view = app.view
	for cl in app.find_children("*", "CanvasLayer", true, false):
		cl.visible = false
	for lb in app.find_children("*", "Label3D", true, false):
		lb.visible = false
	if app.local_body != null and app.local_body.body != null:
		app.local_body.body.visible = false
	var screen_node := get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	var sm := StandardMaterial3D.new()
	sm.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	screen_node.material_override = sm
	var al := screen_node.get_node_or_null("ScreenLight") as AreaLight3D
	var we := view.world.get_node_or_null("WorldEnvironment") as WorldEnvironment
	var env := we.environment
	env.ssao_enabled = true
	env.ssao_radius = 1.0
	env.ssao_intensity = 2.0
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.02, 0.02, 0.025)
	var sun: Array = view.world.find_children("*", "DirectionalLight3D", true, false)
	var info := {"area_light": al != null, "ssr": env.ssr_enabled, "light_energy": al.light_energy if al else 0.0}
	var f := FileAccess.open(dir.path_join("info.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify(info))
	f.close()
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	cam.near = 0.03
	cam.far = 60.0
	add_child(cam)
	cam.current = true
	var eye: Vector3 = view.spawn_transform().origin + Vector3(0, 1.7, 0)
	var views := [
		["1-screen", eye, eye + Vector3(0, 0, -10), 70.0, Vector3.UP],
		["2-back", eye, eye + Vector3(0, 0.3, 10), 75.0, Vector3.UP],
		["3-rock", Vector3(-2.801, 1.389, 0.948), Vector3(-3.272, 1.4, 0.781), 70.0, Vector3.UP],
		["4-floor", Vector3(1.0, 1.7, 1.5), Vector3(1.0, 0.0, -0.2), 70.0, Vector3.UP],
		["5-glow", Vector3(0.0, 1.7, 1.5), Vector3(2.8, 2.4, 6.0), 62.0, Vector3.UP],
		["6-graze", Vector3(2.4, 1.6, 0.0), Vector3(4.4, 1.8, 5.0), 70.0, Vector3.UP]]
	var tex := _frame("warm")
	sm.albedo_texture = tex
	sm.albedo_color = Color.WHITE
	env.ambient_light_energy = 0.12
	for l in sun:
		(l as DirectionalLight3D).light_energy = 0.0
	if al:
		al.light_energy = float(info.light_energy) * 6.0
		al.area_texture = tex
	env.tonemap_mode = Environment.TONE_MAPPER_FILMIC
	# iteration 7: frame time per view (viewport render time, vsync off), written to frametime.json
	DisplayServer.window_set_vsync_mode(DisplayServer.VSYNC_DISABLED)
	Engine.max_fps = 0
	var vp := get_viewport().get_viewport_rid()
	RenderingServer.viewport_set_measure_render_time(vp, true)
	var ft := {}
	for v in views:
		cam.fov = v[3]
		cam.global_position = v[1]
		cam.look_at(v[2], v[4])
		await _snap(v[0])
		for i in 30:
			await get_tree().process_frame
		var gpu := 0.0
		var cpu := 0.0
		var t0 := Time.get_ticks_usec()
		for i in 120:
			await get_tree().process_frame
			gpu += RenderingServer.viewport_get_measured_render_time_gpu(vp)
			cpu += RenderingServer.viewport_get_measured_render_time_cpu(vp)
		ft[v[0]] = {"gpu_ms": gpu / 120.0, "cpu_ms": cpu / 120.0, "wall_ms": float(Time.get_ticks_usec() - t0) / 120000.0}
	var ff := FileAccess.open(dir.path_join("frametime.json"), FileAccess.WRITE)
	ff.store_string(JSON.stringify(ft))
	ff.close()
	_done(0)


func _done(code: int) -> void:
	var f := FileAccess.open(dir.path_join("worldstills.done"), FileAccess.WRITE)
	f.store_string("rc=%d\n" % code)
	f.close()
	get_tree().quit()
