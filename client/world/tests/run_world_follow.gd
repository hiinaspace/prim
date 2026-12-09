extends SceneTree
## The room view following the room's world (room/room_view.gd): the saved choice at startup, a world the client does not have,
## and the video screen across a switch.
##   godot --headless --xr-mode off --path client --script res://world/tests/run_world_follow.gd
const RoomView := preload("res://room/room_view.gd")
const Catalog := preload("res://world/world_catalog.gd")
const VideoScript := preload("res://media/room_video.gd")
var fails := 0


class Model extends RefCounted:
	func roster_text() -> String:
		return ""


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail])
	if not ok:
		fails += 1


func _init() -> void:
	_run.call_deferred()


func _until(pred: Callable, secs := 20.0) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await process_frame
	return pred.call()


func _view(in_room: bool) -> Node3D:
	var v := Node3D.new()
	v.set_script(RoomView)
	get_root().add_child(v)
	v.setup(Model.new(), true, in_room)
	return v


func _run() -> void:
	var base := "/tmp/prim-world-follow-test-%d" % OS.get_process_id()
	DirAccess.make_dir_recursive_absolute(base + "/worlds")
	DirAccess.make_dir_recursive_absolute(base + "/profile")
	for n in ["x", "y"]:
		DirAccess.copy_absolute("res://world/tests/fixture.gltf", base + "/worlds/%s.gltf" % n)
	OS.set_environment("PRIM_WORLDS_DIR", base + "/worlds")
	OS.set_environment("PRIM_AUDIO_SETTINGS", base + "/profile/audio.json")
	Catalog.save_choice("x")

	# startup: installing the default world must not overwrite the saved choice, and the choice applies with no room
	var v := _view(false)
	check("the saved choice survives installing the default world", Catalog.load_choice() == "x", Catalog.load_choice())
	check("it applies when no room is open", await _until(func(): return v.switcher.current_id == "x"), v.switcher.current_id)
	check("and is still saved", Catalog.load_choice() == "x")
	v.queue_free()
	await process_frame

	# in a room the saved choice is not applied
	Catalog.save_choice("x")
	var r := _view(true)
	await create_timer(1.5).timeout
	check("with a room open the saved choice does not apply", r.switcher.current_id == "greybox" and Catalog.load_choice() == "x", r.switcher.current_id)

	# a room world this client does not have: stay, say so, no crash
	r.follow_room_world("ghost")
	var rep: Dictionary = r.worlds_report()
	check("a world this client lacks: stays put and says so", r.switcher.current_id == "greybox"
		and str(rep.status) == "This room is in world ghost, which you don't have. Staying in Greybox (default).", str(rep.status))

	# the video: its screen reference is dropped when the old world is freed and rebound at once
	var video := VideoScript.new()
	get_root().add_child(video)
	r.world_replacing.connect(video.world_replacing)
	r.world_changed.connect(video.world_changed)
	r.follow_room_world("x")
	check("the room's world loads", await _until(func(): return r.switcher.current_id == "x"))
	check("a room-driven switch does not touch the saved choice", Catalog.load_choice() == "x")
	var old_screen = video._screen
	check("video bound the new world's screen on world_changed (no poll)", old_screen != null and is_instance_valid(old_screen))
	var seen := []
	r.world_replacing.connect(func(): seen.append(video._screen))
	r.follow_room_world("y")
	check("the room's next world loads", await _until(func(): return r.switcher.current_id == "y"))
	check("the screen reference was cleared when the old world left", seen.size() == 1 and seen[0] == null)
	check("and is the new world's screen right after the switch", video._screen != null and video._screen != old_screen
		and is_instance_valid(video._screen) and r.world.is_ancestor_of(video._screen))
	await process_frame
	check("the old screen is gone and nothing holds it", not is_instance_valid(old_screen))

	# with no room again, a person's pick is local and remembered
	r.leave_room()
	r.choose_world("y")
	check("a local choice is remembered", Catalog.load_choice() == "y")
	OS.execute("rm", ["-rf", base])
	quit(fails)
