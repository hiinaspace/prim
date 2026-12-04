extends SceneTree
## --world / PRIM_WORLD: a missing or invalid file falls back to the default room with a message; a good file is used.
##   godot --headless --path client --script res://world/tests/run_world_arg.gd
const PrimWorld := preload("res://world/prim_world.gd")
const DEFAULT := "res://room/greybox.glb"
var fails := 0


func _init() -> void:
	check("--world beats the env var", PrimWorld.requested_path(PackedStringArray(["--desktop", "--world", "a.glb"]), "b.glb") == "a.glb")
	check("env var used without the flag", PrimWorld.requested_path(PackedStringArray(["--desktop"]), " b.glb ") == "b.glb")
	check("nothing requested is empty", PrimWorld.requested_path(PackedStringArray(), "") == "")
	check("a trailing --world with no value is ignored", PrimWorld.requested_path(PackedStringArray(["--world"]), "") == "")
	var r := PrimWorld.load_requested("", DEFAULT)
	check("no request: default room, no reason", r.root != null and r.used == DEFAULT and r.fallback_reason == "")
	r = PrimWorld.load_requested("/nonexistent/none.glb", DEFAULT)
	check("absent file: default room with a 'not found' reason", r.root != null and r.used == DEFAULT and "not found" in r.fallback_reason, r.fallback_reason)
	var bad := "user://not_a_world.glb"
	var f := FileAccess.open(bad, FileAccess.WRITE)
	f.store_string("this is not a glb")
	f.close()
	r = PrimWorld.load_requested(ProjectSettings.globalize_path(bad), DEFAULT)
	check("invalid file: default room with a 'not a loadable' reason", r.root != null and r.used == DEFAULT and "not a loadable" in r.fallback_reason, r.fallback_reason)
	r = PrimWorld.load_requested(ProjectSettings.globalize_path("res://world/tests/fixture.gltf"), DEFAULT)
	check("a good file is used", r.root != null and r.used.ends_with("fixture.gltf") and r.fallback_reason == "", r.get("fallback_reason", ""))
	print("world_arg: %d failure(s)" % fails)
	quit(fails)


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail if not ok else ""])
	if not ok:
		fails += 1
