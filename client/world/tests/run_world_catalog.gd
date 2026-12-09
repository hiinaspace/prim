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
	_containment_and_ids(base)
	OS.execute("rm", ["-rf", base])
	quit(fails)


## Item 2 and 4 of the world-switch review round: an entry must stay inside its directory, a missing file is a warning, ids are
## unique and exact, and the command-line world cannot be mistaken for a catalog entry.
func _containment_and_ids(base: String) -> void:
	var d := base + "/contain/cat"
	DirAccess.make_dir_recursive_absolute(d + "/sub")
	DirAccess.make_dir_recursive_absolute(base + "/contain/elsewhere")
	_write(base + "/contain/outside.glb", "x")
	_write(base + "/contain/elsewhere/far.glb", "x")
	_write(d + "/inside.glb", "x")
	_write(d + "/sub/deep.glb", "x")
	OS.execute("ln", ["-s", base + "/contain/outside.glb", d + "/link.glb"])
	OS.execute("ln", ["-s", base + "/contain/elsewhere", d + "/linkdir"])
	OS.execute("ln", ["-s", "sub", d + "/inner"]) # a link that stays inside is fine
	_write(d + "/worlds.json", JSON.stringify([
		{"id": "ok", "file": "inside.glb"}, {"id": "deep", "file": "sub/deep.glb"},
		{"id": "viadots", "file": "sub/../inside.glb"},
		{"id": "parent", "file": "../outside.glb"}, {"id": "abs", "file": base + "/contain/outside.glb"},
		{"id": "link", "file": "link.glb"}, {"id": "linkdir", "file": "linkdir/far.glb"},
		{"id": "innerlink", "file": "inner/deep.glb"},
		{"id": "gone", "file": "missing.glb"}, {"id": "Bad Id", "file": "inside.glb"},
		{"id": "ok", "file": "sub/deep.glb"}]))
	var list := Catalog.entries([d])
	var ids := []
	for e in list:
		ids.append(e.id)
	check("a manifest entry resolves inside its catalog directory (dots, symlinks, absolute paths are checked)",
		ids == ["greybox", "ok", "deep", "viadots", "innerlink"], str(ids))
	var w := "\n".join(Catalog.last_warnings)
	check("every skipped entry is a warning: outside, link out, missing file, bad id, duplicate id",
		Catalog.last_warnings.size() == 7 and w.contains("'../outside.glb' points outside") and w.contains("'link.glb' points outside")
		and w.contains("'linkdir/far.glb' points outside") and w.contains("missing.glb, which is not there") and w.contains("'Bad Id'")
		and w.contains("'ok' (deep.glb) is already taken"), w)
	check("a missing file at discovery is listed, not silently dropped", w.contains("missing.glb"))
	check("real_path folds dots and links", Catalog.real_path(d + "/sub/../inside.glb") == Catalog.real_path(d) + "/inside.glb"
		and Catalog.real_path(d + "/link.glb") == Catalog.real_path(base + "/contain/outside.glb"))
	var bare := base + "/contain/barecat"
	DirAccess.make_dir_recursive_absolute(bare)
	OS.execute("ln", ["-s", base + "/contain/outside.glb", bare + "/Escape Hatch.glb"])
	_write(bare + "/My World.glb", "x")
	var bl := Catalog.entries([bare])
	check("without a manifest the file name becomes a shareable id and an escaping link is skipped",
		bl.size() == 2 and bl[1].id == "my-world" and Catalog.last_warnings.size() == 1, str(bl.map(func(e): return e.id)))
	# the --world entry gets an id of its own; lookup is exact
	var dev := Catalog.dev_entry("/somewhere/inside.glb")
	list.insert(1, dev)
	check("the command-line world has its own id, not a catalog id", dev.id == "dev:inside" and Catalog.find(list, "ok").path == d + "/inside.glb")
	var dup := Catalog.dev_entry("/x/ok.glb")
	check("a command-line world cannot share an id with a manifest world", Catalog.find(list, dup.id).is_empty() and dup.id != "ok" and dup.local)
	list.insert(1, {"id": "dev", "name": "A catalog world that is called dev", "path": d + "/sub/deep.glb"})
	check("lookup is exact", Catalog.find(list, "dev").path.ends_with("deep.glb") and Catalog.find(list, "dev:inside").path == "/somewhere/inside.glb")
