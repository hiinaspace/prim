extends RefCounted
## Where Prim keeps the person's own avatars and worlds, and the cache of downloaded avatars (the same table as
## crates/prim-sys/src/paths.rs `library_from`; tests/fixtures/library_paths.json is checked by both):
##
##   | | Linux | Windows |
##   | own avatars | $XDG_DATA_HOME/prim/avatars (default ~/.local/share/prim/avatars) | %LOCALAPPDATA%\prim\avatars |
##   | own worlds | $XDG_DATA_HOME/prim/worlds | %LOCALAPPDATA%\prim\worlds |
##   | cache root, holds CACHEDIR.TAG | $XDG_CACHE_HOME/prim | %LOCALAPPDATA%\prim\cache |
##   | downloaded avatar blobs | <cache root>/avatars/blobs | <cache root>\avatars\blobs |
##
## The XDG variables win on both systems when set (tests and overrides); the home is HOME on Linux and USERPROFILE on
## Windows. A path that cannot be worked out (no home) is "". Paths use "/" inside (Windows takes it); `display()` gives
## the form to show a person. `compute()` is pure (system name and environment passed in) so the Windows rules are tested
## anywhere. Nothing is created until `ensure_library()` / `ensure_cache()` is called.

const TestHook := preload("res://avatar/test_hook.gd")

const AVATARS_README := """Prim avatars folder

Drop your avatars here and they show up on the Avatars page of the menu (no setting needed).

- One .vrm file per avatar, loose in this folder, or
- one folder per avatar when it has other files with it (a .prim.json material file, a tex folder).
  Prim looks one level down: <this folder>/<avatar folder>/<avatar>.vrm

Only .vrm files are listed. Prim never changes or uploads what you put here.
"""
const WORLDS_README := """Prim worlds folder

Drop your worlds here and they show up on the Worlds page of the menu (no setting needed).

- One .glb or .gltf file per world, loose in this folder, or
- a worlds.json that lists them with names (see the Prim docs), with each world in a file or folder beside it.

Only .glb, .gltf and what worlds.json names are listed. A world in a room is shared by its id, not by the file.
"""
const README_NAME := "README.txt"
const CACHEDIR_TAG := "Signature: 8a477f597d28d172789f06886806bc55\n# This directory holds downloads Prim can fetch again.\n"

## Opens a folder in the person's file manager; a test replaces it (it receives the folder, returns an Error code).
static var opener: Callable = Callable()
## Every folder `open_folder` was asked to open, in order (what a test reads; nothing real is launched while `opener` is set).
static var opened: Array = []
## Library creations refused because they were outside `PRIM_DATA_GUARD` (a test-only fence, see `ensure_library`).
static var violations := 0


static func _clean(v: String) -> String:
	return v.replace("\\", "/").rstrip("/")


## {data_home, avatars_dir, worlds_dir, cache_home, avatar_cache_dir} for `os_name` ("Windows" or anything else) and the
## environment `env` (name -> value). Pure.
static func compute(os_name: String, env: Dictionary) -> Dictionary:
	var windows := os_name == "Windows"
	var home := _clean(str(env.get("USERPROFILE" if windows else "HOME", "")))
	var local := _clean(str(env.get("LOCALAPPDATA", "")))
	if local == "" and home != "":
		local = home + "/AppData/Local"
	var data := _clean(str(env.get("XDG_DATA_HOME", "")))
	if data == "":
		data = local if windows else ("" if home == "" else home + "/.local/share")
	var cache := _clean(str(env.get("XDG_CACHE_HOME", "")))
	if cache != "":
		cache += "/prim"
	elif windows:
		cache = "" if local == "" else local + "/prim/cache"
	else:
		cache = "" if home == "" else home + "/.cache/prim"
	return {
		"data_home": data,
		"avatars_dir": "" if data == "" else data + "/prim/avatars",
		"worlds_dir": "" if data == "" else data + "/prim/worlds",
		"cache_home": cache,
		"avatar_cache_dir": "" if cache == "" else cache + "/avatars/blobs",
	}


static func _env() -> Dictionary:
	var e := {}
	for n in ["HOME", "USERPROFILE", "LOCALAPPDATA", "XDG_DATA_HOME", "XDG_CACHE_HOME"]:
		e[n] = OS.get_environment(n)
	if TestHook.get_hook("PRIM_FAULT") == "library-ignore-xdg": # oracle fault: the XDG variables are not read
		e["XDG_DATA_HOME"] = ""
		e["XDG_CACHE_HOME"] = ""
	return e


static func _now() -> Dictionary:
	return compute(OS.get_name(), _env())


## The base that holds `prim/` for per-user data (the XDG data home).
static func data_home() -> String:
	return str(_now()["data_home"])


## The cache root: the directory that carries the CACHEDIR.TAG (`<XDG cache>/prim`, or `...\prim\cache` on Windows).
static func cache_home() -> String:
	return str(_now()["cache_home"])


static func avatars_dir() -> String:
	return str(_now()["avatars_dir"])


static func worlds_dir() -> String:
	return str(_now()["worlds_dir"])


static func avatar_cache_dir() -> String:
	return str(_now()["avatar_cache_dir"])


## The person's home ("" when unknown), for `~/` in a path: HOME, or USERPROFILE on Windows.
static func home() -> String:
	var e := _env()
	return _clean(str(e["USERPROFILE" if OS.get_name() == "Windows" else "HOME"]))


## `~/x` made absolute against `home()`; any other path as it came.
static func expand(p: String) -> String:
	if p.begins_with("~/") or (OS.get_name() == "Windows" and p.begins_with("~\\")):
		var h := home()
		return h.path_join(p.substr(2)) if h != "" else p
	return p


## A path in the form to show a person (backslashes on Windows).
static func display(p: String) -> String:
	return p.replace("/", "\\") if OS.get_name() == "Windows" else p


## Creates the avatars and worlds folders (empty, with a README.txt each) when they are not there; a folder that exists is
## left alone, README included. True when both folders exist afterwards.
## In a debug build, PRIM_DATA_GUARD names the only directory trees (":" separated) a test may write under: a creation outside it is refused
## and counted in `violations`, so a test that reaches the real data directory fails instead of writing there.
static func ensure_library() -> bool:
	var ok := true
	for pair in [[avatars_dir(), AVATARS_README], [worlds_dir(), WORLDS_README]]:
		var d: String = pair[0]
		if d == "":
			ok = false
			continue
		if DirAccess.dir_exists_absolute(d):
			continue
		if not _allowed(d):
			violations += 1
			push_error("paths: refused to create a library folder outside the test data directory")
			ok = false
			continue
		if DirAccess.make_dir_recursive_absolute(d) != OK:
			ok = false
			continue
		var f := FileAccess.open(d.path_join(README_NAME), FileAccess.WRITE)
		if f != null:
			f.store_string(pair[1])
			f.close()
	return ok


static func _allowed(d: String) -> bool:
	var guard := TestHook.get_hook("PRIM_DATA_GUARD") # one or more roots, separated by ":"
	if guard == "":
		return true
	for root in guard.split(":", false):
		if _clean(d).begins_with(_clean(root) + "/"):
			return true
	return false


## Creates the downloaded-avatar cache directory and, the first time, the cache root's CACHEDIR.TAG. No downloader uses it
## yet. True when the directory exists afterwards.
static func ensure_cache() -> bool:
	var d := avatar_cache_dir()
	if d == "" or not _allowed(d):
		if d != "":
			violations += 1
		return false
	if DirAccess.make_dir_recursive_absolute(d) != OK:
		return false
	var tag := cache_home().path_join("CACHEDIR.TAG")
	if not FileAccess.file_exists(tag):
		var f := FileAccess.open(tag, FileAccess.WRITE)
		if f != null:
			f.store_string(CACHEDIR_TAG)
			f.close()
	return true


## The "Open folder" button: makes sure the folder exists, records the request, then asks the file manager to show it
## (`OS.shell_show_in_file_manager`; a test sets `opener` so nothing real starts). Returns an Error code (OK, or why not).
static func open_folder(dir: String) -> int:
	if dir == "":
		return ERR_FILE_BAD_PATH
	if not DirAccess.dir_exists_absolute(dir):
		if not _allowed(dir):
			violations += 1
			return ERR_UNAUTHORIZED
		DirAccess.make_dir_recursive_absolute(dir)
	opened.append(dir)
	if opener.is_valid():
		return int(opener.call(dir))
	if DisplayServer.get_name() == "headless":
		return ERR_UNAVAILABLE # no file manager to ask
	return int(OS.shell_show_in_file_manager(display(dir), true))
