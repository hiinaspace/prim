extends SceneTree
## The video panel through its real input path, headless: a fake room video (the one RoomVideo's panel-facing surface), the
## host with a desktop camera, and plain mouse events cast through the camera onto the quad and pushed into the panel's
## viewport (media/video_panel/panel_host.gd). No renderer is needed; layout and input are the engine's own.
##   godot --headless --xr-mode off --path client --script ../tools/test-video-panel.gd
## PRIM_PANEL_FAULT=no-advance seeds a fault in the fake (it never emits `ended`), to prove the advance checks can fail.

const Host := preload("res://media/video_panel/panel_host.gd")
const PanelS := preload("res://media/video_panel/video_panel.gd")

class FakeVideo extends Node:
	signal changed
	signal ended(token: int, source: String)
	var available := true
	var current_source := ""
	var token := 0
	var status_text := "Nothing loaded."
	var last_report := {}
	var loads: Array = []
	var seeks: Array = []
	var toggles := 0
	var plays := 0
	var vol := 100.0
	var paused := false
	func load_source(u: String) -> void:
		loads.append(u)
		current_source = u
		token += 1
		last_report = {"state": "loading", "position": 0.0, "duration": 0.0, "paused": false}
		paused = false
	func set_state(state: String, pos := 0.0, dur := 0.0, p := false) -> void:
		last_report = {"state": state, "position": pos, "duration": dur, "paused": p}
		paused = p
	func position_s() -> float: return float(last_report.get("position", 0.0))
	func duration_s() -> float: return float(last_report.get("duration", 0.0))
	func is_paused() -> bool: return paused
	func toggle() -> void:
		toggles += 1
		paused = not paused
		last_report["paused"] = paused
	func play() -> void:
		plays += 1
		paused = false
	func seek_to(s: float) -> void: seeks.append(s)
	func set_media_volume(p: float) -> void: vol = p
	func finish() -> void:
		set_state("ended", duration_s(), duration_s(), true)
		ended.emit(token, current_source)

var fails := 0
var host
var video
var cam: Camera3D
var panel


func ok(name: String, cond: bool, detail := "") -> void:
	if cond:
		print("ok   ", name)
	else:
		fails += 1
		print("FAIL ", name, "  ", detail)


func _initialize() -> void:
	call_deferred("_run")


func frames(n := 3) -> void:
	for i in n:
		await process_frame


## main-window position of a panel pixel
func screen_of(px: Vector2) -> Vector2:
	var sz: Vector2 = (host.quad.mesh as QuadMesh).size
	var local := Vector3((px.x / host.viewport.size.x - 0.5) * sz.x, (0.5 - px.y / host.viewport.size.y) * sz.y, 0)
	return cam.unproject_position(host.quad.global_transform * local)


func centre(id: String) -> Vector2:
	var c: Control = panel.ctl(id)
	return c.get_global_rect().get_center()


func send(ev: InputEvent) -> void:
	Input.parse_input_event(ev)
	await frames(2)


func move_to(px: Vector2) -> void:
	var m := InputEventMouseMotion.new()
	m.position = screen_of(px)
	m.global_position = m.position
	await send(m)


func button(px: Vector2, down: bool) -> void:
	var b := InputEventMouseButton.new()
	b.button_index = MOUSE_BUTTON_LEFT
	b.position = screen_of(px)
	b.global_position = b.position
	b.pressed = down
	b.button_mask = MOUSE_BUTTON_MASK_LEFT if down else 0
	await send(b)


func click(px: Vector2) -> void:
	await move_to(px)
	await button(px, true)
	await button(px, false)
	await frames(2)


func click_id(id: String) -> void:
	await click(centre(id))


func type_url(t: String) -> void:
	panel.set_url_text(t)
	await frames(3)


func add_via_popup(url: String, which: String) -> void:
	await type_url(url)
	await click_id(which)


func titles() -> Array:
	var out := []
	for e in panel.playlist.entries:
		out.append(e.url)
	return out


func _run() -> void:
	var fault := OS.get_environment("PRIM_PANEL_FAULT")
	video = FakeVideo.new()
	root.add_child(video)
	cam = Camera3D.new()
	root.add_child(cam)
	cam.current = true
	cam.position = Vector3(0, 1.5, 1.5)
	host = Host.new()
	root.add_child(host)
	host.setup(video, cam, null)
	panel = host.panel
	host.place(Transform3D(Basis.IDENTITY, Vector3(0, 1.5, -0.6)), 2.0)
	await frames(5)

	# ---- idle: nothing playing
	ok("idle: status says to paste or type a link", panel._status.visible and panel._status.text == "Paste or type a link to play", panel._status.text)
	ok("idle: play and seek are not usable", (panel.ctl("play") as BaseButton).disabled and not panel._seek.enabled)

	# ---- URL typed -> popup -> play now (queue empty, so Add also plays at once)
	await type_url("https://example.test/one.mp4")
	ok("typing shows the choices", panel.ctl("popup").visible)
	ok("idle caption says it will play instantly", (panel.ctl("popup_caption") as Label).text == "Will play instantly")
	await click_id("popup_add")
	ok("add on an idle panel plays at once", video.loads == ["https://example.test/one.mp4"], str(video.loads))
	ok("the field empties and the popup goes", panel.url_text() == "" and not panel.ctl("popup").visible)
	ok("entry 1 is the current one", panel.playlist.current == 0 and panel.playlist.size() == 1)
	ok("loading is shown", panel._status.visible and panel._status.text.begins_with("Loading"), panel._status.text)

	# ---- playing, time and title
	video.set_state("ready", 65.0, 3725.0)
	await frames(3)
	ok("time reads elapsed | total", panel._time.visible and panel._time.text == "00:01:05 | 01:02:05", panel._time.text)
	ok("title shows the file name", panel._title.visible and panel._title.text == "one.mp4", panel._title.text)
	ok("seek bar is usable and near 1.7 percent", panel._seek.enabled and absf(panel._seek.value - 65.0 / 3725.0) < 0.01, str(panel._seek.value))

	# ---- pause through the button
	await click_id("play")
	ok("play/pause button toggles the film once", video.toggles == 1, str(video.toggles))

	# ---- seek: click, then drag
	var seek_r: Rect2 = (panel.ctl("seek") as Control).get_global_rect()
	var y := seek_r.get_center().y
	video.seeks.clear()
	await click(Vector2(seek_r.position.x + seek_r.size.x * 0.5, y))
	ok("clicking the middle of the bar seeks to about half", video.seeks.size() >= 1 and absf(video.seeks[-1] - 3725.0 * 0.5) < 3725.0 * 0.03, str(video.seeks))
	video.seeks.clear()
	var a := Vector2(seek_r.position.x + seek_r.size.x * 0.2, y)
	var b := Vector2(seek_r.position.x + seek_r.size.x * 0.8, y)
	await move_to(a)
	await button(a, true)
	await move_to(a.lerp(b, 0.5))
	await move_to(b)
	await button(b, false)
	ok("dragging ends on the release position", video.seeks.size() >= 1 and absf(video.seeks[-1] - 3725.0 * 0.8) < 3725.0 * 0.03, str(video.seeks))
	ok("a drag does not flood the room (at most a send per 250 ms)", video.seeks.size() <= 6, str(video.seeks.size()))
	ok("the drag release is outside nothing: no stray press left", not host._down)

	# a drag that leaves the bar and is released elsewhere still lands on the clamped end
	video.seeks.clear()
	await move_to(a)
	await button(a, true)
	await move_to(Vector2(seek_r.end.x + 600, y + 300))
	await button(Vector2(seek_r.end.x + 600, y + 300), false)
	ok("a drag released past the end seeks to the end", video.seeks.size() >= 1 and video.seeks[-1] >= 3725.0 * 0.97, str(video.seeks))

	# ---- queue: add three, play next, reorder, remove
	await add_via_popup("https://example.test/two.mp4", "popup_add")
	ok("a second link while playing is queued, not played", video.loads.size() == 1 and panel.playlist.size() == 2, str(video.loads))
	await add_via_popup("https://example.test/three.mp4", "popup_add")
	await add_via_popup("https://example.test/next.mp4", "popup_next")
	ok("play next lands right after the playing entry", titles() == ["https://example.test/one.mp4", "https://example.test/next.mp4", "https://example.test/two.mp4", "https://example.test/three.mp4"], str(titles()))
	await click_id("down1")
	ok("down moves an entry one place", titles()[1].ends_with("two.mp4") and titles()[2].ends_with("next.mp4"), str(titles()))
	await click_id("up2")
	ok("up moves it back", titles()[1].ends_with("next.mp4"), str(titles()))
	await click_id("del1")
	ok("the x removes an entry", titles().size() == 3 and not titles().any(func(u): return u.ends_with("next.mp4")), str(titles()))
	ok("removing a later entry leaves the playing one highlighted", panel.playlist.current == 0)

	# ---- clicking an entry plays it now
	video.loads.clear()
	await click_id("row2")
	ok("clicking an entry plays it", video.loads == ["https://example.test/three.mp4"] and panel.playlist.current == 2, str(video.loads))

	# ---- skip and previous
	await click_id("prev") # just started (position 0): goes to the one before
	ok("previous at the start goes back one entry", video.loads[-1].ends_with("two.mp4") and panel.playlist.current == 1, str(video.loads))
	await click_id("next")
	ok("skip goes forward", video.loads[-1].ends_with("three.mp4") and panel.playlist.current == 2, str(video.loads))

	# ---- end of file advances once
	video.set_state("ready", 10.0, 30.0)
	panel.playlist.play_at(1)
	panel._start(panel.playlist.entries[1].url)
	video.set_state("ready", 10.0, 30.0)
	var before: int = video.loads.size()
	if fault != "no-advance":
		var t0: int = video.token
		var s0: String = video.current_source
		video.finish()
		video.ended.emit(t0, s0) # a duplicate delivery of the same end (same token) must not load twice
	await frames(4)
	var gained: int = video.loads.size() - before
	ok("EOF loads the next entry exactly once", gained == 1 and video.loads[-1].ends_with("three.mp4") and panel.playlist.current == 2, "%d %s" % [gained, str(video.loads.slice(before))])
	# the last entry ends: nothing more loads
	video.set_state("ready", 5.0, 30.0)
	before = video.loads.size()
	video.finish()
	await frames(4)
	ok("EOF on the last entry loads nothing", video.loads.size() == before)
	ok("an ended film shows Ended", panel._time.visible and panel._time.text.begins_with("Ended"), panel._time.text)

	# ---- takeover: somebody else loads a file; the queue stops claiming it, and an EOF of theirs is not ours
	video.current_source = "https://elsewhere.test/other.webm"
	panel._loaded_at = 0
	await frames(3)
	ok("another source detaches the queue", panel.playlist.current == -1, str(panel.playlist.current))
	before = video.loads.size()
	video.token += 1
	video.set_state("ready", 1.0, 5.0)
	video.finish()
	await frames(3)
	ok("their EOF does not advance our queue", video.loads.size() == before)

	# ---- states
	video.load_source("https://example.test/live")
	panel._loaded_at = 0
	video.set_state("ready", 12.0, 0.0)
	await frames(3)
	ok("an unbounded source reads LIVE and the bar is off", panel._time.text == "LIVE" and not panel._seek.enabled, panel._time.text)
	video.set_state("error")
	video.status_text = "Could not open that link."
	panel._sig = ""
	await frames(3)
	ok("an error is spelled out", panel._status.visible and panel._status.text == "Could not play this link.", panel._status.text)
	video.set_state("buffering", 20.0, 100.0)
	await frames(3)
	ok("buffering is shown in the time well", panel._time.text.begins_with("Buffering"), panel._time.text)

	# ---- volume and mute
	var vr: Rect2 = (panel.ctl("volume") as Control).get_global_rect()
	await click(Vector2(vr.position.x + vr.size.x * 0.25, vr.get_center().y))
	ok("the volume bar sets the film volume", absf(video.vol - 25.0) < 6.0, str(video.vol))
	await click_id("mute")
	ok("mute silences, and again restores", video.vol == 0.0, str(video.vol))
	await click_id("mute")
	ok("unmute restores the old level", absf(video.vol - 25.0) < 6.0, str(video.vol))

	# ---- 30 entries, long titles
	panel.playlist.clear()
	for i in 30:
		panel.playlist.add("https://example.test/path/with/a/very/long/name/that-goes-on-and-on-%02d-the-quick-brown-fox-jumps-over-the-lazy-dog.mp4" % i, "")
	await frames(4)
	var nrows := 0
	for c in panel._rows.get_children():
		nrows += 1 if str(c.name).begins_with("Row") else 0
	ok("30 entries make 30 rows", nrows == 30, str(nrows))
	ok("the list scrolls (content taller than the panel)", panel._scroll.get_v_scroll_bar().max_value > panel._scroll.size.y)
	var long := "https://example.test/" + "x".repeat(900)
	await type_url(long)
	ok("a very long link does not widen the panel", panel.size == PanelS.LOGICAL and panel.ctl("popup").visible)
	panel.set_url_text("")

	# ---- clear keeps the playing entry
	await frames(2)
	print("---- ", "PASS" if fails == 0 else "%d FAILED" % fails)
	host.queue_free()
	video.queue_free()
	await frames(2)
	quit(1 if fails > 0 else 0)
