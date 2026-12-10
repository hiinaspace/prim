# Draws the headset keyboard (client/ui/vr_keyboard.gd) into pictures: plain, Shift on, and (when the keyboard has a
# caret) a line with the caret in the middle. Run by tools/vr-keyboard-shots.py in a windowed, software-GL Godot.
#   godot --display-driver wayland --path client --script tools/vr-keyboard-shots.gd -- OUT_DIR
extends SceneTree

var _kb
var _out := ""


func _initialize() -> void:
	var args := OS.get_cmdline_user_args()
	_out = args[0] if args.size() > 0 else "/tmp"
	_kb = load("res://ui/vr_keyboard.gd").new()
	root.add_child(_kb)
	_kb.setup()
	_kb.open_for("room.name", "Room name", "https://example.org/watch?v=abc_123&t=5")
	_run.call_deferred()


func _run() -> void:
	for i in 8:
		await process_frame
	await _shot("plain")
	_kb._pressed("shift")
	for i in 4:
		await process_frame
	await _shot("shift")
	_kb._pressed("shift")
	if _kb.get("caret") != null:
		for i in 9:
			_kb._pressed("left")
		for i in 4:
			await process_frame
		await _shot("caret")
	quit()


func _shot(tag: String) -> void:
	await RenderingServer.frame_post_draw
	var img: Image = _kb.viewport.get_texture().get_image()
	img.save_png("%s/keyboard-%s.png" % [_out, tag])
	print("keyboard-shots: %s %s" % [tag, img.get_size()])
