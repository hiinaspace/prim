extends RefCounted
## The list of avatars this client can wear, and the one remembered for next time. Local to this machine: nothing here is
## sent to a peer.
##
## Where the list comes from: the same place as the one local avatar (local_avatar.gd): $PRIM_AVATAR, else the profile's
## `local_avatar.json`. That path may be
##   a .vrm file                 one avatar
##   a folder                    every .vrm in it, and every .vrm directly inside each of its sub-folders ("one level down";
##                               nothing deeper), each with its sidecar when there is one beside it
## and the built-in default avatar is always the first entry. Listing reads only names and file sizes: no file is opened
## for parsing and nothing is loaded (a thousand avatars list as fast as ten). A symbolic link is not listed (the loader
## refuses links anyway). The list is capped at MAX_ENTRIES.
##
## Names are file or folder stems, cleaned for display (printable characters, at most MAX_NAME of them), and ids are the same
## cleaned to [a-z0-9._-] and made unique. Ids never contain a path. Nothing here logs a name or a path: counts only.
##
## The remembered choice is one id in `prim-avatar.json` beside the profile's `prim-menu.json` (as the remembered world is in
## `prim-world.json`), so a named profile has its own. At start `LocalAvatar.choice()` asks `apply_remembered`.

const VoicePanel := preload("res://ui/voice_panel.gd")
const Guard := preload("res://avatar/avatar_guard.gd")

const DEFAULT_ID := "default"
const DEFAULT_NAME := "Sample avatar (default)"
const MAX_NAME := 40
const MAX_ENTRIES := 200
const HINT_NONE := "No avatar folder is set. Put avatars in a folder (one .vrm each, loose or in its own sub-folder) and point PRIM_AVATAR at it."
const HINT_MISSING := "The avatar folder was not found. Check the folder PRIM_AVATAR (or the saved avatar setting) names."
const HINT_EMPTY := "No .vrm avatars found one level down in the avatar folder. Put one .vrm per avatar there, loose or in its own sub-folder."


static func default_entry() -> Dictionary:
	return {"id": DEFAULT_ID, "name": DEFAULT_NAME, "detail": "built in", "path": "", "sidecar": "", "size": 0, "default": true}


## A display name: printable characters only (control characters, line breaks and the bidi controls dropped), runs of spaces
## folded, at most MAX_NAME characters; "Avatar" when nothing is left.
static func clean_name(raw: String) -> String:
	var out := ""
	for i in raw.length():
		var c := raw.unicode_at(i)
		if c < 0x20 or c == 0x7f or (c >= 0x80 and c < 0xa0) or (c >= 0x200b and c <= 0x200f) or (c >= 0x202a and c <= 0x202e) or (c >= 0x2066 and c <= 0x2069) or c == 0xfeff:
			continue
		out += String.chr(c)
	out = out.replace("_", " ").strip_edges()
	while out.contains("  "):
		out = out.replace("  ", " ")
	if out.length() > MAX_NAME:
		out = out.substr(0, MAX_NAME - 1).strip_edges() + "~"
	return out if out != "" else "Avatar"


## An id from a name: lower case [a-z0-9._-], at most 32 characters, never empty.
static func make_id(name: String) -> String:
	var out := ""
	for i in name.length():
		var ch := name.substr(i, 1).to_lower()
		out += ch if ch.length() == 1 and (ch >= "a" and ch <= "z" or ch >= "0" and ch <= "9" or ch in [".", "-"]) else "-"
	while out.contains("--"):
		out = out.replace("--", "-")
	out = out.strip_edges().trim_prefix("-").trim_suffix("-")
	if out.length() > 32:
		out = out.substr(0, 32)
	return out if out != "" else "avatar"


static func _size_text(bytes: int) -> String:
	if bytes >= 1048576:
		return "%.1f MB" % (bytes / 1048576.0)
	return "%d KB" % maxi(1, int(ceil(bytes / 1024.0)))


static func _file_size(p: String) -> int:
	var f := FileAccess.open(p, FileAccess.READ)
	if f == null:
		return -1
	var n := f.get_length()
	f.close()
	return n


## <stem>.prim.json beside the .vrm. `loose` (the .vrm shares its folder with other avatars): only that one; in an avatar's
## own folder the same fallbacks as the single-avatar loader (prim.json, then any *.prim.json).
static func _sidecar(vrm: String, loose: bool) -> String:
	if loose:
		var c := vrm.get_base_dir().path_join(vrm.get_file().get_basename() + ".prim.json")
		return c if FileAccess.file_exists(c) and not Guard.is_link(c) else ""
	var dir := vrm.get_base_dir()
	for c in [vrm.get_file().get_basename() + ".prim.json", "prim.json"]:
		if FileAccess.file_exists(dir.path_join(c)) and not Guard.is_link(dir.path_join(c)):
			return dir.path_join(c)
	var files := Array(DirAccess.get_files_at(dir))
	files.sort()
	for f in files:
		if ((f as String).ends_with(".prim.json") or (f as String).ends_with("_prim.json")) and not Guard.is_link(dir.path_join(f)):
			return dir.path_join(f)
	return ""


static func _entry(name: String, vrm: String, loose: bool) -> Dictionary:
	var size := _file_size(vrm)
	if size < 0:
		return {}
	var side := _sidecar(vrm, loose)
	var detail := _size_text(size) + (", with materials" if side != "" else "")
	return {"id": "", "name": clean_name(name), "detail": detail, "path": vrm, "sidecar": side, "size": size, "default": false}


## What `asked` (a path, "" for none) lists: {entries: [default first, then by name], hint: String, skipped: int}.
## `skipped` counts what was left out (links, past the cap), for a log line that names nothing.
static func list(asked: String) -> Dictionary:
	var out := [default_entry()]
	var found := []
	var skipped := 0
	var hint := ""
	if asked.begins_with("~/"):
		asked = OS.get_environment("HOME").path_join(asked.substr(2))
	if asked == "":
		hint = HINT_NONE
	elif DirAccess.dir_exists_absolute(asked):
		var top := DirAccess.get_files_at(asked)
		for f in top:
			if f.get_extension().to_lower() == "vrm":
				if Guard.is_link(asked.path_join(f)):
					skipped += 1
				else:
					var e := _entry(f.get_basename(), asked.path_join(f), true)
					if not e.is_empty():
						found.append(e)
		for d in DirAccess.get_directories_at(asked):
			var sub := asked.path_join(d)
			if Guard.is_link(sub):
				skipped += 1
				continue
			var vrms := []
			for f in DirAccess.get_files_at(sub):
				if f.get_extension().to_lower() == "vrm":
					if Guard.is_link(sub.path_join(f)):
						skipped += 1
					else:
						vrms.append(f)
			for f in vrms:
				var e := _entry(d if vrms.size() == 1 else "%s - %s" % [d, f.get_basename()], sub.path_join(f), false)
				if not e.is_empty():
					found.append(e)
		if found.is_empty():
			hint = HINT_EMPTY
	elif FileAccess.file_exists(asked):
		if asked.get_extension().to_lower() == "vrm" and not Guard.is_link(asked):
			var e := _entry(asked.get_file().get_basename(), asked, true)
			if not e.is_empty():
				found.append(e)
		else:
			hint = "The avatar path is not a .vrm file or a folder."
	else:
		hint = HINT_MISSING
	found.sort_custom(func(a, b): return (a.name as String).naturalnocasecmp_to(b.name) < 0 or ((a.name as String).naturalnocasecmp_to(b.name) == 0 and (a.path as String) < (b.path as String)))
	var seen := {DEFAULT_ID: true}
	for e in found:
		if out.size() > MAX_ENTRIES:
			skipped += 1
			continue
		var base := make_id(e.name)
		var id := base
		var n := 2
		while seen.has(id):
			id = "%s-%d" % [base.substr(0, 28), n]
			n += 1
		seen[id] = true
		e["id"] = id
		out.append(e)
	return {"entries": out, "hint": hint, "skipped": skipped}


static func find(entries: Array, id: String) -> Dictionary:
	for e in entries:
		if str(e.id) == id:
			return e
	return {}


# ---- the remembered choice ----------------------------------------------------------------------

static func choice_path() -> String:
	return VoicePanel.default_settings_path().get_base_dir().path_join("prim-avatar.json")


static func load_choice() -> String:
	var p := choice_path()
	if not FileAccess.file_exists(p):
		return ""
	var d = JSON.parse_string(FileAccess.get_file_as_string(p))
	return str(d.get("avatar", "")) if d is Dictionary else ""


static func save_choice(id: String) -> bool:
	var p := choice_path()
	DirAccess.make_dir_recursive_absolute(p.get_base_dir())
	var f := FileAccess.open(p, FileAccess.WRITE)
	if f == null:
		push_warning("avatar choice not saved")
		return false
	f.store_string(JSON.stringify({"avatar": id}))
	return true


## `c` is what local_avatar.gd resolved from the path alone ({ok, path, sidecar, name, remote}). With a remembered choice,
## that choice wins: the default avatar, or an entry of today's list (its path and sidecar). A remembered avatar that is not in
## the list any more gives the default with a notice; one that is listed but then fails to load is the loader's business (it
## falls back to the default with its own fixed reason). Nothing remembered: `c` unchanged and no notice (null).
## Returns {choice, notice}.
static func apply_remembered(c: Dictionary, asked: String) -> Dictionary:
	var rem := load_choice()
	if rem == "":
		# Nothing remembered. A folder of several avatars is a list to choose from, not one avatar: the sample is worn
		# until one is picked. (One avatar, loose or in its folder, is today's single-avatar behaviour.)
		if c.get("ok", false) and DirAccess.dir_exists_absolute(asked.replace("~/", OS.get_environment("HOME") + "/")) and list(asked)["entries"].size() > 2:
			var d := c.duplicate()
			d["ok"] = false
			return {"choice": d, "notice": ""}
		return {"choice": c, "notice": null}
	var out := c.duplicate()
	if rem == DEFAULT_ID:
		out["ok"] = false
		return {"choice": out, "notice": ""}
	var e := find(list(asked)["entries"], rem)
	if e.is_empty():
		out["ok"] = false
		return {"choice": out, "notice": "The avatar you wore last time is no longer in the avatar folder. Showing the sample avatar."}
	out["ok"] = true
	out["path"] = e.path
	out["sidecar"] = e.sidecar
	out["name"] = "avatar"
	return {"choice": out, "notice": ""}
