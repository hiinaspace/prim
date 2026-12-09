extends Node
## `--avatar-test avatars --test-dir DIR` (tools/test-avatars-shots.py): rendered pictures of the Avatars page in the real
## desktop client, and the one check only pixels can make: what the turntable's own camera draws is a body, framed.
##
## PRIM_AVATAR names a folder of generated fixtures (copies of the bundled sample avatar under other names). Pictures (DIR/*.png):
## a the Avatars page with its entries, b the page with the turntable beside it after a pick, c the page after wearing,
## d the local body seen from the front (third-person layers), e the turntable's own texture. Checks (DIR/avatars.report.json):
## the texture is not empty, the body in it spans most of the picture's height and sits near its middle; wearing leaves the
## page showing "Wearing" on the picked entry. PRIM_FAULT=avatar-off-centre moves the framing: the centring check must fail.

const Body := preload("res://avatar/body.gd")

var app
var dir := ""
var checks: Array = []
var extra := {} # measured here: the worker's own time in this windowed run, the rendering thread model


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "AvatarShots"
	process_priority = -1000
	_go.call_deferred()


func _check(n: String, ok: bool, detail := {}) -> bool:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("avatar-shots: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail)])
	return ok


func _wait(pred: Callable, secs: float) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return pred.call()


func _frames(n: int) -> void:
	for _i in n:
		await get_tree().process_frame


func _shot(n: String) -> Image:
	await RenderingServer.frame_post_draw
	var img: Image = get_viewport().get_texture().get_image()
	img.save_png(dir.path_join(n + ".png"))
	return img


func _click(id: String) -> void:
	var vp = app.menu.voice_panel
	vp._do(vp.menu.activate(id))
	await _frames(4)


func _go() -> void:
	var picker = app.avatar_picker
	var ready: bool = await _wait(func(): return app.local_body != null and app.local_body.body != null and app.local_body._fitted and picker != null, 90.0)
	if not _check("the local body is wearing the default avatar and fitted", ready):
		_finish()
		return
	app.menu.set_open(true)
	await _frames(10)
	await _click("tab.avatars")
	await _frames(20)
	await _shot("a_avatars_page")
	var have := {}
	for e in picker.entries:
		have[str(e.name)] = true
	# counts and fixture-name flags only: the live list of names is never printed or written
	_check("the page lists the default and the fixtures", picker.entries.size() >= 4 and have.has("Alicia One"), {"entries": picker.entries.size()})
	var pick := "alicia-one"
	await _click("avatar.pick." + pick)
	var ok: bool = await _wait(func(): return picker.states.get(pick, "") == "ready", 120.0)
	_check("the pick is previewed", ok and picker.preview != null and picker.preview.has_model(), {"state": picker.states.get(pick, "")})
	await _frames(60) # the arms settle into the pose after some drawn frames under software rendering (the first few show the T-pose)
	var shot_b: Image = await _shot("b_turntable_beside_menu")
	var tex: Image = picker.preview.texture().get_image()
	tex.save_png(dir.path_join("e_turntable_texture.png"))
	_judge(tex)
	var panel: Control = app.menu._pv
	_check("the turntable panel is beside the menu window, inside the screen", panel != null and panel.visible and panel.position.x >= app.menu.voice_panel.position.x + app.menu.voice_panel.size.x and panel.position.x + panel.size.x <= float(shot_b.get_width()) + 1.0, {"panel": [panel.position.x, panel.size.x] if panel != null else []})
	if OS.get_environment("AVATAR_SHOTS_MODE") == "preview": # the quit-hang loop's arm that previews and does not wear
		_finish()
		return
	var old = app.local_body.body
	extra["job_ms"] = picker.last_job_ms
	extra["thread_model"] = ProjectSettings.get_setting("rendering/driver/threads/thread_model", "unset")
	await _click("avatar.wear")
	await _frames(40)
	_check("wearing swapped the local body", app.local_body.body != old and picker.worn_id == pick, {"worn": picker.worn_id})
	await _shot("c_page_after_wearing")
	app.menu.set_open(false)
	await _frames(20)
	# the local body from the front, third-person layers
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	cam.fov = 40.0
	app.add_child(cam)
	var b = app.local_body.body
	var at: Vector3 = b.global_position + Vector3(0, 1.0, 0)
	var fwd: Vector3 = -app.camera.global_transform.basis.z
	fwd.y = 0.0
	fwd = fwd.normalized() if fwd.length() > 0.01 else Vector3.FORWARD
	cam.global_position = at + fwd * 2.2 + Vector3(0, 0.3, 0)
	cam.look_at(at, Vector3.UP)
	cam.current = true
	await _frames(20)
	await _shot("d_local_body_after_wearing")
	app.camera.current = true
	cam.queue_free()
	_finish()


## What the turntable drew: not empty, the body spans most of the height and sits near the middle.
func _judge(tex: Image) -> void:
	var bg := Color(0.16, 0.17, 0.20)
	var w := tex.get_width()
	var h := tex.get_height()
	var n := 0
	var sx := 0.0
	var sy := 0.0
	var lo := Vector2(INF, INF)
	var hi := Vector2(-INF, -INF)
	for y in range(0, h, 2):
		for x in range(0, w, 2):
			var c := tex.get_pixel(x, y)
			if absf(c.r - bg.r) + absf(c.g - bg.g) + absf(c.b - bg.b) > 0.12:
				n += 1
				sx += x
				sy += y
				lo = lo.min(Vector2(x, y))
				hi = hi.max(Vector2(x, y))
	var cx := sx / maxf(n, 1.0)
	var cy := sy / maxf(n, 1.0)
	var rep := {"size": [w, h], "pixels": n, "centroid": [cx, cy], "box": [lo.x, lo.y, hi.x, hi.y]}
	var f := FileAccess.open(dir.path_join("avatars.texture.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify(rep, "  "))
	f.close()
	_check("the turntable's picture is not empty", n > 0.04 * (w / 2.0) * (h / 2.0), rep)
	_check("the body in it spans most of the picture's height, inside it", n > 0 and (hi.y - lo.y) > 0.6 * h and lo.y > 0.01 * h and hi.y < 0.99 * h, rep)
	_check("the body in it is roughly centred", n > 0 and absf(cx - w * 0.5) < 0.12 * w and absf((lo.y + hi.y) * 0.5 - h * 0.5) < 0.10 * h, rep)


func _finish() -> void:
	var fails := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(dir.path_join("avatars.report.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify({"checks": checks, "failures": fails, "fault": OS.get_environment("PRIM_FAULT"), "extra": extra}, "  "))
	f.close()
	print("avatar-shots: done, failures=%d" % fails)
	if OS.get_environment("AVATAR_SHOTS_HOLD") == "1": # the quit-hang loop closes the window from outside and times the exit
		return
	get_tree().quit(1 if fails else 0)
