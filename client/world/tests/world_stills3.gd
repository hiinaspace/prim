extends Node
## Iteration-3 stills of a PRIM_world through the real client (`--avatar-test worldstills3 --test-dir DIR --world PATH`, tools/grown-stills.py --mode 3).
## The world's own materials, area light (PrimWorld.add_screen_light) and SSR setting are used as loaded; only the ambient, the sun and the
## screen picture are set per state: film-warm and film-cool (room dark, screen bright, the area light carries the picture's colour into the room)
## and work (neutral light). Views from the world's sidecar json "cameras": 1-screen 2-up 3-side 4-rock 5-rib 6-corner. DIR/<state>_<n>-<view>.png.

const Body := preload("res://avatar/body.gd")
const PrimWorld := preload("res://world/prim_world.gd")
var app
var dir := ""


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "WorldStills3"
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
	print("worldstills3: saved %s" % n)


func _go() -> void:
	var end := Time.get_ticks_msec() + 60000
	while Time.get_ticks_msec() < end and not (app.view != null and app.view.placement.get("screen") != null):
		await get_tree().process_frame
	if app.view == null or app.view.placement.get("screen") == null:
		print("worldstills3: FAIL world not placed")
		_done(1)
		return
	var view = app.view
	var wpath := PrimWorld.requested_path(OS.get_cmdline_user_args(), OS.get_environment("PRIM_WORLD"))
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
	var cams := {}
	var jf := wpath.get_basename() + ".json"
	if FileAccess.file_exists(jf):
		var j = JSON.parse_string(FileAccess.get_file_as_string(jf))
		if j is Dictionary and j.has("cameras"):
			cams = j["cameras"]
	var info := {"area_light": al != null, "ssr": env.ssr_enabled, "light_energy": al.light_energy if al else 0.0, "cams": cams}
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
		["2-up", eye, eye + Vector3(0, 10, 0), 85.0, Vector3(0, 0, -1)],
		["3-side", eye, eye + Vector3(10, 2.2, 0.5), 75.0, Vector3.UP]]
	for k in [["4-rock", "rock_close"], ["5-rib", "rib_close"], ["6-corner", "corner"]]:
		var c: Dictionary = cams.get(k[1], {})
		if c.is_empty():
			continue
		views.append([k[0], Vector3(c.pos[0], c.pos[1], c.pos[2]), Vector3(c.look[0], c.look[1], c.look[2]), float(c.get("fov", 75)), Vector3.UP])
	for st in ["film-warm", "film-cool", "work"]:
		var warm: bool = st == "film-warm"
		if st == "work":
			sm.albedo_texture = _frame("warm")
			sm.albedo_color = Color(0.6, 0.6, 0.6)
			env.ambient_light_energy = 2.2
			for l in sun:
				(l as DirectionalLight3D).light_energy = 1.2
			if al:
				al.light_energy = 0.0
		else:
			var tex := _frame("warm" if warm else "cool")
			sm.albedo_texture = tex
			sm.albedo_color = Color.WHITE
			env.ambient_light_energy = 0.12
			for l in sun:
				(l as DirectionalLight3D).light_energy = 0.0
			if al:
				al.light_energy = float(info.light_energy) * 6.0
				al.area_texture = tex
		env.tonemap_mode = Environment.TONE_MAPPER_FILMIC
		for v in views:
			cam.fov = v[3]
			cam.global_position = v[1]
			cam.look_at(v[2], v[4])
			await _snap("%s_%s" % [st, v[0]])
	_done(0)


func _done(code: int) -> void:
	var f := FileAccess.open(dir.path_join("worldstills.done"), FileAccess.WRITE)
	f.store_string("rc=%d\n" % code)
	f.close()
	get_tree().quit()
