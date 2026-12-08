extends SceneTree
## The world list (world/world_catalog.gd): the built-in default first, then the worlds a directory offers (a worlds.json
## manifest, or every .glb/.gltf by file name), and the choice remembered next to the profile's other settings.
##   godot --headless --xr-mode off --path client --script res://world/tests/run_world_catalog.gd
const Catalog := preload("res://world/world_catalog.gd")
var fails := 0


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail])
	if not ok:
		fails += 1


func _write(path: String, text: String) -> void:
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_string(text)
	f.close()


func _init() -> void:
	var base := "/tmp/prim-world-catalog-test-%d" % OS.get_process_id()
	DirAccess.make_dir_recursive_absolute(base + "/with-manifest")
	DirAccess.make_dir_recursive_absolute(base + "/bare")
	DirAccess.make_dir_recursive_absolute(base + "/profile-a")
	DirAccess.make_dir_recursive_absolute(base + "/profile-b")
	_write(base + "/with-manifest/one.glb", "x")
	_write(base + "/with-manifest/worlds.json", JSON.stringify([
		{"id": "one", "name": "One", "file": "one.glb", "detail": "first"},
		{"id": "one-b", "name": "One without ornaments", "file": "one.glb", "hide": ["Ornaments"], "shader_params": {"k": 0.0}},
		{"id": "nofile", "name": "Listed but absent", "file": "absent.glb"},
		{"name": "No id", "file": "one.glb"}]))
	_write(base + "/bare/rock_cave.glb", "x")
	_write(base + "/bare/notes.txt", "x")
	var list := Catalog.entries([base + "/with-manifest", base + "/bare", base + "/does-not-exist"])
	var ids := []
	for e in list:
		ids.append(e.id)
	check("the built-in default is first", list[0].id == "greybox" and list[0].path == "res://room/greybox.glb", str(ids))
	check("manifest entries follow, bare files are listed by name, absent files and entries without an id are skipped",
		ids == ["greybox", "one", "one-b", "rock_cave"], str(ids))
	check("a variant carries its hide list and shader params and the same file", list[2].path == list[1].path and list[2].hide == ["Ornaments"] and list[2].shader_params == {"k": 0.0})
	check("detail text comes from the manifest", list[1].detail == "first")
	check("a bare file gets a readable name", list[3].name == "rock cave", list[3].name)
	check("find by id", Catalog.find(list, "rock_cave").path.ends_with("rock_cave.glb") and Catalog.find(list, "nope").is_empty())
	# the remembered choice lives beside the profile's settings, so two profiles differ
	OS.set_environment("PRIM_AUDIO_SETTINGS", base + "/profile-a/audio.json")
	check("no choice yet reads as the default", Catalog.load_choice() == "")
	Catalog.save_choice("one-b")
	check("a saved choice reads back", Catalog.load_choice() == "one-b")
	OS.set_environment("PRIM_AUDIO_SETTINGS", base + "/profile-b/audio.json")
	check("another profile has its own choice", Catalog.load_choice() == "")
	Catalog.save_choice("rock_cave")
	OS.set_environment("PRIM_AUDIO_SETTINGS", base + "/profile-a/audio.json")
	check("saving in one profile leaves the other's alone", Catalog.load_choice() == "one-b")
	_write(base + "/profile-a/prim-world.json", "not json")
	check("a damaged choice file reads as the default", Catalog.load_choice() == "")
	OS.execute("rm", ["-rf", base])
	quit(fails)
