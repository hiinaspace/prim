extends RefCounted
## AV2: the avatar this person chose to wear, loaded from OUTSIDE the repo (a purchased or private avatar
## never ships in a bundle). Where it comes from, first match wins:
##   1. the environment variable PRIM_AVATAR
##   2. `local_avatar.json` in this profile's user data dir: {"path": "..."}
##   3. the default avatars folder (ui/paths.gd: $XDG_DATA_HOME/prim/avatars, %LOCALAPPDATA%\prim\avatars): a single avatar
##      in it is worn; with several, the sample is worn until one is picked on the Avatars page
## The path is either a `.vrm` file or a folder holding one. Beside the VRM, optionally:
##   <name>.prim.json (or prim.json)  the lilToon material sidecar written by the avatar exporter; with it the
##                                    avatar gets liltoon-godot toon materials and its exact eye point
##   tex/                              the textures that sidecar names (paths in it are relative to its folder)
## Without a sidecar the VRM's own materials are used. Anything wrong (missing, not a VRM, too big, no humanoid)
## is explained in plain words in `notice` and the sample avatar is worn instead; nothing here stops the client.
##
## Who sees it: only the owner, unless PRIM_AVATAR_REMOTE=same (a debug build only, see test_hook.gd), which draws
## every OTHER member with the same file too (two windows on one machine, one avatar; there is no avatar transfer
## until AV3, so a friend's client without the file shows Alicia for you, and you show as Alicia on theirs).
## Notices never name the folder, a file or a material from the owner's disk (they reach logs and diagnostics).

const Loader := preload("res://avatar/alicia_loader.gd")
const BodyScript := preload("res://avatar/body.gd")
const Guard := preload("res://avatar/avatar_guard.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const Catalog := preload("res://avatar/avatar_catalog.gd")
const Paths := preload("res://ui/paths.gd")

static var _choice: Dictionary = {}
static var _resolved := false
static var scans := 0 # how many times a start looked into the configured avatar path (tests)
static var notice := "" # plain-language message about the last resolve/load problem; "" when fine
static var worn_path := "" # the avatar file actually worn on the local body ("" for the sample): what loaded, not what was asked


## {ok, path, sidecar, name, remote}. ok=false: wear Alicia (notice says why, unless nothing was asked for).
static func choice() -> Dictionary:
	if not _resolved:
		# The avatar remembered from the menu's Avatars page wins over the configured path when there is one, so it is read first:
		# with one, the folder is not looked into at all (only the one remembered file is resolved).
		var asked := asked_path()
		if Catalog.read_choice()["state"] == "ok" and TestHook.get_hook("PRIM_FAULT") != "avatar-enumerate-first":
			_choice = {"ok": false, "path": "", "sidecar": "", "name": "", "remote": TestHook.get_hook("PRIM_AVATAR_REMOTE") == "same"}
			notice = ""
		else:
			var env := OS.get_environment("PRIM_AVATAR")
			var setting := _settings_path()
			_choice = resolve(env, setting)
			if env == "" and setting == "" and asked != "" and Catalog.list(asked)["entries"].size() > 1:
				_choice = resolve("", asked) # nothing configured: the default library, when something is in it
			scans += 1
		var r := Catalog.apply_remembered(_choice, asked)
		_choice = r["choice"]
		if r["notice"] != null:
			notice = str(r["notice"])
		_resolved = true
	return _choice


## The avatar folder or file in effect: $PRIM_AVATAR, else the profile's local_avatar.json, else the default library
## (Paths.avatars_dir()); "" only when there is no home to put a library in.
static func asked_path() -> String:
	var env := OS.get_environment("PRIM_AVATAR")
	if env != "":
		return env
	var s := _settings_path()
	return s if s != "" else Paths.avatars_dir()


## The avatar now worn, for what asks `choice()` later (the Avatars page changes it without a restart).
static func set_worn(c: Dictionary) -> void:
	_choice = c
	_resolved = true
	worn_path = str(c["path"]) if c.get("ok", false) else ""


static func reset() -> void: # tests
	_resolved = false
	notice = ""
	worn_path = ""


static func _settings_path() -> String:
	var p := "user://local_avatar.json"
	if FileAccess.file_exists(p):
		var j: Variant = JSON.parse_string(FileAccess.get_file_as_string(p))
		if j is Dictionary and str((j as Dictionary).get("path", "")) != "":
			return str(j["path"])
	return ""


static func resolve(env_path: String, setting_path: String) -> Dictionary:
	var asked := env_path if env_path != "" else setting_path
	var out := {"ok": false, "path": "", "sidecar": "", "name": "", "remote": TestHook.get_hook("PRIM_AVATAR_REMOTE") == "same"}
	notice = ""
	if asked == "":
		return out
	asked = Paths.expand(asked)
	var vrm := asked
	if DirAccess.dir_exists_absolute(asked):
		var found := PackedStringArray()
		var others := 0
		for f in DirAccess.get_files_at(asked):
			if f.get_extension().to_lower() == "vrm":
				if not Guard.is_link(asked.path_join(f)):
					found.append(f)
			elif f.get_extension().to_lower() in ["glb", "gltf", "fbx", "unitypackage", "blend", "pmx"]:
				others += 1
		found.sort()
		if found.is_empty():
			notice = "The selected avatar folder has no .vrm file%s. Showing the sample avatar." % (
				(" (it has %d other model file(s); Prim needs a VRM export of the avatar)" % others) if others > 0 else "")
			return out
		vrm = asked.path_join(found[0])
	elif not FileAccess.file_exists(asked):
		notice = "Your avatar was not found at the configured path. Check PRIM_AVATAR or the saved avatar setting. Showing the sample avatar."
		return out
	if vrm.get_extension().to_lower() != "vrm":
		notice = "The selected avatar file is not a VRM (.vrm), which is the only avatar format Prim loads for now. Showing the sample avatar."
		return out
	if Guard.is_link(vrm):
		notice = "The selected avatar file is a symbolic link; Prim only wears a regular file. Showing the sample avatar."
		return out
	out["path"] = vrm
	out["name"] = "avatar"
	out["sidecar"] = _find_sidecar(vrm)
	out["ok"] = true
	return out


static func _find_sidecar(vrm: String) -> String:
	var dir := vrm.get_base_dir()
	var stem := vrm.get_file().get_basename()
	for c in [stem + ".prim.json", "prim.json"]:
		if FileAccess.file_exists(dir.path_join(c)) and not Guard.is_link(dir.path_join(c)):
			return dir.path_join(c)
	var files := Array(DirAccess.get_files_at(dir))
	files.sort()
	for f in files:
		if ((f as String).ends_with(".prim.json") or (f as String).ends_with("_prim.json")) and not Guard.is_link(dir.path_join(f)):
			return dir.path_join(f)
	return ""


## The options the loader needs for a choice: a sidecar means an exporter-made rig (own bone orientations),
## so godot-vrm's retarget is off and rig_normalize.gd does the humanoid orientation instead.
static func load_options(c: Dictionary) -> Dictionary:
	return {"skip_rotate": c["sidecar"] != "", "sidecar": c["sidecar"]}


## What was skipped from the owner's sidecar, in plain counts and fixed reasons (no names); "" when nothing was.
static func skipped_notice(model: Node) -> String:
	var info: Dictionary = model.get_meta("prim_materials", {}) if model != null else {}
	var rep: Dictionary = info.get("report", {})
	var parts := PackedStringArray()
	var m := int(rep.get("skipped_materials", 0))
	if m > 0:
		parts.append("%d material(s) in your avatar's sidecar were skipped as malformed or surplus" % m)
	var n := int(rep.get("skipped_textures", 0))
	if n > 0:
		var why := PackedStringArray()
		var by: Dictionary = rep.get("skipped_by_reason", {})
		for k in by:
			why.append("%d %s" % [by[k], k])
		parts.append("%d texture(s) named by your avatar's sidecar were skipped (%s)" % [n, ", ".join(why)])
	if parts.is_empty():
		return ""
	return "; ".join(parts) + "; those parts use plain colours."


## A Body wearing the chosen avatar (when `chosen`), or Alicia: the chosen one failing to load falls back to
## Alicia with `notice` set. Returns null only if Alicia fails too.
static func body_for(local: bool, height: float, chosen: bool) -> Node3D:
	var b: Node3D = BodyScript.new()
	var c := choice()
	if chosen and c["ok"]:
		if b.setup(local, height, c["path"], load_options(c)):
			if local:
				worn_path = str(c["path"])
			notice = skipped_notice(b.model)
			if notice != "":
				print("avatar: " + notice)
			return b
		notice = "Could not wear your avatar: %s. Showing the sample avatar." % Loader.last_error
		push_warning("avatar: " + notice)
		print("avatar: " + notice)
		b.free()
		b = BodyScript.new()
	if b.setup(local, height):
		if local:
			worn_path = ""
		return b
	b.free()
	return null
