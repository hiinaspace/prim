extends Node
## Theater judging loop (`--avatar-test worldstills5 --test-dir DIR --world PATH`, tools/theater-stills.py).
## A PRIM_world through the real client with a real film frame (env PRIM_STILLS_FRAME, a PNG/JPG) on the screen exactly as the client
## shows video (unshaded material, the same texture as the ScreenLight's area_texture), the world's own materials, ambient and light.
## No sun, no per-run ambient or tonemap override. Outputs, in DIR:
##   <view>.png                 the judged views (seat, back, rock close at 0.5 m, floor at 45 degrees, pair-off, pair-on)
##   m-<view>-off|on.png        the measurement views
##   measure.json               mean linear luminance of the measurement views with the screen light at energy 0 and at its set energy
##   info.json, worldstills.done
## PRIM_STILLS_ENERGY scales the world's own light energy (default 1.0); PRIM_STILLS_ONLY=measure skips the judged views.

const Body := preload("res://avatar/body.gd")
const PrimWorld := preload("res://world/prim_world.gd")
var app
var dir := ""
var cam: Camera3D


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "WorldStills5"
	_go.call_deferred()


func _snap(n: String) -> Image:
	for i in 10:
		await get_tree().process_frame
	await RenderingServer.frame_post_draw
	var img := get_viewport().get_texture().get_image()
	if n != "":
		img.save_png(dir.path_join(n + ".png"))
	return img


## Mean linear luminance (Rec. 709 on the sRGB-decoded pixels) of the image.
static func mean_lum(img: Image) -> float:
	var s := img.duplicate() as Image
	s.convert(Image.FORMAT_RGB8)
	s.resize(320, 180, Image.INTERPOLATE_BILINEAR)
	var sum := 0.0
	for y in 180:
		for x in 320:
			var c := s.get_pixel(x, y).srgb_to_linear()
			sum += 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
	return sum / (320.0 * 180.0)


func _look(from: Vector3, to: Vector3, fov: float) -> void:
	cam.fov = fov
	cam.global_position = from
	cam.look_at(to, Vector3.UP)


func _go() -> void:
	# `--world` loads on a thread while the default room is up: wait for the world that was asked for
	var end := Time.get_ticks_msec() + 120000
	while Time.get_ticks_msec() < end and not (app.view != null and app.view.placement.get("screen") != null
			and app.view.switcher.current_id != "greybox" and app.view.switcher.state == "idle"):
		await get_tree().process_frame
	for i in 20:
		await get_tree().process_frame
	if app.view == null or app.view.placement.get("screen") == null:
		print("worldstills5: FAIL world not placed")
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
	var al := screen_node.get_node_or_null("ScreenLight") as AreaLight3D
	var frame_path := OS.get_environment("PRIM_STILLS_FRAME")
	var img: Image = Image.load_from_file(frame_path) if frame_path != "" else null
	if img == null:
		print("worldstills5: FAIL no film frame (PRIM_STILLS_FRAME=%s)" % frame_path)
		_done(1)
		return
	img.convert(Image.FORMAT_RGB8)
	var tex := ImageTexture.create_from_image(img)
	var sm := StandardMaterial3D.new() # as media/room_video.gd _show_screen
	sm.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	sm.albedo_texture = tex
	sm.albedo_texture_force_srgb = true
	screen_node.material_override = sm
	if al:
		al.area_texture = tex
	for l in view.world.find_children("*", "DirectionalLight3D", true, false):
		(l as DirectionalLight3D).light_energy = 0.0
	var scale_s := OS.get_environment("PRIM_STILLS_ENERGY")
	var set_energy := 0.0
	if al:
		set_energy = al.light_energy * (float(scale_s) if scale_s != "" else 1.0)
		al.light_energy = set_energy
	# experiments (not for the judged stills): PRIM_STILLS_PARAMS='{"name": value}' sets shader parameters on every ShaderMaterial;
	# PRIM_STILLS_STD=1 swaps every ShaderMaterial for a plain grey StandardMaterial3D
	var pj := OS.get_environment("PRIM_STILLS_PARAMS")
	if pj != "":
		PrimWorld.apply_options(view.world, {"shader_params": JSON.parse_string(pj)})
	if OS.get_environment("PRIM_STILLS_STD") == "1":
		for mi in view.world.find_children("*", "MeshInstance3D", true, false):
			var mesh: Mesh = (mi as MeshInstance3D).mesh
			for i in mesh.get_surface_count():
				if mesh.surface_get_material(i) is ShaderMaterial:
					var std := StandardMaterial3D.new()
					std.albedo_color = Color(0.3, 0.3, 0.3)
					std.roughness = 0.9
					mesh.surface_set_material(i, std)
	var we := view.world.get_node_or_null("WorldEnvironment") as WorldEnvironment
	_write("info.json", {"area_light": al != null, "light_energy": set_energy, "ssr": we.environment.ssr_enabled if we else false,
		"ambient_energy": we.environment.ambient_light_energy if we else -1.0, "tonemap": we.environment.tonemap_mode if we else -1,
		"frame": frame_path.get_file()})
	cam = Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	cam.near = 0.03
	cam.far = 60.0
	add_child(cam)
	cam.current = true
	var seat := Vector3(0.0, 1.15, 2.0)
	var measure := {}
	var only_measure := OS.get_environment("PRIM_STILLS_ONLY") == "measure"
	# measurement views: [name, from, to, fov]; none shows the screen itself
	var mviews := [
		["rock-near", Vector3(-2.6, 1.6, -4.6), Vector3(-4.2, 1.6, -4.6), 70.0],  # side wall by the screen, ~1.5 m from it
		["rock-mid", Vector3(-2.6, 1.6, -2.0), Vector3(-4.2, 1.6, -2.0), 70.0],   # side wall mid room
		["rock-far", Vector3(-2.6, 1.6, 3.0), Vector3(-4.2, 1.6, 3.0), 70.0],     # side wall by the seats
		["rock-ceiling", Vector3(0.0, 1.6, -2.0), Vector3(0.0, 4.0, -4.5), 80.0], # vault in front of the screen
		["floor", Vector3(2.0, 1.7, -2.0), Vector3(2.5, 0.0, -3.4), 70.0]]        # floor at 45 degrees beside the screen
	for mv in mviews:
		_look(mv[1], mv[2], mv[3])
		var r := {}
		for state in ["off", "on"]:
			if al:
				al.light_energy = 0.0 if state == "off" else set_energy
			var im: Image = await _snap("" if only_measure else "m-%s-%s" % [mv[0], state])
			r[state] = mean_lum(im)
		r["delta"] = r.on - r.off
		r["ratio"] = r.on / maxf(r.off, 1e-6)
		measure[mv[0]] = r
	_write("measure.json", measure)
	if al:
		al.light_energy = set_energy
	if not only_measure:
		var views := [
			["seat", seat, seat + Vector3(0, 0.1, -10), 70.0],
			["back", Vector3(0.0, 1.7, -4.8), Vector3(0.0, 2.2, 6.0), 75.0],
			["rock", Vector3(-2.5, 1.45, -2.8), Vector3(-3.5, 1.45, -2.8), 70.0],
			["floor", Vector3(1.2, 1.7, 0.5), Vector3(1.2, 0.0, -1.2), 70.0]]
		for v in views:
			_look(v[1], v[2], v[3])
			await _snap(v[0])
		# light off / on, same view: from the seat, turned toward the left wall and the screen's corner
		_look(seat, seat + Vector3(-4.0, 0.9, -8.0), 80.0)
		if al:
			al.light_energy = 0.0
		await _snap("pair-off")
		if al:
			al.light_energy = set_energy
		await _snap("pair-on")
	_done(0)


func _write(n: String, d: Dictionary) -> void:
	var f := FileAccess.open(dir.path_join(n), FileAccess.WRITE)
	f.store_string(JSON.stringify(d, "  "))
	f.close()


func _done(code: int) -> void:
	var f := FileAccess.open(dir.path_join("worldstills.done"), FileAccess.WRITE)
	f.store_string("rc=%d\n" % code)
	f.close()
	get_tree().quit()
