extends Node
## Test driver for the screen video (--video-test DIR). A harness appends one command per line
## to DIR/cmd.txt; this node runs them through the same calls the menu buttons use, points the
## camera at the screen, and records what the screen shows:
##   load SRC | play | pause | toggle | seekto T | seekby DT | cap MS|off | menu on|off | shot NAME | quit
##   aim on|off (off: stop placing the camera or XR origin; the head's own pose then decides what it faces)
##   turn DEG (head turned DEG counter-clockwise from facing the screen) | audio spatial|direct
##   DIR/cap-<unix_ms>.png   crop of the rendered screen at that wall-clock moment
##   DIR/state.jsonl         position / paused / state / view every 100 ms
##   ft on|off               DIR/frames.jsonl: one line per rendered frame, [unix time, frame time in microseconds]
## Decoding the crops (tools/blockclock_decode.py) is the oracle; nothing here judges.

var main
var video
var dir := ""
var _lines_done := 0
var _cap_ms := 0
var _turn_deg := 0.0
var _aim_on := true
var _cap_busy := false
var _next_cap := 0.0
var _state_t := 0.0
var _file: FileAccess
var _ft_file: FileAccess
var _ft_last_us := 0
var _ft_n := 0
var _vr_log: FileAccess
var crop # addons/xrprobe/eye_crop.gd, attached when the session is OpenXR
var xrprobe: XRProbe


func run(m, v, d: String) -> void:
	main = m
	video = v
	dir = d
	DirAccess.make_dir_recursive_absolute(dir)
	_file = FileAccess.open(dir.path_join("state.jsonl"), FileAccess.WRITE)
	print("video-test: dir=%s available=%s xr=%s" % [dir, video.available, main.xr_active])
	if main.xr_active:
		_vr_setup.call_deferred()


func _process(dt: float) -> void:
	if _ft_file != null:
		var us := Time.get_ticks_usec()
		if _ft_last_us > 0:
			_ft_file.store_line("[%.3f,%d]" % [Time.get_unix_time_from_system(), us - _ft_last_us])
			_ft_n += 1
			if _ft_n % 60 == 0:
				_ft_file.flush()
		_ft_last_us = us
	_poll_cmds()
	_aim()
	if _pcam_arg != "" and main.video_panel != null and main.camera != null:
		_pcam(_pcam_arg) # re-applied each frame: the spawn placement and the walk code also set the camera
	_state_t -= dt
	if _state_t <= 0.0 and video.available:
		_state_t = 0.1
		var v: Dictionary = video.cowatch.view()
		var r: Dictionary = video.last_report
		var ad: Dictionary = video.player.get_audio_diagnostics()
		_file.store_line(JSON.stringify({"t": Time.get_unix_time_from_system(), "pos": video.position_s(), "paused": video.is_paused(),
			"state": r.get("state", ""), "view": v, "src": video.current_source, "token": video.token, "notice": video.notice_text,
			"panel": _panel_state(), "dur": video.duration_s(), "frames": Engine.get_process_frames(), "pn": video.last_now, "pn_max_us": video.pn_dur_max_us, "cmds": video.cmd_counts, "gated": video._start_gated, "vw": video.player.get_video_width(), "mpv_loads": video.mpv_loads, "loads": video.cmd_log.filter(func(e): return e[1] == "load").map(func(e): return [snappedf(e[0], 0.1), e[2]]), "age": video.last_age, "movie": video.movie.stats(),
			"audio": {"underruns": ad.get("underrun_count", -1), "queued": ad.get("max_queued_frames", -1),
				"pulls": ad.get("pull_calls_per_channel", []), "consumed": ad.get("consumed_frames_per_channel", []), "gen": ad.get("generation", -1)}}))
		_file.flush()
	if _cap_ms > 0 and not _cap_busy and Time.get_ticks_msec() >= _next_cap:
		_capture()


## The panel's real input path: events go into the window as the mouse would send them, through the camera onto the
## quad (panel_host.gd). `pcam seat|close|screen|X Y Z LX LY LZ` puts the camera (the panel is a board in the world).
var _pcam_arg := ""


func _pcam(arg: String) -> void:
	_aim_on = false
	var host = main.video_panel
	var c: Vector3 = host.global_position
	var n: Vector3 = host.global_transform.basis.z
	var cam: Vector3
	var look: Vector3 = c
	match arg:
		"seat":
			cam = c + n * 2.4 + Vector3(0, -0.15, 0)
		"close":
			cam = c + n * 0.9 + Vector3(0.1, 0.0, 0)
		"screen":
			_aim_on = true
			_pcam_arg = ""
			return
		_:
			var f := arg.split(" ", false)
			cam = Vector3(float(f[0]), float(f[1]), float(f[2]))
			look = Vector3(float(f[3]), float(f[4]), float(f[5]))
	if main.menu != null and main.menu.has_method("set_open") and main.menu.open:
		main.menu.set_open(false)
	main.camera.global_position = cam
	main.camera.look_at(look)
	if main.mover != null:
		main.mover.yaw = main.camera.rotation.y
		main.mover.pitch = main.camera.rotation.x


func _pt(px: Vector2) -> Vector2:
	return main.video_panel.screen_of_px(main.camera, px)


func _mouse(pos: Vector2, down = null) -> void:
	var ev: InputEvent
	if down == null:
		var m := InputEventMouseMotion.new()
		m.position = pos
		m.global_position = pos
		m.button_mask = MOUSE_BUTTON_MASK_LEFT if _held else 0
		ev = m
	else:
		var b := InputEventMouseButton.new()
		b.position = pos
		b.global_position = pos
		b.button_index = MOUSE_BUTTON_LEFT
		b.pressed = down
		b.button_mask = MOUSE_BUTTON_MASK_LEFT if down else 0
		_held = down
		ev = b
	Input.parse_input_event(ev)


var _held := false


func _pclick(id: String) -> void:
	var c: Control = main.video_panel.panel.ctl(id)
	if c == null:
		print("video-test: no panel control %s" % id)
		return
	var p := _pt(c.get_global_rect().get_center())
	print("video-test: pclick %s rect=%s -> window %s cam=%s host=%s quad=%s vis=%s world=%s" % [id, c.get_global_rect(), p, main.camera.global_position, main.video_panel.global_transform, main.video_panel.quad.global_transform.origin, main.video_panel.quad.is_visible_in_tree(), main.view.placement.get("video_panel")])
	_mouse(p)
	await get_tree().process_frame
	_mouse(p, true)
	await get_tree().process_frame
	_mouse(p, false)


## A click (f0 == f1) or a drag along a bar of the panel (`seek` or `volume`), by fraction of its width.
func _pbar(id: String, f0: float, f1: float) -> void:
	var c: Control = main.video_panel.panel.ctl(id)
	var r := c.get_global_rect()
	var y := r.get_center().y
	var a := _pt(Vector2(r.position.x + r.size.x * f0, y))
	var b := _pt(Vector2(r.position.x + r.size.x * f1, y))
	_mouse(a)
	await get_tree().process_frame
	_mouse(a, true)
	for i in range(1, 9):
		if f0 != f1:
			await get_tree().create_timer(0.1).timeout
			_mouse(a.lerp(b, i / 8.0))
	await get_tree().process_frame
	_mouse(b, false)


func _pdrag(arg: String) -> void:
	var f := arg.split(" ", false)
	await _pbar(f[0], float(f[1]), float(f[2]))


func _panel_state() -> Dictionary:
	var host = main.video_panel
	if host == null:
		return {}
	var p = host.panel
	return {"status": p._status.text if p._status.visible else "", "title": p._title.text if p._title.visible else "",
		"time": p._time.text if p._time.visible else "", "seek": p._seek.value, "seek_on": p._seek.enabled, "popup": p._popup.visible,
		"url": p.url_text(), "queue": p.playlist.size(), "urls": p.playlist.entries.map(func(e): return e.url), "shared": p.shared, "pending": p.playlist.pending_ops.size(), "record_rev": p.playlist.record_rev, "current": p.playlist.current, "vol": p._vol_pct, "visible": host.visible, "marker": main.view != null and main.view.placement.get("video_panel") != null,
		"play_kind": p.ctl("play").kind, "starts": p.starts, "loaded_token": p._loaded_token}


func _poll_cmds() -> void:
	var path := dir.path_join("cmd.txt")
	if not FileAccess.file_exists(path):
		return
	var lines := FileAccess.get_file_as_string(path).split("\n", false)
	while _lines_done < lines.size():
		_run(lines[_lines_done].strip_edges())
		_lines_done += 1


func _run(line: String) -> void:
	var p := line.split(" ", false, 1)
	if p.is_empty():
		return
	var arg: String = p[1] if p.size() > 1 else ""
	print("video-test: cmd %s" % line)
	match p[0]:
		"load": video.load_source(arg)
		"play": video.play()
		"pause": video.pause()
		"toggle": video.toggle()
		"seekto": video.seek_to(float(arg))
		"seekby": video.seek_by(float(arg))
		"fps": Engine.max_fps = int(arg)
		"ft":
			if arg != "off" and _ft_file == null:
				_ft_file = FileAccess.open(dir.path_join("frames.jsonl"), FileAccess.WRITE)
				_ft_last_us = 0
			elif arg == "off" and _ft_file != null:
				_ft_file.flush()
				_ft_file = null
		"stall": OS.delay_msec(int(arg)) # block the main thread, as a compositor that withholds frame callbacks does
		"turn": _turn_deg = float(arg)
		"aim": _aim_on = arg != "off"
		"audio": video.set_spatial(arg != "direct")
		"cap": _cap_ms = 0 if arg == "off" else int(arg)
		"menu": _clean(arg != "off")
		"shot": _shot.call_deferred(arg)
		"screen": _screen_visible(arg != "off")
		"vrrun":
			var a := arg.split(" ", false)
			_vr_run.call_deferred(int(a[0]), int(a[1]))
		"pcam": _pcam_arg = arg
		"world": main.choose_world(arg)
		"ptext": main.video_panel.panel.set_url_text(arg)
		"pclick": _pclick.call_deferred(arg)
		"pseek": _pbar.call_deferred("seek", float(arg), float(arg))
		"pdrag": _pdrag.call_deferred(arg)
		"pvol": _pbar.call_deferred("volume", float(arg), float(arg))
		"quit":
			if xrprobe:
				xrprobe.event("end", {"failures": xrprobe.failures})
			get_tree().quit()


## Camera straight in front of the screen so it fills about 60% of the window width.
func _aim() -> void:
	if not _aim_on:
		return
	var s := get_tree().get_first_node_in_group("prim_screen")
	if s == null or not (s is MeshInstance3D) or main.camera == null:
		return
	var mi := s as MeshInstance3D
	var c: Vector3 = mi.global_transform * mi.mesh.get_aabb().get_center()
	var n: Vector3 = mi.global_transform.basis.z.normalized()
	var w: float = mi.mesh.get_aabb().size.x * mi.global_transform.basis.get_scale().x
	if w < 0.01:
		w = mi.mesh.get_aabb().size.y * mi.global_transform.basis.get_scale().y * 1.78
	var d := w * (float(OS.get_environment("PRIM_VR_DIST")) if main.xr_active and OS.get_environment("PRIM_VR_DIST") != "" else 1.1)
	if main.xr_active:
		# The headset pose is not ours to set: move the origin so the tracked head ends up in front of the screen.
		var pos := c + n * d
		var want := Transform3D(Basis.looking_at(c - pos, Vector3.UP) * Basis(Vector3.UP, deg_to_rad(_turn_deg)), pos)
		var origin: Node3D = main.xr_camera.get_parent()
		origin.global_transform = want * main.xr_camera.transform.affine_inverse()
		return
	main.camera.global_position = c + n * d
	main.camera.look_at(c)
	main.camera.rotate_y(deg_to_rad(_turn_deg))
	# desktop_move.gd rebuilds the camera basis from its own yaw and pitch every frame: hand it the aim.
	if main.mover != null:
		main.mover.yaw = main.camera.rotation.y
		main.mover.pitch = main.camera.rotation.x


## "menu off": nothing but the screen in the capture (menu, roster text, peers' avatars hidden).
func _clean(show: bool) -> void:
	main.menu.visible = show
	main.avatars.visible = show
	if main.view != null and main.view.get("board") != null:
		main.view.board.visible = show and main.view.board_wanted()
	if main.view != null and main.view.get("hud") != null:
		main.view.hud.visible = show


func _shot(name: String) -> void:
	await RenderingServer.frame_post_draw
	get_viewport().get_texture().get_image().save_png(dir.path_join("shot-%s.png" % name))


func _capture() -> void:
	_cap_busy = true
	await RenderingServer.frame_post_draw
	var t := Time.get_unix_time_from_system()
	var rect: Rect2 = video.screen_rect(main.camera)
	if rect.size.x > 20:
		var img := get_viewport().get_texture().get_image()
		var pad := rect.size * 0.05
		var r := rect.grow_individual(pad.x, pad.y, pad.x, pad.y).intersection(Rect2(Vector2.ZERO, img.get_size()))
		img.get_region(Rect2i(r)).save_png(dir.path_join("cap-%d.png" % int(t * 1000.0)))
	_next_cap = Time.get_ticks_msec() + _cap_ms
	_cap_busy = false


func _screen_visible(on: bool) -> void:
	var s := get_tree().get_first_node_in_group("prim_screen")
	if s != null:
		(s as Node3D).visible = on


## VR: per-eye crops of the eye buffers (what the headset gets), at native resolution.
func _vr_setup() -> void:
	xrprobe = XRProbe.new()
	main.add_child(xrprobe)
	xrprobe.attach(main.xr_camera)
	crop = preload("res://addons/xrprobe/eye_crop.gd").new()
	var cam: Camera3D = main.xr_camera
	var fx := cam.compositor.compositor_effects
	fx.append(crop)
	cam.compositor.compositor_effects = fx
	await xrprobe.boot_check()
	_vr_log = FileAccess.open(dir.path_join("vrcaps.jsonl"), FileAccess.WRITE)
	_vr_log.store_line(JSON.stringify({"kind": "ready", "t": Time.get_unix_time_from_system()}))
	_vr_log.flush()
	print("video-test: vr ready")


func _save_floats(arr: PackedFloat32Array, w: int, h: int, path: String) -> void:
	var img := Image.create_from_data(w, h, false, Image.FORMAT_RGBAF, arr.to_byte_array())
	img.convert(Image.FORMAT_RGBA8)
	img.save_png(path)


func _vr_run(count: int, ms: int) -> void:
	while crop == null or _vr_log == null:
		await get_tree().process_frame
	var rs := (OS.get_environment("PRIM_VR_RECT") if OS.get_environment("PRIM_VR_RECT") != "" else "0.1,0.2,0.8,0.6").split(",")
	var rect := Rect2(float(rs[0]), float(rs[1]), float(rs[2]), float(rs[3]))
	for i in count:
		crop.request(rect, "v%d" % i)
		var cap := {}
		for _n in 90:
			await get_tree().process_frame
			cap = crop.take()
			if not cap.is_empty():
				break
		if cap.is_empty():
			_vr_log.store_line(JSON.stringify({"kind": "cap", "i": i, "error": "no capture"}))
			_vr_log.flush()
			continue
		var files := []
		for e in cap.eyes.size():
			var f := "vr-%03d-%s.png" % [i, ["L", "R"][e]]
			_save_floats(cap.eyes[e], cap.dim.x, cap.dim.y, dir.path_join(f))
			files.append(f)
		_vr_log.store_line(JSON.stringify({"kind": "cap", "i": i, "t": Time.get_unix_time_from_system(), "files": files,
			"buf": [cap.size.x, cap.size.y], "dim": [cap.dim.x, cap.dim.y], "pos": video.position_s(), "paused": video.is_paused(),
			"render_frame": cap.frame, "error": cap.error}))
		_vr_log.flush()
		await get_tree().create_timer(ms / 1000.0).timeout
	_vr_log.store_line(JSON.stringify({"kind": "done", "t": Time.get_unix_time_from_system()}))
	_vr_log.flush()
