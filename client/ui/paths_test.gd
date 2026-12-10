extends SceneTree
## The default library paths oracle: the path table (also checked against the Rust side through one fixture file), the
## first-run folders with their README, what the Avatars and Worlds lists show with nothing configured, the precedence of
## the avatar sources, the Open folder request (recorded, never launched), the cache directory with its CACHEDIR.TAG.
##
##   godot --headless --path client -s res://ui/paths_test.gd -- --fixture FILE --scratch DIR --out FILE
##   (tools/test-library-paths.py drives it; DIR is an empty scratch tree and the child's HOME and XDG variables are in it)
##
## Nothing here may touch the real data directory: PRIM_DATA_GUARD (native debug builds) names the scratch data directory,
## a creation outside it is refused and counted, and the oracle fails on any refusal. Fault: PRIM_FAULT=library-ignore-xdg
## (the XDG variables are not read) must turn it red without the real directory being written.

const Paths := preload("res://ui/paths.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Catalog := preload("res://avatar/avatar_catalog.gd")
const Picker := preload("res://avatar/avatar_picker.gd")
const Loader := preload("res://avatar/alicia_loader.gd")
const WorldCatalog := preload("res://world/world_catalog.gd")
const VoicePanel := preload("res://ui/voice_panel.gd")
const TestHook := preload("res://avatar/test_hook.gd")

var checks: Array = []
var args := {}
var scratch := ""
var opened_real := 0


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("library-paths: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	scratch = str(args.get("scratch", ""))
	_run.call_deferred()


func _write(path: String, bytes: PackedByteArray) -> void:
	DirAccess.make_dir_recursive_absolute(path.get_base_dir())
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_buffer(bytes)
	f.close()


func _names(entries: Array) -> Array:
	return entries.map(func(e): return str(e.name))


func _run() -> void:
	var data := OS.get_environment("XDG_DATA_HOME")
	var cache := OS.get_environment("XDG_CACHE_HOME")
	var in_scratch := scratch != "" and data.begins_with(scratch) and cache.begins_with(scratch) and OS.get_environment("HOME").begins_with(scratch)
	_check("the child's HOME and XDG data and cache directories are inside the scratch tree", in_scratch, {"data": data})
	if not in_scratch:
		_finish()
		return
	var rec := []
	Paths.opener = func(d: String) -> int:
		rec.append(d)
		return OK

	# ---- the table: the shared fixture, then this process's own environment
	var cases: Array = JSON.parse_string(FileAccess.get_file_as_string(str(args.get("fixture", ""))))
	_check("the shared fixture file is read", cases is Array and cases.size() >= 6, {"n": cases.size() if cases is Array else -1})
	for c in cases:
		var got := Paths.compute("Windows" if c["os"] == "windows" else "Linux", c["env"])
		var want: Dictionary = c["want"]
		var same := true
		for k in want:
			same = same and got[k] == want[k]
		_check("table: " + str(c["name"]), same, {"got": got, "want": want})
	_check("this process: the avatars folder is <XDG_DATA_HOME>/prim/avatars", Paths.avatars_dir() == data + "/prim/avatars", {"got": Paths.avatars_dir()})
	_check("this process: the worlds folder is <XDG_DATA_HOME>/prim/worlds", Paths.worlds_dir() == data + "/prim/worlds", {"got": Paths.worlds_dir()})
	_check("this process: the avatar cache is <XDG_CACHE_HOME>/prim/avatars/blobs, the tag level is <XDG_CACHE_HOME>/prim",
		Paths.avatar_cache_dir() == cache + "/prim/avatars/blobs" and Paths.cache_home() == cache + "/prim", {"got": Paths.avatar_cache_dir()})
	var home := OS.get_environment("HOME")
	_check("~/ expands against HOME, other paths are left alone", Paths.expand("~/a/b") == home + "/a/b" and Paths.expand("/x/y") == "/x/y" and Paths.expand("rel") == "rel", {"got": Paths.expand("~/a/b")})
	_check("the real XDG variables are used when set, and default under HOME when not",
		Paths.compute("Linux", {"HOME": "/h"})["avatars_dir"] == "/h/.local/share/prim/avatars", {})

	# ---- before first run nothing exists; a missing default folder reads as an empty library, not an error
	_check("nothing is created by asking for paths", not DirAccess.dir_exists_absolute(Paths.avatars_dir()) and not DirAccess.dir_exists_absolute(Paths.worlds_dir()), {})
	LocalAvatar.reset()
	_check("nothing configured: the avatar path in effect is the default library", LocalAvatar.asked_path() == Paths.avatars_dir(), {"got": LocalAvatar.asked_path()})
	var l0 := Catalog.list(LocalAvatar.asked_path())
	_check("a missing default folder lists only the sample, with the library hint (not the 'not found' one)", l0["entries"].size() == 1 and l0["hint"] == Catalog.HINT_EMPTY_LIBRARY, {"hint": l0["hint"]})
	LocalAvatar.reset()
	var c0 := LocalAvatar.choice()
	_check("nothing configured and no folder: the sample is worn, with no notice", not c0["ok"] and LocalAvatar.notice == "", {"c": c0, "notice": LocalAvatar.notice})

	# ---- first run
	_check("first run creates both library folders", Paths.ensure_library() and DirAccess.dir_exists_absolute(Paths.avatars_dir()) and DirAccess.dir_exists_absolute(Paths.worlds_dir()), {})
	_check("no creation was refused as outside the scratch data directory", Paths.violations == 0, {"violations": Paths.violations})
	var ar := Paths.avatars_dir().path_join(Paths.README_NAME)
	var wr := Paths.worlds_dir().path_join(Paths.README_NAME)
	_check("each folder has a README.txt saying what to drop there", FileAccess.file_exists(ar) and FileAccess.file_exists(wr)
		and FileAccess.get_file_as_string(ar).contains(".vrm") and FileAccess.get_file_as_string(ar).contains("one folder per avatar")
		and FileAccess.get_file_as_string(wr).contains(".glb"), {})
	_check("the folders hold nothing but the README", Array(DirAccess.get_files_at(Paths.avatars_dir())) == [Paths.README_NAME] and Array(DirAccess.get_directories_at(Paths.avatars_dir())).is_empty()
		and Array(DirAccess.get_files_at(Paths.worlds_dir())) == [Paths.README_NAME], {})
	var l1 := Catalog.list(LocalAvatar.asked_path())
	_check("the README is not listed as an avatar", l1["entries"].size() == 1 and l1["hint"] == Catalog.HINT_EMPTY_LIBRARY, {"names": _names(l1["entries"])})
	var w1 := WorldCatalog.entries()
	_check("the README is not listed as a world, and the empty library adds none", w1.filter(func(e): return str(e.path).begins_with(Paths.worlds_dir())).is_empty() and w1.filter(func(e): return str(e.path).get_file() == Paths.README_NAME).is_empty(), {"names": _names(w1)})
	# a person's edit survives: a second run neither recreates nor rewrites
	_write(ar, "mine".to_utf8_buffer())
	DirAccess.remove_absolute(wr)
	Paths.ensure_library()
	_check("a second run changes nothing (a README the person edited or removed stays so)", FileAccess.get_file_as_string(ar) == "mine" and not FileAccess.file_exists(wr), {})

	# ---- avatars dropped in the default folder show up with nothing configured
	var vrm := FileAccess.get_file_as_bytes(Loader.ALICIA)
	_write(Paths.avatars_dir().path_join("Dropped One.vrm"), vrm)
	LocalAvatar.reset()
	LocalAvatar.scans = 0
	var pk := Picker.new()
	root.add_child(pk)
	pk.setup(null)
	pk.refresh()
	var rep: Dictionary = pk.avatars_report()
	_check("a VRM dropped into the default folder is on the Avatars page, nothing configured", _names(pk.entries) == ["Sample avatar (default)", "Dropped One"], {"names": _names(pk.entries)})
	_check("the page reports the folder path as text", rep["folder"] == Paths.avatars_dir(), {"folder": rep["folder"]})
	var cd := LocalAvatar.choice()
	_check("a single avatar in the default folder is worn when nothing is configured", cd["ok"] and str(cd["path"]) == Paths.avatars_dir().path_join("Dropped One.vrm"), {"c": cd})
	_write(Paths.avatars_dir().path_join("Second").path_join("Second.vrm"), vrm)
	LocalAvatar.reset()
	var c2 := LocalAvatar.choice()
	_check("with several in the folder the sample is worn until one is picked", not c2["ok"], {"c": c2})
	pk.refresh()
	_check("both are listed (loose, and one folder per avatar)", _names(pk.entries) == ["Sample avatar (default)", "Dropped One", "Second"], {"names": _names(pk.entries)})

	# ---- Open folder is recorded, not launched
	rec.clear()
	Paths.opened.clear()
	var rc := pk.open_folder()
	_check("Open folder on the Avatars page asks for the avatars folder, recorded", rc == OK and rec == [Paths.avatars_dir()] and Paths.opened == [Paths.avatars_dir()], {"rec": rec})
	DirAccess.remove_absolute(Paths.avatars_dir().path_join("Dropped One.vrm"))
	var missing := Paths.worlds_dir().path_join("later-folder")
	rec.clear()
	_check("Open folder makes a missing folder first", Paths.open_folder(missing) == OK and DirAccess.dir_exists_absolute(missing) and rec == [missing], {})
	_check("Open folder with no folder known does nothing", Paths.open_folder("") != OK and rec.size() == 1, {})

	# ---- precedence for avatars: $PRIM_AVATAR, then the configured local_avatar.json, then the default library
	var cfgdir := scratch.path_join("configured")
	_write(cfgdir.path_join("Conf.vrm"), vrm)
	var envdir := scratch.path_join("envdir")
	_write(envdir.path_join("Env.vrm"), vrm)
	_write("user://local_avatar.json", JSON.stringify({"path": cfgdir}).to_utf8_buffer())
	LocalAvatar.reset()
	_check("the configured local_avatar.json path beats the default library", LocalAvatar.asked_path() == cfgdir and str(LocalAvatar.choice()["path"]) == cfgdir.path_join("Conf.vrm"), {"asked": LocalAvatar.asked_path()})
	var pk2 := Picker.new()
	root.add_child(pk2)
	pk2.setup(null)
	pk2.refresh()
	_check("the page then lists the configured folder and shows it as the folder", _names(pk2.entries) == ["Sample avatar (default)", "Conf"] and pk2.avatars_report()["folder"] == cfgdir, {"names": _names(pk2.entries)})
	rec.clear()
	pk2.open_folder()
	_check("Open folder then opens the configured folder", rec == [cfgdir], {"rec": rec})
	OS.set_environment("PRIM_AVATAR", envdir)
	LocalAvatar.reset()
	_check("$PRIM_AVATAR beats both", LocalAvatar.asked_path() == envdir and str(LocalAvatar.choice()["path"]) == envdir.path_join("Env.vrm"), {"asked": LocalAvatar.asked_path()})
	OS.set_environment("PRIM_AVATAR", "")
	DirAccess.remove_absolute("user://local_avatar.json")
	LocalAvatar.reset()
	_check("with both gone the default library is back", LocalAvatar.asked_path() == Paths.avatars_dir(), {})
	# an old-style ~/ path in the setting reaches the home (HOME on Linux, USERPROFILE on Windows)
	_write(home.path_join("tilde/T.vrm"), vrm)
	_write("user://local_avatar.json", JSON.stringify({"path": "~/tilde"}).to_utf8_buffer())
	LocalAvatar.reset()
	var ct := LocalAvatar.choice()
	_check("a ~/ path in the setting still resolves", ct["ok"] and str(ct["path"]) == home + "/tilde/T.vrm", {"c": ct})
	DirAccess.remove_absolute("user://local_avatar.json")
	LocalAvatar.reset()
	pk.free()
	pk2.free()

	# ---- worlds: the library is scanned, the legacy config folder and $PRIM_WORLDS_DIR still are
	var glb := FileAccess.get_file_as_bytes(WorldCatalog.DEFAULT["path"])
	_write(Paths.worlds_dir().path_join("lib_room.glb"), glb)
	var legacy := VoicePanel.default_settings_path().get_base_dir().path_join("worlds")
	_write(legacy.path_join("old_room.glb"), glb)
	_write(legacy.path_join("lib_room.glb"), glb) # the same id as the library's: the library's wins, one warning
	var envw := scratch.path_join("envworlds")
	_write(envw.path_join("env_room.glb"), glb)
	OS.set_environment("PRIM_WORLDS_DIR", envw)
	var wl := WorldCatalog.entries()
	var ids := wl.map(func(e): return str(e.id))
	_check("worlds: the library, the legacy config folder and $PRIM_WORLDS_DIR are all listed", ids.has("lib_room") and ids.has("old_room") and ids.has("env_room") and ids[0] == "greybox", {"ids": ids})
	var lib_entry := WorldCatalog.find(wl, "lib_room")
	_check("worlds: an id in both the library and the legacy folder is the library's", str(lib_entry.get("path", "")).begins_with(Paths.worlds_dir()) and WorldCatalog.last_warnings.size() == 1, {"path": lib_entry.get("path", ""), "warnings": WorldCatalog.last_warnings})
	var d := WorldCatalog.default_dirs()
	_check("worlds: the default directories include the library before the legacy folder", d.find(Paths.worlds_dir()) > 0 and d.find(Paths.worlds_dir()) < d.find(legacy), {"dirs": d})
	OS.set_environment("PRIM_WORLDS_DIR", "")

	# ---- the cache directory and its tag
	var tag := Paths.cache_home().path_join("CACHEDIR.TAG")
	_check("the cache directory is not created until asked", not DirAccess.dir_exists_absolute(Paths.avatar_cache_dir()), {})
	_check("ensure_cache creates the blob directory and the tag at the cache root", Paths.ensure_cache() and DirAccess.dir_exists_absolute(Paths.avatar_cache_dir()) and FileAccess.get_file_as_string(tag) == Paths.CACHEDIR_TAG
		and FileAccess.get_file_as_string(tag).begins_with("Signature: 8a477f597d28d172789f06886806bc55"), {})
	_write(tag, "kept".to_utf8_buffer())
	Paths.ensure_cache()
	_check("a second ensure_cache keeps the tag as it is", FileAccess.get_file_as_string(tag) == "kept", {})

	# ---- the test fence
	_check("the guard: the test ended with no creation refused (nothing reached outside the scratch data directory)", Paths.violations == 0, {"violations": Paths.violations})
	_check("the guard is armed in this run (debug build and PRIM_DATA_GUARD set)", TestHook.get_hook("PRIM_DATA_GUARD") != "" and TestHook.get_hook("PRIM_DATA_GUARD").begins_with(data), {"guard": TestHook.get_hook("PRIM_DATA_GUARD")})
	_finish()


func _finish() -> void:
	var failed := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(str(args.get("out", "")), FileAccess.WRITE)
	if f != null:
		f.store_string(JSON.stringify({"checks": checks, "failures": failed}))
		f.close()
	print("library-paths: %d checks, %d failed" % [checks.size(), failed])
	quit(1 if failed > 0 else 0)
