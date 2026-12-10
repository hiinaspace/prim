extends RefCounted
## The list of worlds this client can show. The list is local; what a room shares is a world's id (world_state.gd).
##
## Sources, in order: the built-in default (room/greybox.glb), then each directory given (by default the pack's
## `res://room/worlds`, `$PRIM_WORLDS_DIR`, the worlds library (ui/paths.gd: `$XDG_DATA_HOME/prim/worlds`), and the legacy
## `<config>/prim/worlds`). A directory may hold a `worlds.json`:
##   [{"id": "r3", "name": "Rock R3", "file": "r3.glb", "detail": "125k tris", "hide": ["Node"], "shader_params": {"k": 0.0}}, ...]
## `hide` and `shader_params` make a variant of one file (PrimWorld.apply_options). Without a manifest every .glb or
## .gltf in the directory is listed by its file name. An entry that is skipped (its file is missing, it resolves outside
## its directory after `..` and symlinks, its id is not a shareable id, or the id is already taken) is left out with a
## warning, kept in `last_warnings` for the caller. A world's id is what the room shares (world_state.gd), so ids are
## 1..32 characters of [a-z0-9._-] and unique. The local choice is remembered per profile in `prim-world.json`, next to
## the profile's `prim-menu.json`; it applies when no room is open.

const DEFAULT := {"id": "greybox", "name": "Greybox (default)", "path": "res://room/greybox.glb", "detail": "plain room, the shipped default"}
const VoicePanel := preload("res://ui/voice_panel.gd")
const WorldState := preload("res://world/world_state.gd")
const Paths := preload("res://ui/paths.gd")

## What the last `entries()` call skipped, one plain sentence each.
static var last_warnings: Array = []


static func _warn(msg: String) -> void:
	last_warnings.append(msg)
	push_warning("world catalog: " + msg)


## The path with `..` and symbolic links resolved, component by component (the engine has no realpath). res:// and
## user:// paths are returned simplified: they hold no links the pack could follow out of itself.
static func real_path(p: String) -> String:
	if p.contains("://"):
		return p.simplify_path()
	var todo: Array = Array(p.replace("\\", "/").split("/", false))
	var cur := ""
	if not todo.is_empty() and str(todo[0]).ends_with(":"):
		cur = str(todo.pop_front())
	var da := DirAccess.open("/") if cur == "" else DirAccess.open(cur + "/")
	var hops := 0
	while not todo.is_empty():
		var c: String = str(todo.pop_front())
		if c == "." or c == "":
			continue
		if c == "..":
			cur = cur.substr(0, maxi(cur.rfind("/"), 0))
			continue
		var nxt := cur + "/" + c
		if da != null and da.is_link(nxt):
			hops += 1
			if hops > 40:
				return "" # a loop of links
			var t := da.read_link(nxt).replace("\\", "/")
			var parts: Array = Array(t.split("/", false))
			if t.begins_with("/"):
				cur = ""
			elif t.length() > 1 and t[1] == ":":
				cur = str(parts.pop_front())
			parts.append_array(todo)
			todo = parts
			continue
		cur = nxt
	return cur if cur != "" else "/"


## True when `path` is `dir` itself or lies inside it once both are resolved.
static func contained(dir: String, path: String) -> bool:
	var d := real_path(dir)
	var r := real_path(path)
	if d == "" or r == "":
		return false
	if not d.ends_with("/"):
		d += "/"
	return r.begins_with(d)


static func default_dirs() -> Array:
	var dirs := ["res://room/worlds"]
	var env := OS.get_environment("PRIM_WORLDS_DIR")
	if env != "":
		dirs.append(env)
	var lib := Paths.worlds_dir()
	if lib != "":
		dirs.append(lib) # the default library, ahead of the legacy folder (a duplicate id is skipped, the first wins)
	var cfg := VoicePanel.default_settings_path().get_base_dir()
	if cfg != "" and cfg != "user:":
		dirs.append(cfg.path_join("worlds"))
	return dirs


static func entries(dirs: Array = []) -> Array:
	if dirs.is_empty():
		dirs = default_dirs()
	last_warnings = []
	var out := [DEFAULT.duplicate()]
	var seen := {"greybox": true}
	for d in dirs:
		for e in _dir_entries(str(d)):
			if seen.has(e.id):
				_warn("world id '%s' (%s) is already taken; skipped" % [e.id, str(e.path).get_file()])
				continue
			seen[e.id] = true
			out.append(e)
	return out


static func _dir_entries(dir: String) -> Array:
	var out := []
	if not DirAccess.dir_exists_absolute(dir):
		return out
	var manifest := dir.path_join("worlds.json")
	if FileAccess.file_exists(manifest):
		var parsed = JSON.parse_string(FileAccess.get_file_as_string(manifest))
		if parsed is Array:
			for m in parsed:
				if not m is Dictionary or str(m.get("id", "")) == "" or str(m.get("file", "")) == "":
					_warn("%s: an entry without an id or a file; skipped" % manifest)
					continue
				if not WorldState.valid_id(str(m.id)):
					_warn("%s: '%s' is not a usable world id (1 to 32 of a-z 0-9 . - _); skipped" % [manifest, str(m.id)])
					continue
				var path := dir.path_join(str(m.file))
				if not contained(dir, path):
					_warn("%s: '%s' points outside its directory; skipped" % [manifest, str(m.file)])
					continue
				if not FileAccess.file_exists(path):
					_warn("%s: world '%s' lists %s, which is not there; skipped" % [manifest, str(m.id), str(m.file)])
					continue
				var e := {"id": str(m.id), "name": str(m.get("name", m.id)), "path": path, "detail": str(m.get("detail", ""))}
				if m.get("hide") is Array:
					e["hide"] = m.hide
				if m.get("shader_params") is Dictionary:
					e["shader_params"] = m.shader_params
				out.append(e)
		return out
	var files := Array(DirAccess.get_files_at(dir))
	files.sort()
	for f in files:
		var fs := str(f)
		if fs.get_extension().to_lower() in ["glb", "gltf"]:
			var stem := fs.get_basename()
			var wid := WorldState.sanitize(stem)
			if wid == "" or not contained(dir, dir.path_join(fs)):
				_warn("%s: '%s' is not a usable world file; skipped" % [dir, fs])
				continue
			out.append({"id": wid, "name": stem.replace("_", " ").replace("-", " "), "path": dir.path_join(fs), "detail": ""})
	return out


## The entry with exactly this id ({} when there is none). Ids are unique in a list `entries()` built; a developer's
## entry (`dev_entry`) has an id no catalog entry can have.
static func find(list: Array, id: String) -> Dictionary:
	for e in list:
		if str(e.id) == id:
			return e
	return {}


## A world named on the command line (`--world PATH` / $PRIM_WORLD): local to this machine, listed under an id of its own
## ("dev:" plus the file's name, a prefix no shareable id can carry), never shared with a room and never remembered.
static func dev_entry(path: String) -> Dictionary:
	return {"id": "dev:" + WorldState.sanitize(path.get_file().get_basename()), "name": "--world: %s" % path.get_file(), "path": path,
		"detail": "from the command line, only on this machine", "local": true}


static func choice_path() -> String:
	return VoicePanel.default_settings_path().get_base_dir().path_join("prim-world.json")


static func load_choice() -> String:
	var p := choice_path()
	if not FileAccess.file_exists(p):
		return ""
	var d = JSON.parse_string(FileAccess.get_file_as_string(p))
	return str(d.get("world", "")) if d is Dictionary else ""


static func save_choice(id: String) -> void:
	var p := choice_path()
	DirAccess.make_dir_recursive_absolute(p.get_base_dir())
	var f := FileAccess.open(p, FileAccess.WRITE)
	if f == null:
		push_warning("world choice not saved: %s" % p)
		return
	f.store_string(JSON.stringify({"world": id}))
