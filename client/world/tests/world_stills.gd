extends Node
## Stills of any PRIM_world file through the real client (`--world PATH` / PRIM_WORLD), started with
## `--avatar-test worldstills --test-dir DIR` (tools/grown-stills.py). Still lighting only: SSAO on, a dim flat ambient, one shadowed
## omni light at the screen (the room lit by film), the screen showing a test frame. The world's own materials stay plain grey.
## Views (cameras come from the world's sidecar <world>.json "cameras" when present): 1-screen, 2-up, 3-side, 4-back, 5-corner, 6-section.
## DIR/<n>.png per view and DIR/worldstills.done when finished.

const Body := preload("res://avatar/body.gd")
const PrimWorld := preload("res://world/prim_world.gd")
var app
var dir := ""


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "WorldStills"
	_go.call_deferred()


func _pattern() -> ImageTexture:
	var img := Image.create(1280, 720, false, Image.FORMAT_RGB8)
	for y in 720:
		var t := float(y) / 719.0
		img.fill_rect(Rect2i(0, y, 1280, 1), Color(0.35 + 0.35 * (1.0 - t), 0.30 + 0.25 * (1.0 - t), 0.30 + 0.2 * t))
	img.fill_rect(Rect2i(430, 200, 420, 360), Color(0.9, 0.85, 0.7))
	img.fill_rect(Rect2i(0, 0, 1280, 8), Color.WHITE)
	img.fill_rect(Rect2i(0, 712, 1280, 8), Color.WHITE)
	return ImageTexture.create_from_image(img)


func _settle(n := 8) -> void:
	for i in n:
		await get_tree().process_frame
	await RenderingServer.frame_post_draw


func _snap(n: String) -> void:
	await _settle()
	var img := get_viewport().get_texture().get_image()
	img.save_png(dir.path_join(n + ".png"))
	print("worldstills: saved %s %dx%d" % [n, img.get_width(), img.get_height()])


func _go() -> void:
	var ok := false
	var end := Time.get_ticks_msec() + 60000
	while Time.get_ticks_msec() < end:
		if app.view != null and app.view.placement.get("screen") != null:
			ok = true
			break
		await get_tree().process_frame
	if not ok:
		print("worldstills: FAIL world not placed")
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
	var scr: Dictionary = view.placement.screen
	var screen_node := get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	var sm := StandardMaterial3D.new()
	sm.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	sm.albedo_texture = _pattern()
	screen_node.material_override = sm
	# still lighting
	var we := view.world.get_node_or_null("WorldEnvironment") as WorldEnvironment
	if we != null:
		var e := we.environment
		e.ambient_light_energy = 0.30
		e.ssao_enabled = true
		e.ssao_radius = 1.2
		e.ssao_intensity = 3.0
		e.ssao_power = 1.6
		e.ssao_detail = 0.8
		e.tonemap_mode = Environment.TONE_MAPPER_FILMIC
		e.background_mode = Environment.BG_COLOR
		e.background_color = Color(0.16, 0.16, 0.18)
	for l in view.world.find_children("*", "DirectionalLight3D", true, false):
		(l as DirectionalLight3D).light_energy = 0.08
	var spos: Vector3 = scr.pos
	var om := OmniLight3D.new()
	om.position = spos + Vector3(0, 0.0, 0.8)
	om.omni_range = 22.0
	om.light_energy = 3.2
	om.omni_attenuation = 1.0
	om.shadow_enabled = true
	om.shadow_bias = 0.04
	view.world.add_child(om)
	var cams := {}
	if wpath != "":
		var jf := wpath.get_basename() + ".json"
		if FileAccess.file_exists(jf):
			var j = JSON.parse_string(FileAccess.get_file_as_string(jf))
			if j is Dictionary and j.has("cameras"):
				cams = j["cameras"]
	var cam := Camera3D.new()
	cam.name = "StillsCamera"
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	cam.near = 0.05
	cam.far = 60.0
	add_child(cam)
	var sp: Transform3D = view.spawn_transform()
	var eye: Vector3 = sp.origin + Vector3(0, 1.7, 0)
	cam.fov = 70.0
	cam.global_position = eye
	cam.look_at(eye + Vector3(0, 0, -10), Vector3.UP)
	cam.current = true
	await _snap("1-screen")
	cam.fov = 85.0
	cam.look_at(eye + Vector3(0, 10, 0), Vector3(0, 0, -1))
	await _snap("2-up")
	cam.fov = 75.0
	cam.look_at(eye + Vector3(10, 2.2, 0.5), Vector3.UP)
	await _snap("3-side")
	cam.look_at(eye + Vector3(0, 1.4, 10), Vector3.UP)
	await _snap("4-back")
	var cc: Dictionary = cams.get("corner", {"pos": [-3.0, 1.7, 4.0], "look": [0.0, 1.5, -4.0], "fov": 75})
	cam.fov = float(cc.get("fov", 75))
	cam.global_position = Vector3(cc.pos[0], cc.pos[1], cc.pos[2])
	cam.look_at(Vector3(cc.look[0], cc.look[1], cc.look[2]), Vector3.UP)
	await _snap("5-corner")
	cam.projection = Camera3D.PROJECTION_ORTHOGONAL
	cam.size = 8.2
	cam.global_position = Vector3(0.0, 2.9, 0.5)
	cam.look_at(Vector3(-5.0, 2.9, 0.5), Vector3.UP)
	await _snap("6-section")
	_done(0)


func _done(code: int) -> void:
	var f := FileAccess.open(dir.path_join("worldstills.done"), FileAccess.WRITE)
	f.store_string("rc=%d\n" % code)
	f.close()
	get_tree().quit()
