extends Node
## V1 oracle probe, driven by tools/test-voice-seats.py. Polls <test-dir>/cmd.txt (one command
## per line) and appends JSON lines to <test-dir>/probe.jsonl, every line stamped with
## PrimRt.mono_us() (CLOCK_MONOTONIC, the clock prim voice's out_t0_mono_us is on).
##   view X Y Z YAW_DEG   put the viewer's camera there (desktop_move owns yaw, so set that too)
##   shot NAME            PNGs of the viewport with and without avatars (their difference is where
##                        the avatar is drawn); logs the avatar's camera-local x and screen x
##   trace SECS           log the avatar's camera-local x and screen x every frame for SECS
##   quit
## The test reads geometry from the engine's own camera, not from the harness's arithmetic.

var app
var dir := ""
var _off := 0 # next command line
var _busy := false


func run(main, _mode: String, d: String) -> void:
	app = main
	dir = d
	name = "VoiceSeatTest"
	process_priority = -1000
	_log({"ev": "ready"})


func _log(v: Dictionary) -> void:
	v["mono_us"] = PrimRt.mono_us()
	var f := FileAccess.open(dir.path_join("probe.jsonl"), FileAccess.READ_WRITE if FileAccess.file_exists(dir.path_join("probe.jsonl")) else FileAccess.WRITE)
	f.seek_end()
	f.store_line(JSON.stringify(v))
	f.close()


func _geom() -> Dictionary:
	var cam: Camera3D = app.camera
	var keys: Array = app.avatars.visible_keys()
	var out := {"visible": keys.size(), "vw": get_viewport().get_visible_rect().size.x}
	if keys.is_empty():
		return out
	var p: Vector3 = app.avatars.head_position(keys[0])
	var local := cam.global_transform.affine_inverse() * p
	out["local_x"] = local.x
	out["local_z"] = local.z
	out["behind"] = cam.is_position_behind(p)
	out["screen_x"] = cam.unproject_position(p).x
	out["pos"] = [p.x, p.y, p.z]
	return out


func _process(_dt: float) -> void:
	if _busy:
		return
	var text := FileAccess.get_file_as_string(dir.path_join("cmd.txt"))
	var lines := text.split("\n")
	# The last element is empty when the file ends in a newline, else a half-written line.
	if _off >= lines.size() - 1:
		return
	var line := lines[_off]
	_off += 1
	_busy = true
	await _do(line.strip_edges())
	_busy = false


func _do(line: String) -> void:
	var w := line.split(" ", false)
	if w.is_empty():
		return
	match w[0]:
		"view":
			var cam: Camera3D = app.camera
			cam.position = Vector3(float(w[1]), float(w[2]), float(w[3]))
			app.mover.yaw = deg_to_rad(float(w[4]))
			app.mover.camera.basis = Basis.from_euler(Vector3(0.0, app.mover.yaw, 0.0))
			_log({"ev": "view", "cmd": line})
		"shot":
			await get_tree().process_frame
			await RenderingServer.frame_post_draw
			var with_img := get_viewport().get_texture().get_image()
			var g := _geom()
			app.avatars.visible = false
			for i in 3:
				await get_tree().process_frame
			await RenderingServer.frame_post_draw
			var without := get_viewport().get_texture().get_image()
			app.avatars.visible = true
			with_img.save_png(dir.path_join("%s.with.png" % w[1]))
			without.save_png(dir.path_join("%s.without.png" % w[1]))
			g["ev"] = "shot"
			g["name"] = w[1]
			_log(g)
		"trace":
			var end := Time.get_ticks_msec() + int(float(w[1]) * 1000.0)
			while Time.get_ticks_msec() < end:
				await get_tree().process_frame
				var g := _geom()
				g["ev"] = "trace"
				_log(g)
		"quit":
			_log({"ev": "quit"})
			get_tree().quit()
