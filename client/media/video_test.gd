extends Node
## Test driver for the screen video (--video-test DIR). A harness appends one command per line
## to DIR/cmd.txt; this node runs them through the same calls the menu buttons use, points the
## camera at the screen, and records what the screen shows:
##   load SRC | play | pause | toggle | seekto T | seekby DT | cap MS|off | menu on|off | shot NAME | quit
##   DIR/cap-<unix_ms>.png   crop of the rendered screen at that wall-clock moment
##   DIR/state.jsonl         position / paused / state / view every 100 ms
## Decoding the crops (tools/blockclock_decode.py) is the oracle; nothing here judges.

var main
var video
var dir := ""
var _lines_done := 0
var _cap_ms := 0
var _cap_busy := false
var _next_cap := 0.0
var _state_t := 0.0
var _file: FileAccess


func run(m, v, d: String) -> void:
	main = m
	video = v
	dir = d
	DirAccess.make_dir_recursive_absolute(dir)
	_file = FileAccess.open(dir.path_join("state.jsonl"), FileAccess.WRITE)
	print("video-test: dir=%s available=%s" % [dir, video.available])


func _process(dt: float) -> void:
	_poll_cmds()
	_aim()
	_state_t -= dt
	if _state_t <= 0.0 and video.available:
		_state_t = 0.1
		var v: Dictionary = video.cowatch.view()
		var r: Dictionary = video.last_report
		_file.store_line(JSON.stringify({"t": Time.get_unix_time_from_system(), "pos": video.position_s(), "paused": video.is_paused(),
			"state": r.get("state", ""), "view": v, "src": video.current_source, "token": video.token, "notice": video.notice_text}))
		_file.flush()
	if _cap_ms > 0 and not _cap_busy and Time.get_ticks_msec() >= _next_cap:
		_capture()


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
		"cap": _cap_ms = 0 if arg == "off" else int(arg)
		"menu": _clean(arg != "off")
		"shot": _shot.call_deferred(arg)
		"quit": get_tree().quit()


## Camera straight in front of the screen so it fills about 60% of the window width.
func _aim() -> void:
	var s := get_tree().get_first_node_in_group("prim_screen")
	if s == null or not (s is MeshInstance3D) or main.camera == null:
		return
	var mi := s as MeshInstance3D
	var c: Vector3 = mi.global_transform * mi.mesh.get_aabb().get_center()
	var n: Vector3 = mi.global_transform.basis.z.normalized()
	var w: float = mi.mesh.get_aabb().size.x * mi.global_transform.basis.get_scale().x
	if w < 0.01:
		w = mi.mesh.get_aabb().size.y * mi.global_transform.basis.get_scale().y * 1.78
	var d := w * 1.1
	main.camera.global_position = c + n * d
	main.camera.look_at(c)


## "menu off": nothing but the screen in the capture (menu, roster text, peers' avatars hidden).
func _clean(show: bool) -> void:
	main.menu.visible = show
	main.avatars.visible = show
	if main.view != null and main.view.get("board") != null:
		main.view.board.visible = show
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
