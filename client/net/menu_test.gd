extends Node
## `--menu-test OUT.json` [`--menu-host`]: drives the Esc menu the way a person would and writes
## what it found, for tools/test-package.py.
##
## 1. waits for the session to settle and for the menu to be open (it opens by itself when there
##    is no room), then walks every tab and records the panel dump and the control ids on it
## 2. with --menu-host: on the Room tab, presses the menu's own "Host a room" button, then waits
##    until the session says it is in an open room
## The report is the same whether the client runs from the source tree or from the exported pack,
## so the two can be compared line by line.

var _main


func run(main, out_path: String, host: bool) -> void:
	_main = main
	_go.call_deferred(out_path, host)


func _frames(n := 3) -> void:
	for i in n:
		await get_tree().process_frame


func _until(pred: Callable, secs: float) -> bool:
	var t := Time.get_ticks_msec() + int(secs * 1000)
	while Time.get_ticks_msec() < t:
		if pred.call():
			return true
		await get_tree().create_timer(0.1).timeout
	return pred.call()


func _go(out_path: String, host: bool) -> void:
	var session = _main.session
	var menu = _main.menu
	var report := {"ok": false, "phase_start": "", "tabs": {}, "hosted": false, "version": ""}
	await _until(func(): return session.phase in ["choose", "in_room", "removed"], 40.0)
	report["phase_start"] = session.phase
	await _until(func(): return menu.is_open() or session.phase == "in_room", 5.0)
	menu.set_open(true)
	await _frames()
	var vp = menu.voice_panel
	var tabs: Array = []
	for id in vp._controls.keys():
		if str(id).begins_with("tab."):
			tabs.append(str(id))
	tabs.sort()
	for t in tabs:
		vp._do(vp.menu.activate(t))
		await _frames()
		var ids: Array = []
		for id in vp._controls.keys():
			if not str(id).begins_with("tab."):
				ids.append(str(id))
		ids.sort()
		report["tabs"][t] = {"dump": Array(vp.dump()), "controls": ids}
	if host:
		vp._do(vp.menu.activate("tab.room"))
		await _frames()
		var here: bool = vp._controls.has("room.host")
		report["host_button_present"] = here
		if here:
			vp._do(vp.menu.activate("room.host"))
			report["hosted"] = await _until(func(): return session.phase == "in_room" and session.lifecycle == "open" and session.me != "", 40.0)
	report["phase_end"] = session.phase
	report["ok"] = true
	if _main.args.has("screenshot"):
		await RenderingServer.frame_post_draw
		get_viewport().get_texture().get_image().save_png(_main.args["screenshot"])
	var f := FileAccess.open(out_path, FileAccess.WRITE)
	if f != null:
		f.store_string(JSON.stringify(report, "  "))
		f.close()
	if _main.args.has("menu-keep"):
		return
	get_tree().quit()
