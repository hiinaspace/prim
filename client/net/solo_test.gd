extends Node
## `--solo-test OUT.json` [`--solo-media PATH`]: a client attached to a session started with `--solo`
## (tools/test-solo-room.py starts it). With no host or join step it checks that the client is in a
## room of one, with the menu not forced open, the Room page offering Invite and Join and no
## Host button; then presses Load on the Theater page like a person and records what happened:
## with a rendering device and `--solo-media`, the video plays with one member in the room; without
## one (headless) the theater says why nothing happened. Last, it presses Invite and records that
## an invite appeared (after the harness has looked at the room from outside). The report is JSON; the driver judges.

var _main


func run(main, out_path: String, media: String) -> void:
	_main = main
	_go.call_deferred(out_path, media)


func _until(pred: Callable, secs: float) -> bool:
	var t := Time.get_ticks_msec() + int(secs * 1000)
	while Time.get_ticks_msec() < t:
		if pred.call():
			return true
		await get_tree().create_timer(0.1).timeout
	return pred.call()


func _go(out_path: String, media: String) -> void:
	var session = _main.session
	var menu = _main.menu
	var video = _main.video
	var r := {"ok": false}
	r["in_room_unprompted"] = await _until(func(): return session.phase == "in_room" and session.lifecycle == "open" and session.me != "", 40.0)
	r["solo"] = session.solo
	r["members"] = session.members.size()
	r["saw_choose_screen"] = session.phase == "choose"
	r["menu_open_by_itself"] = menu.is_open()
	menu.set_open(true)
	await get_tree().process_frame
	var vp = menu.voice_panel
	vp._do(vp.menu.activate("tab.room"))
	await get_tree().process_frame
	r["room_page"] = {"host": vp._controls.has("room.host"), "invite": vp._controls.has("room.invite"), "join": vp._controls.has("room.join"), "leave": vp._controls.has("room.leave")}
	# Load, the way the Theater page does it.
	video.load_source(media if media != "" else "https://example.invalid/none.mp4")
	await get_tree().process_frame
	r["video_available"] = video.available
	r["status_after_load"] = video.status_text
	if video.available and media != "":
		r["playing"] = await _until(func(): return video.cowatch.view().get("loaded", false) and not video.is_paused() and video.position_s() > 0.5, 40.0)
		r["members_while_playing"] = session.members.size()
	else:
		r["says_why"] = video.status_text.contains("did nothing") or video.status_text.begins_with("Video unavailable")
	# Before the Invite the harness looks at the session from outside (sockets, saved rooms): it
	# reads OUT.pre, and answers with OUT.go.
	var pre := FileAccess.open(out_path + ".pre", FileAccess.WRITE)
	if pre != null:
		pre.store_string("ready")
		pre.close()
	r["harness_looked"] = await _until(func(): return FileAccess.file_exists(out_path + ".go"), 30.0)
	# Invite people.
	vp._do(vp.menu.activate("room.invite"))
	r["invite_shown"] = await _until(func(): return session.invite.begins_with("prim1"), 30.0)
	r["ok"] = true
	var f := FileAccess.open(out_path, FileAccess.WRITE)
	if f != null:
		f.store_string(JSON.stringify(r, "  "))
		f.close()
	get_tree().quit()
