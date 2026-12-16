# Draws the video panel (client/media/video_panel) in every state, alone and seen from a seat and from up close. Run by
# tools/video-panel-shots.py in a windowed, software-GL Godot.
#   godot --display-driver wayland --path client --script tools/video-panel-shots.gd -- OUT_DIR
extends SceneTree

const Host := preload("res://media/video_panel/panel_host.gd")

class FakeVideo extends Node:
	signal changed
	signal ended(token: int, source: String)
	var available := true
	var current_source := ""
	var token := 0
	var status_text := ""
	var last_report := {}
	var paused := false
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

var out := ""
var host
var video
var cam: Camera3D
const LONG := "https://media.example.test/library/2025/season-3/a-really-quite-long-episode-title-that-keeps-going-and-going-%02d-with-subtitles-1080p-h264.mkv"


func _initialize() -> void:
	var args := OS.get_cmdline_user_args()
	out = args[0] if args.size() > 0 else "/tmp"
	# a dim room behind the panel so transparency and edges read as they do in the world
	var env := Environment.new()
	env.background_mode = Environment.BG_COLOR
	env.background_color = Color(0.22, 0.24, 0.27)
	var we := WorldEnvironment.new()
	we.environment = env
	root.add_child(we)
	video = FakeVideo.new()
	root.add_child(video)
	cam = Camera3D.new()
	cam.fov = 70
	root.add_child(cam)
	cam.current = true
	host = Host.new()
	root.add_child(host)
	host.setup(video, cam, null)
	host.place(Transform3D(Basis.IDENTITY, Vector3(0, 1.3, 0)), 2.0)
	_run.call_deferred()


func settle(n := 8) -> void:
	for i in n:
		await process_frame


func shot(tag: String, views := true) -> void:
	await settle(6)
	await RenderingServer.frame_post_draw
	host.viewport.get_texture().get_image().save_png("%s/panel-%s.png" % [out, tag])
	if views:
		for v in [["seated", Vector3(0, 1.15, 2.4)], ["close", Vector3(0.15, 1.35, 0.9)]]:
			cam.position = v[1]
			cam.look_at(Vector3(0, 1.3, 0))
			await settle(3)
			await RenderingServer.frame_post_draw
			root.get_texture().get_image().save_png("%s/view-%s-%s.png" % [out, tag, v[0]])
	print("video-panel-shots: ", tag)


func _run() -> void:
	var p = host.panel
	await settle(10)
	await shot("idle")
	p.set_url_text("https://example.test/watch?v=dQw4w9WgXcQ")
	await shot("url-typed")
	p.set_url_text("")
	p.playlist.add("https://example.test/media/Opening%20Titles.mp4", "")
	p.playlist.add("https://example.test/shows/ep02.mkv", "")
	p.playlist.add("https://www.youtube.com/watch?v=abcDEF12345", "")
	p.playlist.add("https://example.test/live/stream.m3u8", "")
	p._play_index(0)
	await shot("loading")
	video.set_state("ready", 754.0, 5400.0)
	await shot("playing")
	p.show_grid(true)
	await shot("spacing", false)
	p.show_grid(false)
	video.set_state("ready", 754.0, 5400.0, true)
	await shot("paused")
	video.set_state("buffering", 754.0, 5400.0)
	await shot("buffering")
	video.set_state("ready", 20.0, 0.0)
	await shot("live")
	video.set_state("error")
	video.status_text = "Could not open that link."
	await shot("error")
	video.set_state("ended", 5400.0, 5400.0, true)
	await shot("ended")
	video.set_state("ready", 1500.0, 5400.0)
	p.playlist.clear()
	for i in 30:
		p.playlist.add(LONG % i, "")
	p.playlist.play_at(11)
	video.current_source = LONG % 11
	p._loaded_url = LONG % 11
	await settle(4)
	p._scroll.scroll_vertical = 700
	await shot("queue-30")
	p.set_url_text("https://example.test/" + "x".repeat(400))
	await shot("long-url")
	quit()
