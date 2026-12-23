# Pictures of the dropped-vs-left notice (2026-12-23): the video panel's status line and the menu's
# roster, as the Godot client draws them. Run by tools/video-panel-shots.py --script tools/presence-shots.gd
# in a windowed, software-Vulkan Godot (needs the native extension for the menu).
extends SceneTree

const Host := preload("res://media/video_panel/panel_host.gd")
const PN := preload("res://net/presence_notice.gd")

class FakeVideo extends Node:
	signal changed
	signal ended(token: int, source: String)
	var available := true
	var current_source := ""
	var token := 0
	var status_text := ""
	var last_report := {}
	var paused := false
	var sync := ""
	func load_source(u: String) -> void:
		current_source = u
		token += 1
		last_report = {"state": "loading"}
	func set_state(st: String, pos := 0.0, dur := 0.0, p := false) -> void:
		last_report = {"state": st, "position": pos, "duration": dur, "paused": p}
		paused = p
	func position_s() -> float: return float(last_report.get("position", 0.0))
	func duration_s() -> float: return float(last_report.get("duration", 0.0))
	func is_paused() -> bool: return paused
	func toggle() -> void: paused = not paused
	func play() -> void: pass
	func seek_to(_s: float) -> void: pass
	func set_media_volume(_p: float) -> void: pass
	func sync_text() -> String: return sync


class _Session extends Node:
	signal changed
	var voice := {"running": true, "wanted": true, "mic": true, "deaf": false, "state": "running", "detail": "", "pid": 7, "starts": 1,
		"audio_open": true, "audio_error": "", "phase": "ready"}
	var members := {}
	var names := {}
	var me := "me000000aaaa"
	var phase := "in_room"
	var error := ""
	var attached := true
	var lifecycle := "open"
	var invite := ""
	var starting_kind := ""
	var solo := false
	var socket := ""
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k).left(8)
	func display_name() -> String: return "Hiina"
	func call_session(_op: String, _arg: String, _extra, _cb: Callable) -> void: pass
	func _apply_session(_d) -> void: pass


var out := ""


func settle(n := 8) -> void:
	for i in n:
		await process_frame


func _initialize() -> void:
	var args := OS.get_cmdline_user_args()
	out = args[0] if args.size() > 0 else "/tmp"
	_run.call_deferred()


func _run() -> void:
	var members := {"me000000aaaa": {"presence": "online", "online": true}, "a1ex0000bbbb": {"presence": "dropped", "online": false},
		"5am00000cccc": {"presence": "online", "online": true}, "j0de0000dddd": {"presence": "offline", "online": false}}
	var names := {"me000000aaaa": "Hiina", "a1ex0000bbbb": "Alex", "5am00000cccc": "Sam", "j0de0000dddd": "Jo"}
	var dropped_line := PN.text(members, names, {}, 1000, "me000000aaaa")
	var both_line := PN.text(members, names, {"j0de0000dddd": 500}, 1000, "me000000aaaa")
	print("presence-shots: lines '%s' / '%s'" % [dropped_line, both_line])

	# 1. The video panel, a film playing, the line in its status slot.
	var env := Environment.new()
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.22, 0.24, 0.27)
	var we := WorldEnvironment.new()
	we.environment = env
	root.add_child(we)
	var video := FakeVideo.new()
	root.add_child(video)
	var cam := Camera3D.new()
	cam.fov = 70
	root.add_child(cam)
	cam.current = true
	var host = Host.new()
	root.add_child(host)
	host.setup(video, cam, null)
	host.place(Transform3D(Basis.IDENTITY, Vector3(0, 1.3, 0)), 2.0)
	await settle(10)
	var p = host.panel
	p.playlist.add("https://example.test/media/Feature.mp4", "")
	p._play_index(0)
	video.set_state("ready", 754.0, 5400.0)
	for pair in [["dropped", dropped_line], ["dropped-and-left", both_line]]:
		video.sync = pair[1]
		await settle(8)
		await RenderingServer.frame_post_draw
		host.viewport.get_texture().get_image().save_png("%s/panel-%s.png" % [out, pair[0]])
		print("presence-shots: panel-", pair[0])
	host.queue_free()
	we.queue_free()
	await settle(4)

	# 2. The menu's Room tab, members page: the roster marker.
	if not ClassDB.class_exists("PrimMenu"):
		print("presence-shots: no native extension, no menu picture")
		quit(0)
		return
	var s := _Session.new()
	s.members = members
	s.names = names
	root.add_child(s)
	var menu = load("res://ui/room_menu.gd").new()
	root.add_child(menu)
	menu.setup(s, null)
	await settle(4)
	var esc := InputEventKey.new()
	esc.physical_keycode = KEY_ESCAPE
	esc.keycode = KEY_ESCAPE
	esc.pressed = true
	menu._input(esc)
	await settle(6)
	menu.voice_panel.activate("tab.room")
	await settle(4)
	menu.voice_panel.activate("pager.next")
	await settle(8)
	await RenderingServer.frame_post_draw
	root.get_texture().get_image().save_png("%s/menu-roster.png" % out)
	for l in menu.voice_panel.dump():
		if str(l).begins_with("member."):
			print("presence-shots: ", l)
	print("presence-shots: menu-roster")
	quit(0)
