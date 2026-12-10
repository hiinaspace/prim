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


class FakeClient extends Node:
	signal state_value(sub: int, path: String, writer: String, live: bool, value: PackedByteArray)
	signal state_removed(sub: int, path: String)
	signal state_reset(sub: int)
	signal snapshot_done(sub: int)
	signal reply(req: int, data: Dictionary)

	func subscribe(_p: String) -> int:
		return 7

	func write_state(_a, _b, _c, _d, _e) -> int:
		return 1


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
	check("the roster board over the screen is hidden by default", not (v.board as Label3D).visible)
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

	# the room-driven switches said so, and a refused write is visible too
	r.follow_room_world("x")
	await _until(func(): return r.switcher.current_id == "x")
	check("a room-driven switch shows 'The room moved to X.'", str(r.worlds_report().status).begins_with("The room moved to ")
		and str(r.worlds_report().status).ends_with("."), str(r.worlds_report().status))
	r.world_write_failed("The room did not accept the change (denied).")
	check("a refused world write shows on the Worlds page", str(r.worlds_report().status) == "The room did not accept the change (denied).", str(r.worlds_report().status))

	# leaving the room restores the saved local world, and room switches never rewrote the saved choice
	r.follow_room_world("y")
	await _until(func(): return r.switcher.current_id == "y")
	check("room-driven switches leave the saved choice alone", Catalog.load_choice() == "x", Catalog.load_choice())
	r.leave_room()
	check("leaving the room restores the saved local world", await _until(func(): return r.switcher.current_id == "x"), r.switcher.current_id)
	check("with no room the room's notices are gone", str(r.worlds_report().status) == "", str(r.worlds_report().status))

	# leaving retires everything of the room's: notes and a failed room load
	r.follow_room_world("x")
	r.set_pick_note("The room did not accept the change (denied).", "refused")
	r.switcher.status = "Could not load Y: broken. Still in X."
	r.leave_room()
	check("leaving clears a refusal note and a failed room load's status", str(r.worlds_report().status) == "" and r.room_notice() == "", str(r.worlds_report().status))
	await _until(func(): return r.switcher.state == "idle")

	# notice sequence 1: "not available yet" goes when the room is synced, with no other event
	var synced := [false]
	r.sync_ok = func(): return synced[0]
	r.follow_room_world("x")
	r.set_pick_note("Picking a world is not available yet: still syncing with the room.", "unavailable")
	check("not available yet shows while unsynced", "not available yet" in r.room_notice(), r.room_notice())
	synced[0] = true
	check("and clears once synced", r.room_notice() == "", r.room_notice())
	r.leave_room()
	await _until(func(): return r.switcher.state == "idle")

	# notice sequence 2: 'moved to Y' while Y loads, then the room returns to the displayed world: no stale 'moved'
	r.follow_room_world("x")
	await _until(func(): return r.switcher.current_id == "x" and r.switcher.state == "idle")
	r.follow_room_world("y")
	check("moved-to shows while the world loads", r.room_notice().begins_with("The room moved to "), r.room_notice())
	r.follow_room_world("x")
	check("the room going back to the displayed world retires 'moved to Y'", r.room_notice() == "", r.room_notice())
	await _until(func(): return r.switcher.state == "idle")
	check("and the superseded load did not change the displayed world", r.switcher.current_id == "x", r.switcher.current_id)

	# notice sequence 3: 'Staying in' follows the world actually on screen, and a load for a world the room left is dropped
	r.follow_room_world("y")
	r.follow_room_world("ghost")
	await _until(func(): return r.switcher.state == "idle")
	var xname: String = str(Catalog.find(r.catalog, "x").name)
	var yname: String = str(Catalog.find(r.catalog, "y").name)
	check("a room world this client lacks: the load for the world the room left is dropped", r.switcher.current_id == "x", r.switcher.current_id)
	check("'Staying in' names the displayed world", r.room_notice().ends_with("Staying in %s." % xname), r.room_notice())
	r.switcher.request(Catalog.find(r.catalog, "y"))
	await _until(func(): return r.switcher.current_id == "y" and r.switcher.state == "idle")
	check("'Staying in' is recomputed when the displayed world changes", r.room_notice().ends_with("Staying in %s." % yname), r.room_notice())
	r.leave_room()
	await _until(func(): return r.switcher.state == "idle")

	# the winner's writer is removed: the room moves to the earlier record, and the Worlds page says so
	var fc := FakeClient.new()
	get_root().add_child(fc)
	var ws = preload("res://world/world_sync.gd").new()
	ws.settle_s = 0.0
	get_root().add_child(ws)
	ws.setup(fc, func(): return true)
	ws.set_status({"me": "me", "synced": true, "members": []})
	r.follow_room_world("x") # the view is in room world x already
	await _until(func(): return r.switcher.current_id == "x")
	ws.room_world_changed.connect(r.follow_room_world)
	fc.state_value.emit(7, "member/p1/world", "p1", false, preload("res://world/world_state.gd").encode(5, "x"))
	fc.state_value.emit(7, "member/p2/world", "p2", false, preload("res://world/world_state.gd").encode(7, "y"))
	fc.snapshot_done.emit(7)
	await _until(func(): return r.switcher.current_id == "y")
	fc.state_removed.emit(7, "member/p2/world")
	check("removing the winner's writer moves the view to the next record", await _until(func(): return r.switcher.current_id == "x"), r.switcher.current_id)
	check("and the Worlds page says the room moved", str(r.worlds_report().status).begins_with("The room moved to "), str(r.worlds_report().status))
	ws.queue_free()
	fc.queue_free()

	# with no room again, a person's pick is local and remembered
	r.choose_world("y")
	check("a local choice is remembered", Catalog.load_choice() == "y")
	OS.execute("rm", ["-rf", base])
	quit(fails)
