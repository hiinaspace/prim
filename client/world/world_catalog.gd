extends RefCounted
## The list of worlds this client can show. Local to the client: nothing here is shared with the room.
##
## Sources, in order: the built-in default (room/greybox.glb), then each directory given (by default the pack's
## `res://room/worlds`, `$PRIM_WORLDS_DIR`, and `<config>/prim/worlds`). A directory may hold a `worlds.json`:
##   [{"id": "r3", "name": "Rock R3", "file": "r3.glb", "detail": "125k tris", "hide": ["Node"], "shader_params": {"k": 0.0}}, ...]
## `hide` and `shader_params` make a variant of one file (PrimWorld.apply_options). Without a manifest every .glb or
## .gltf in the directory is listed by its file name. A listed file that is not there is left out. The choice is
## remembered per profile in `prim-world.json`, next to the profile's `prim-menu.json`.

const DEFAULT := {"id": "greybox", "name": "Greybox (default)", "path": "res://room/greybox.glb", "detail": "plain room, the shipped default"}
const VoicePanel := preload("res://ui/voice_panel.gd")


static func default_dirs() -> Array:
	var dirs := ["res://room/worlds"]
	var env := OS.get_environment("PRIM_WORLDS_DIR")
	if env != "":
		dirs.append(env)
	var cfg := VoicePanel.default_settings_path().get_base_dir()
	if cfg != "" and cfg != "user:":
		dirs.append(cfg.path_join("worlds"))
	return dirs


static func entries(dirs: Array = []) -> Array:
	if dirs.is_empty():
		dirs = default_dirs()
	var out := [DEFAULT.duplicate()]
	var seen := {"greybox": true}
	for d in dirs:
		for e in _dir_entries(str(d)):
			if not seen.has(e.id):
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
					continue
				var path := dir.path_join(str(m.file))
				if not FileAccess.file_exists(path):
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
			out.append({"id": stem, "name": stem.replace("_", " ").replace("-", " "), "path": dir.path_join(fs), "detail": ""})
	return out


static func find(list: Array, id: String) -> Dictionary:
	for e in list:
		if str(e.id) == id:
			return e
	return {}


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
