extends Node
## `--avatar-test library --test-dir DIR` (tools/test-avatars-shots.py --library files|empty): the Avatars and Worlds pages with
## nothing configured, in the real desktop client. The runner points XDG_DATA_HOME at a scratch tree and (with `files`) drops two
## avatars and a world in the default folders; with `empty` the client makes the folders itself, as a first run does.
## Pictures (DIR/*.png): lib_a the Avatars page, lib_b the Worlds page. Checks: the page lists what was dropped, shows the folder
## path as text, and Open folder asks for exactly that folder (recorded: the file manager is never started here).

const Paths := preload("res://ui/paths.gd")

var app
var dir := ""
var checks: Array = []


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "LibraryShots"
	process_priority = -1000
	_go.call_deferred()


func _check(n: String, ok: bool, detail := {}) -> bool:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("library-shots: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])
	return ok


func _frames(n: int) -> void:
	for _i in n:
		await get_tree().process_frame


func _shot(n: String) -> void:
	await RenderingServer.frame_post_draw
	get_viewport().get_texture().get_image().save_png(dir.path_join(n + ".png"))


func _click(id: String) -> void:
	var vp = app.menu.voice_panel
	vp._do(vp.menu.activate(id))
	await _frames(4)


func _go() -> void:
	var rec := []
	Paths.opener = func(d: String) -> int:
		rec.append(d)
		return OK
	var files := OS.get_environment("LIBRARY_SHOTS_FILES") == "1"
	_check("the data directory is the scratch one and no creation was refused", Paths.data_home() == OS.get_environment("XDG_DATA_HOME") and Paths.violations == 0, {})
	var made := Paths.ensure_library() # (with `files` the runner made the folders to drop into, so there is no README to find)
	_check("first run: the two folders exist" + ("" if files else ", each with its README"), made and (files or (FileAccess.file_exists(Paths.avatars_dir().path_join(Paths.README_NAME))
		and FileAccess.file_exists(Paths.worlds_dir().path_join(Paths.README_NAME)))), {})
	await _frames(30)
	app.menu.set_open(true)
	await _frames(10)
	await _click("tab.avatars")
	await _frames(20)
	var picker = app.avatar_picker
	var names: Array = picker.entries.map(func(e): return str(e.name))
	if files:
		_check("the dropped avatars are on the Avatars page with nothing configured", names == ["Sample avatar (default)", "Dropped Avatar", "Folder Avatar"], {"names": names})
	else:
		_check("an empty library lists only the sample, with a hint that says where to drop avatars", names == ["Sample avatar (default)"] and picker.hint != "", {"hint": picker.hint})
	_check("the page reports the default avatars folder as text", picker.avatars_report()["folder"] == Paths.avatars_dir(), {})
	await _shot("lib_a_avatars_page")
	await _click("avatars.open_folder")
	_check("Open folder on the Avatars page asked for the avatars folder, once", rec == [Paths.avatars_dir()], {"rec": rec})
	await _click("tab.worlds")
	await _frames(20)
	var rep: Dictionary = app.worlds_report()
	var ids: Array = rep["entries"].map(func(e): return str(e.id))
	if files:
		_check("the dropped world is on the Worlds page, after the built-in ones", ids[0] == "greybox" and ids.has("my_room"), {"ids": ids})
	else:
		_check("an empty library adds no world, and the page is there for its folder", not ids.has("my_room") and str(rep["folder"]) == Paths.worlds_dir(), {"ids": ids})
	_check("the page reports the worlds folder as text", rep["folder"] == Paths.worlds_dir(), {})
	await _shot("lib_b_worlds_page")
	await _click("worlds.open_folder")
	_check("Open folder on the Worlds page asked for the worlds folder", rec == [Paths.avatars_dir(), Paths.worlds_dir()], {"rec": rec})
	Paths.opener = Callable() # a static must not hold a lambda (it captures this scenario) past its scene: freed at exit
	Paths.opened.clear()
	_finish()


func _finish() -> void:
	var fails := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(dir.path_join("avatars.report.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify({"checks": checks, "failures": fails, "fault": OS.get_environment("PRIM_FAULT"), "extra": {}}, "  "))
	f.close()
	print("library-shots: done, failures=%d" % fails)
	get_tree().quit(1 if fails else 0)
