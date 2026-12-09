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
## for parsing and nothing is loaded. A symbolic link is not listed (the loader refuses links too). The scan is bounded while
## it runs, not after: it stops at MAX_ENTRIES avatars, MAX_FOLDERS sub-folders and MAX_NAMES directory names, and says so in the
## hint. Each folder is read once (its sidecar is looked up in the names already read).
##
## Names are file or folder stems, cleaned for display (printable characters, at most MAX_NAME of them), and ids are the same
## cleaned to [a-z0-9._-] and made unique. Ids never contain a path. Nothing here logs a name or a path: counts only.
##
## The remembered choice is one value in `prim-avatar.json` beside the profile's `prim-menu.json` (as the remembered world is in
## `prim-world.json`), so a named profile has its own: "default", or the avatar's path relative to the avatar folder ("a.vrm",
## "folder/a.vrm"; never a display id, which depends on its siblings). It is written through a temporary file and renamed, never
## through a link, read with a size cap, and a malformed one is "no preference" with one notice. At start `LocalAvatar.choice()`
## asks `apply_remembered`, which resolves just that one path: nothing is listed at start.

const VoicePanel := preload("res://ui/voice_panel.gd")
const Guard := preload("res://avatar/avatar_guard.gd")
const TestHook := preload("res://avatar/test_hook.gd")

const DEFAULT_ID := "default"
const DEFAULT_NAME := "Sample avatar (default)"
const MAX_NAME := 40
const MAX_ENTRIES := 200
const MAX_FOLDERS := 100 # sub-folders read
const MAX_NAMES := 4000 # directory names looked at, all folders together
const MAX_CHOICE_BYTES := 1024
const CHOICE_DEFAULT := "default"
const HINT_MORE := "There are more avatars in the folder than are listed here. Move the ones you want first into fewer folders."
const NOTICE_BAD_CHOICE := "Your saved avatar choice could not be read. Ignoring it."
const NOTICE_GONE := "The avatar you wore last time is no longer in the avatar folder. Showing the sample avatar."
const HINT_NONE := "No avatar folder is set. Put avatars in a folder (one .vrm each, loose or in its own sub-folder) and point PRIM_AVATAR at it."
const HINT_MISSING := "The avatar folder was not found. Check the folder PRIM_AVATAR (or the saved avatar setting) names."
const HINT_EMPTY := "No .vrm avatars found one level down in the avatar folder. Put one .vrm per avatar there, loose or in its own sub-folder."


static func default_entry() -> Dictionary:
	return {"id": DEFAULT_ID, "name": DEFAULT_NAME, "detail": "built in", "path": "", "rel": CHOICE_DEFAULT, "sidecar": "", "size": 0, "default": true}


## Characters that never show in a name: controls, the line and paragraph separators, and every format or default-ignorable
## character (zero-width and bidi controls, word joiner and the invisible math operators, the combining grapheme joiner,
## Hangul and Khmer fillers, variation selectors, soft hyphen, the Arabic and Syriac number-sign format characters, the
## invisible musical formatting), private use, surrogates, non-characters, tag characters. Godot has no category query, so this
## is the Unicode DerivedCoreProperties Default_Ignorable_Code_Point set plus the Cf blocks, as ranges.
const HIDDEN_RANGES := [
	[0x00, 0x1f], [0x7f, 0x9f], [0xad, 0xad], [0x034f, 0x034f], [0x0600, 0x0605], [0x061c, 0x061c], [0x06dd, 0x06dd],
	[0x070f, 0x070f], [0x0890, 0x0891], [0x08e2, 0x08e2], [0x115f, 0x1160], [0x17b4, 0x17b5], [0x180b, 0x180f],
	[0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x206f], [0x3164, 0x3164], [0xd800, 0xf8ff], [0xfe00, 0xfe0f],
	[0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xffff], [0x110bd, 0x110bd], [0x110cd, 0x110cd], [0x13430, 0x1343f],
	[0x1bca0, 0x1bca3], [0x1d173, 0x1d17a], [0xe0000, 0xe0fff], [0xf0000, 0x10ffff]]


static func _hidden_char(c: int) -> bool:
	if c == 0x34f and TestHook.get_hook("PRIM_FAULT") == "avatar-name-invisible": # oracle fault: the grapheme joiner shows
		return false
	for r in HIDDEN_RANGES:
		if c >= r[0] and c <= r[1]:
			return true
	return false


## A display name: printable characters only (see `_hidden_char`), runs of spaces folded, at most MAX_NAME of them; "Avatar"
## when nothing is left.
static func clean_name(raw: String) -> String:
	var out := ""
	for i in mini(raw.length(), MAX_NAME * 4):
		var c := raw.unicode_at(i)
		if _hidden_char(c):
			continue
		out += String.chr(c)
	out = out.replace("_", " ").strip_edges()
	while out.contains("  "):
		out = out.replace("  ", " ")
	if out.length() > MAX_NAME:
		out = out.substr(0, MAX_NAME - 1).strip_edges() + "~"
	return out if out != "" else "Avatar"


## An id from a name: lower case [a-z0-9._-], at most 32 characters, never empty. Ids are for the menu's buttons during one
## listing; they are not what is remembered (see `rel`).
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


## One folder, read once: {files: [names of regular files], dirs: [names of folders], links: n, names: n, cut: bool}. At most
## `budget` names are looked at (cut: true when there were more). Links are counted, not returned.
static func _read_dir(path: String, budget: int) -> Dictionary:
	var out := {"files": [], "dirs": [], "links": 0, "names": 0, "cut": false}
	var d := DirAccess.open(path)
	if d == null:
		return out
	d.include_hidden = false
	d.list_dir_begin()
	var n := d.get_next()
	while n != "":
		if out["names"] >= budget:
			out["cut"] = true
			break
		out["names"] += 1
		if d.is_link(n):
			out["links"] += 1
		elif d.current_is_dir():
			out["dirs"].append(n)
		else:
			out["files"].append(n)
		n = d.get_next()
	d.list_dir_end()
	return out


## The material sidecar beside a .vrm, looked up in the names of its folder (`files`, already read): <stem>.prim.json; and
## in an avatar's own folder (`loose` false) also prim.json, then any *.prim.json (the single-avatar loader's rule).
static func _sidecar(vrm: String, files: Array, loose: bool) -> String:
	var dir := vrm.get_base_dir()
	var own: String = vrm.get_file().get_basename() + ".prim.json"
	if own in files:
		return dir.path_join(own)
	if loose:
		return ""
	if "prim.json" in files:
		return dir.path_join("prim.json")
	var sorted := files.duplicate()
	sorted.sort()
	for f in sorted:
		if (f as String).ends_with(".prim.json") or (f as String).ends_with("_prim.json"):
			return dir.path_join(f)
	return ""


static func _entry(name: String, vrm: String, rel: String, files: Array, loose: bool) -> Dictionary:
	var size := _file_size(vrm)
	if size < 0:
		return {}
	var side := _sidecar(vrm, files, loose)
	var detail := _size_text(size) + (", with materials" if side != "" else "")
	return {"id": "", "name": clean_name(name), "detail": detail, "path": vrm, "rel": rel, "sidecar": side, "size": size, "default": false}


static func _expand(asked: String) -> String:
	if asked.begins_with("~/"):
		return OS.get_environment("HOME").path_join(asked.substr(2))
	return asked


static func _is_vrm(f: String) -> bool:
	return f.get_extension().to_lower() == "vrm"


## What `asked` (a path, "" for none) lists: {entries: [default first, then by name], hint: String, skipped: int}.
## `skipped` counts what was left out (links, past the caps), for a log line that names nothing.
static func list(asked: String) -> Dictionary:
	var out := [default_entry()]
	var found := []
	var skipped := 0
	var hint := ""
	var capped := false
	asked = _expand(asked)
	if asked == "":
		hint = HINT_NONE
	elif DirAccess.dir_exists_absolute(asked):
		var top := _read_dir(asked, MAX_NAMES)
		var budget := MAX_NAMES - int(top["names"])
		skipped += int(top["links"])
		capped = bool(top["cut"])
		var tops: Array = top["files"]
		for f in tops:
			if _is_vrm(f):
				if found.size() >= MAX_ENTRIES:
					capped = true
					break
				var e := _entry(f.get_basename(), asked.path_join(f), f, tops, true)
				if not e.is_empty():
					found.append(e)
		var dirs: Array = top["dirs"]
		if dirs.size() > MAX_FOLDERS:
			capped = true
		for k in mini(dirs.size(), MAX_FOLDERS):
			if found.size() >= MAX_ENTRIES or budget <= 0:
				capped = true
				break
			var d: String = dirs[k]
			var sub := _read_dir(asked.path_join(d), budget)
			budget -= int(sub["names"])
			skipped += int(sub["links"])
			capped = capped or bool(sub["cut"])
			var files: Array = sub["files"]
			var vrms := files.filter(func(f): return _is_vrm(f))
			for f in vrms:
				if found.size() >= MAX_ENTRIES:
					capped = true
					break
				var e := _entry(d if vrms.size() == 1 else "%s - %s" % [d, f.get_basename()], asked.path_join(d).path_join(f), d + "/" + f, files, false)
				if not e.is_empty():
					found.append(e)
		if found.is_empty():
			hint = HINT_EMPTY
		elif capped:
			hint = HINT_MORE
	elif FileAccess.file_exists(asked):
		if _is_vrm(asked) and not Guard.is_link(asked):
			var e := _entry(asked.get_file().get_basename(), asked, asked.get_file(), [asked.get_base_dir().path_join(asked.get_file().get_basename() + ".prim.json").get_file()] if FileAccess.file_exists(asked.get_base_dir().path_join(asked.get_file().get_basename() + ".prim.json")) else [], true)
			if not e.is_empty():
				found.append(e)
		else:
			hint = "The avatar path is not a .vrm file or a folder."
	else:
		hint = HINT_MISSING
	if capped:
		skipped += 1
	found.sort_custom(func(a, b): return (a.name as String).naturalnocasecmp_to(b.name) < 0 or ((a.name as String).naturalnocasecmp_to(b.name) == 0 and (a.rel as String) < (b.rel as String)))
	var seen := {DEFAULT_ID: true}
	for e in found:
		var base := make_id(e.name)
		var id := base
		var n := 2
		while seen.has(id):
			id = "%s-%d" % [base.substr(0, 28), n]
			n += 1
		seen[id] = true
		e["id"] = id
		out.append(e)
	return {"entries": out, "hint": hint, "skipped": skipped, "capped": capped}


static func find(entries: Array, id: String) -> Dictionary:
	for e in entries:
		if str(e.id) == id:
			return e
	return {}


## True when the avatar folder `asked` holds more than one avatar (stops looking at the second). A folder of several is a
## list to choose from, not one avatar.
static func holds_several(asked: String) -> bool:
	asked = _expand(asked)
	if not DirAccess.dir_exists_absolute(asked):
		return false
	var n := 0
	var top := _read_dir(asked, 400)
	for f in top["files"]:
		if _is_vrm(f):
			n += 1
	if n >= 2:
		return true
	for k in mini((top["dirs"] as Array).size(), 20):
		var sub := _read_dir(asked.path_join(top["dirs"][k]), 400)
		for f in sub["files"]:
			if _is_vrm(f):
				n += 1
		if n >= 2:
			return true
	return false


# ---- one remembered path ------------------------------------------------------------------------

## A relative path that may be remembered: "a.vrm" or "folder/a.vrm", plain names only.
static func valid_rel(rel: String) -> bool:
	if rel == "" or rel.length() > 300 or rel.begins_with("/") or rel.contains("\\") or rel.contains(":"):
		return false
	var parts := rel.split("/")
	if parts.size() > 2:
		return false
	for p in parts:
		if p == "" or p == "." or p == "..":
			return false
	return _is_vrm(parts[parts.size() - 1])


## The entry for `rel` under the avatar path `asked`, found without listing anything; {} when it is not there, is not a regular
## file or sits behind a link.
static func resolve_rel(asked: String, rel: String) -> Dictionary:
	asked = _expand(asked)
	if asked == "" or not valid_rel(rel):
		return {}
	var vrm := ""
	var files: Array = []
	var loose := not rel.contains("/")
	if DirAccess.dir_exists_absolute(asked):
		if Guard.is_link(asked.path_join(rel.get_base_dir())) and not loose:
			return {}
		vrm = asked.path_join(rel)
		files = _read_dir(vrm.get_base_dir(), 2000)["files"]
	elif FileAccess.file_exists(asked) and rel == asked.get_file() and _is_vrm(asked):
		vrm = asked
		var side := asked.get_base_dir().path_join(asked.get_file().get_basename() + ".prim.json")
		files = [side.get_file()] if FileAccess.file_exists(side) else []
	else:
		return {}
	if not FileAccess.file_exists(vrm) or Guard.is_link(vrm):
		return {}
	var e := _entry(rel.get_base_dir().get_file() if not loose else rel.get_file().get_basename(), vrm, rel, files, loose)
	if not e.is_empty():
		e["id"] = make_id(e["name"])
	return e


## The path of `path` relative to the avatar path `asked`, "" when it is not under it.
static func rel_of(asked: String, path: String) -> String:
	asked = _expand(asked)
	if path == "" or asked == "":
		return ""
	if path == asked:
		return path.get_file()
	if path.begins_with(asked.trim_suffix("/") + "/"):
		return path.substr(asked.trim_suffix("/").length() + 1)
	return ""


# ---- the remembered choice ----------------------------------------------------------------------

static func choice_path() -> String:
	return VoicePanel.default_settings_path().get_base_dir().path_join("prim-avatar.json")


## {state: "none" | "ok" | "bad", rel: String}. "none": no file. "bad": there is something that is not a usable choice (a
## link, a directory, too large, not JSON, the wrong type, an unusable value).
static func read_choice() -> Dictionary:
	var p := choice_path()
	if Guard.is_link(p) or DirAccess.dir_exists_absolute(p):
		return {"state": "bad", "rel": "", "size": -1}
	if not FileAccess.file_exists(p):
		return {"state": "none", "rel": "", "size": -1}
	var f := FileAccess.open(p, FileAccess.READ)
	if f == null:
		return {"state": "bad", "rel": "", "size": -1}
	var raw := f.get_buffer(MAX_CHOICE_BYTES + 1)
	f.close()
	if raw.size() > MAX_CHOICE_BYTES:
		return {"state": "bad", "rel": "", "size": -1}
	var d: Variant = JSON.parse_string(raw.get_string_from_utf8())
	if not d is Dictionary or not (d as Dictionary).get("avatar") is String:
		return {"state": "bad", "rel": "", "size": -1}
	var rel: String = d["avatar"]
	if rel != CHOICE_DEFAULT and not valid_rel(rel):
		return {"state": "bad", "rel": "", "size": -1}
	var size := -1 # an older file has none: then any size is accepted
	if (d as Dictionary).has("size"):
		if not ((d as Dictionary)["size"] is float or (d as Dictionary)["size"] is int) or float(d["size"]) < 0:
			return {"state": "bad", "rel": "", "size": -1}
		size = int(d["size"])
	return {"state": "ok", "rel": rel, "size": size}


## The remembered value ("" for none or unusable), for tests and the picker.
static func load_choice() -> String:
	return str(read_choice()["rel"])


## Writes the choice through a temporary file in the same folder and renames it over the old one. Never writes through a link
## or onto a directory. False (and a fixed warning) when anything fails; the old choice then stays as it was.
static func save_choice(rel: String, size: int = -1) -> bool:
	if rel != CHOICE_DEFAULT and not valid_rel(rel):
		return false
	var p := choice_path()
	# one name per writer (process id and random bytes), so two saves at once never share a file
	var tmp := "%s.%d.%s.tmp" % [p, OS.get_process_id(), Crypto.new().generate_random_bytes(8).hex_encode()]
	if TestHook.get_hook("PRIM_FAULT") == "avatar-fixed-tmp":
		tmp = p + ".tmp" # oracle fault: the fixed name
	DirAccess.make_dir_recursive_absolute(p.get_base_dir())
	if DirAccess.dir_exists_absolute(p) or DirAccess.dir_exists_absolute(tmp):
		push_warning("avatar choice not saved: the settings location is not a file")
		return false
	if Guard.is_link(p):
		push_warning("avatar choice not saved: the settings file is a link")
		return false
	if Guard.is_link(tmp) or FileAccess.file_exists(tmp):
		DirAccess.remove_absolute(tmp) # a link someone left at this exact name: removed, never followed
	var f := FileAccess.open(tmp, FileAccess.WRITE)
	if f == null:
		push_warning("avatar choice not saved")
		return false
	var body := {"avatar": rel}
	if size >= 0 and rel != CHOICE_DEFAULT:
		body["size"] = size
	var wrote := f.store_string(JSON.stringify(body))
	f.close()
	if not wrote or DirAccess.rename_absolute(tmp, p) != OK:
		DirAccess.remove_absolute(tmp)
		push_warning("avatar choice not saved")
		return false
	return true


## `c` is what local_avatar.gd resolved from the path alone ({ok, path, sidecar, name, remote}). With a remembered choice,
## that choice wins: the default avatar, or its one file under the avatar folder (resolved by its path, nothing listed). A
## remembered avatar that is not there any more gives the default with a notice; one that is there but then fails to load is
## the loader's business (it falls back to the default with its own fixed reason). An unreadable saved choice is "no
## preference" with one notice. Nothing remembered: `c` unchanged and no notice (null), except that a folder of several avatars
## wears the sample until one is picked. Returns {choice, notice}.
static func apply_remembered(c: Dictionary, asked: String) -> Dictionary:
	var rc := read_choice()
	var bad: bool = rc["state"] == "bad"
	if rc["state"] != "ok":
		if c.get("ok", false) and holds_several(asked):
			var d := c.duplicate()
			d["ok"] = false
			return {"choice": d, "notice": NOTICE_BAD_CHOICE if bad else ""}
		return {"choice": c, "notice": NOTICE_BAD_CHOICE if bad else null}
	var out := c.duplicate()
	if rc["rel"] == CHOICE_DEFAULT:
		out["ok"] = false
		return {"choice": out, "notice": ""}
	var e := resolve_rel(asked, rc["rel"])
	if not e.is_empty() and int(rc.get("size", -1)) >= 0 and int(e["size"]) != int(rc["size"]) and TestHook.get_hook("PRIM_FAULT") != "avatar-size-ignored":
		e = {} # the same name now holds another file (another folder, or the file was replaced): it is not what was chosen
	if e.is_empty():
		out["ok"] = false
		return {"choice": out, "notice": NOTICE_GONE}
	out["ok"] = true
	out["path"] = e.path
	out["sidecar"] = e.sidecar
	out["name"] = "avatar"
	return {"choice": out, "notice": ""}
