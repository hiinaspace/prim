# The video panel in the headset's pointer path, headless: real XRController3D nodes bound to real XRControllerTrackers
# added to the XRServer, the real VrMenu (ui/vr_menu.gd) with the panel registered as a world surface, the real
# keyboard. The film is a fake. What this does NOT show: the real OpenXR action map and the pixels a headset draws; it is not
# the real XR input path (no OpenXR runtime is started) and says nothing about how the lasers feel.
#   godot --headless --xr-mode off --audio-driver Dummy --path client --script ../tools/test-video-panel-vr.gd
# PRIM_PANEL_FAULT=no-register skips add_world_surface, to prove the checks go red without the wiring.
extends SceneTree

const Host := preload("res://media/video_panel/panel_host.gd")

var bad := 0
var trackers := {}


func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok:
		bad += 1


class _Session extends Node:
	signal changed
	var voice := {}
	var members := {}
	var names := {}
	var me := ""
	var phase := "in_room"
	var error := ""
	var attached := true
	var solo := false
	var lifecycle := "open"
	var invite := ""
	var starting_kind := ""
	var socket := ""
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func display_name() -> String: return "Ana"
	func call_session(_op: String, _arg: String, _extra, cb: Callable) -> void: cb.call({"ok": true})
	func _apply_session(_d) -> void: pass


class _Video extends Node:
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
	func is_spatial() -> bool: return false
	func load_source(u: String) -> void:
		loads.append(u)
		current_source = u
		token += 1
		last_report = {"state": "ready", "position": 30.0, "duration": 600.0, "paused": false}
	func position_s() -> float: return float(last_report.get("position", 0.0))
	func duration_s() -> float: return float(last_report.get("duration", 0.0))
	func is_paused() -> bool: return bool(last_report.get("paused", false))
	func toggle() -> void: toggles += 1
	func play() -> void: pass
	func seek_to(s: float) -> void: seeks.append(s)
	func set_media_volume(_p: float) -> void: pass


class _Rig extends Node3D:
	var camera: Camera3D
	var xr_active := true
	var xr_origin: XROrigin3D
	var xr_camera: Camera3D
	var hand_nodes := {}


func frames(n := 2) -> void:
	for i in n:
		await process_frame


func make_tracker(side: String) -> void:
	var t := XRControllerTracker.new()
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	XRServer.add_tracker(t)
	trackers[side] = t


func aim(side: String, from: Vector3, to: Vector3) -> void:
	trackers[side].set_pose(&"default", Transform3D(Basis.looking_at((to - from).normalized(), Vector3.UP), from), Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)


func pull(side: String, v: float) -> void:
	trackers[side].set_input(&"trigger", v)


func world_of(quad: MeshInstance3D, vp: SubViewport, px: Vector2) -> Vector3:
	var size: Vector2 = (quad.mesh as QuadMesh).size
	return quad.global_transform * Vector3((px.x / vp.size.x - 0.5) * size.x, (0.5 - px.y / vp.size.y) * size.y, 0.0)


var host
var vr
var panel


func point_panel(side: String, px: Vector2) -> void:
	var t := world_of(host.quad, host.viewport, px)
	aim(side, t + host.quad.global_basis.z * 0.5 + Vector3(0.02, 0.01, 0), t)


func panel_px(id: String) -> Vector2:
	return (panel.ctl(id) as Control).get_global_rect().get_center()


func click_panel(side: String, px: Vector2) -> void:
	point_panel(side, px)
	await frames(2)
	pull(side, 1.0)
	await frames(2)
	pull(side, 0.0)
	await frames(3)


func kb_world(px: Vector2) -> Vector3:
	return world_of(vr.kb.quad, vr.kb.viewport, px)


func kb_click(side: String, id: String) -> void:
	var c: Control = vr.kb.key_control(id)
	var t := kb_world(c.position + c.size * 0.5)
	aim(side, t + vr.kb.quad.global_basis.z * 0.35 + Vector3(0.02, 0.01, 0), t)
	await frames(2)
	pull(side, 1.0)
	await frames(2)
	pull(side, 0.0)
	await frames(2)


func _initialize() -> void:
	call_deferred("_run")


func _run() -> void:
	var fault := OS.get_environment("PRIM_PANEL_FAULT")
	var s := _Session.new()
	s.voice = {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": "", "pid": 7, "starts": 1, "audio_open": true, "audio_error": "", "phase": "ready"}
	root.add_child(s)
	var rig := _Rig.new()
	var origin := XROrigin3D.new()
	rig.xr_origin = origin
	rig.add_child(origin)
	var cam := XRCamera3D.new()
	cam.position = Vector3(0, 1.6, 0)
	origin.add_child(cam)
	rig.xr_camera = cam
	rig.camera = cam
	for side in ["left", "right"]:
		make_tracker(side)
		var c := XRController3D.new()
		c.tracker = &"%s_hand" % side
		origin.add_child(c)
		rig.hand_nodes[side] = c
	root.add_child(rig)
	var video := _Video.new()
	root.add_child(video)
	var menu = load("res://ui/room_menu.gd").new()
	menu.settings_path = "/tmp/prim-panel-vr-test-settings.json"
	root.add_child(menu)
	menu.rig = rig
	menu.setup(s, video)
	vr = menu.vr
	for side in ["left", "right"]:
		aim(side, Vector3(side == "left" and -0.2 or 0.2, 1.2, -0.3), Vector3(side == "left" and -4 or 4, 3.0, 1)) # at the walls, not the panel
	await frames(3)
	host = Host.new()
	root.add_child(host)
	host.setup(video, null, null if fault == "no-register" else vr)
	panel = host.panel
	host.place(Transform3D(Basis.IDENTITY, Vector3(0, 1.3, -1.5)), 2.0)
	await frames(5)

	check(vr != null and not menu.open, "the menu is closed")
	check(panel.vr_mode or fault == "no-register", "the panel knows it is in the headset (its URL field is read-only)")
	check(not vr.hands["right"].laser.visible, "no panel in reach of the ray: no laser")
	point_panel("right", panel_px("url"))
	await frames(3)
	check(vr.hands["right"].laser.visible, "pointing at the panel shows the laser although the menu is closed")
	check(not menu.open and not vr.quad.visible, "and the menu stays closed")

	# the film: add through the keyboard
	var url: LineEdit = panel.ctl("url")
	check(not url.editable, "the URL field is read-only in the headset")
	await click_panel("right", panel_px("url"))
	check(vr.kb.open and vr.kb.field_id == "panel:video.url", "a trigger click on the URL field opens the headset keyboard")
	for ch in "abc":
		await kb_click("right", ch)
	await kb_click("right", "enter")
	check(not vr.kb.open and panel.url_text() == "abc", "Enter puts the typed text in the field: '%s'" % panel.url_text())
	check(video.loads.is_empty(), "and does not play on its own (the three buttons choose)")
	await frames(3)
	check(panel.ctl("popup").visible, "the choices appear")
	await click_panel("right", panel_px("popup_add"))
	check(video.loads == ["abc"], "the Add button, pulled by the trigger, starts the link: %s" % str(video.loads))
	check(panel.playlist.size() == 1, "and the queue has it")

	# play/pause, seek
	await click_panel("right", panel_px("play"))
	check(video.toggles == 1, "the play/pause button toggles by trigger")
	var sr: Rect2 = (panel.ctl("seek") as Control).get_global_rect()
	await frames(3)
	await click_panel("right", Vector2(sr.position.x + sr.size.x * 0.75, sr.get_center().y))
	check(video.seeks.size() >= 1 and absf(video.seeks[-1] - 450.0) < 25.0, "a laser click at three quarters of the bar seeks near 450 s: %s" % str(video.seeks))
	# a drag with the left hand while the right is idle; the other hand's trigger is ignored mid-drag
	video.seeks.clear()
	point_panel("left", Vector2(sr.position.x + sr.size.x * 0.2, sr.get_center().y))
	await frames(2)
	pull("left", 1.0)
	await frames(2)
	point_panel("left", Vector2(sr.position.x + sr.size.x * 0.9, sr.get_center().y))
	await frames(3)
	pull("left", 0.0)
	await frames(3)
	check(video.seeks.size() >= 1 and absf(video.seeks[-1] - 540.0) < 25.0, "a laser drag ends where it is released (~540 s): %s" % str(video.seeks))

	# a miss does nothing, and the laser leaves
	var n := video.toggles
	aim("right", Vector3(0.2, 1.2, 0), Vector3(3, 1.2, -1))
	await frames(2)
	pull("right", 1.0)
	await frames(2)
	pull("right", 0.0)
	await frames(2)
	check(video.toggles == n and not vr.hands["right"].laser.visible, "a trigger pull at the air does nothing and shows no laser")

	# taking the panel away (world change) drops the surface
	host.queue_free()
	await frames(3)
	check(vr.panels.is_empty(), "freeing the panel unregisters its surface")
	print("test-video-panel-vr: %s" % ("FAILED (%d)" % bad if bad > 0 else "all passed"))
	quit(1 if bad > 0 else 0)
