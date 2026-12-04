extends SceneTree
## A screen with `light` markup gets an AreaLight3D facing the room; `ssr` turns on screen-space reflections; without markup nothing is added.
##   godot --headless --path client --script res://world/tests/run_screen_light.gd
const PrimWorld := preload("res://world/prim_world.gd")
var fails := 0


func _world(light, ssr: bool) -> String:
	var sx := {"role": "screen", "width": 4.0, "height": 2.25}
	if light != null:
		sx["light"] = light
	var j := {"asset": {"version": "2.0"}, "extensionsUsed": ["PRIM_world"],
		"extensions": {"PRIM_world": {"version": 1, "environment": {"ambient": [0.1, 0.1, 0.1], "ssr": ssr}}},
		"scene": 0, "scenes": [{"nodes": [0, 1]}],
		"nodes": [{"name": "Screen", "translation": [0, 1.8, -5.95], "extensions": {"PRIM_world": sx}},
			{"name": "Spawn", "extensions": {"PRIM_world": {"role": "spawn"}}}]}
	var path := "user://screen_light_%d.gltf" % (1 if light != null else 0)
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_string(JSON.stringify(j))
	f.close()
	return ProjectSettings.globalize_path(path)


func _init() -> void:
	var r := PrimWorld.load_file(_world({"energy": 2.0, "range": 9.0}, true))
	check("world loads", r.root != null)
	root.add_child(r.root)
	var scr := r.root.get_node(r.placement.screen.path) as Node3D
	var l := scr.get_node_or_null("ScreenLight") as AreaLight3D
	check("ScreenLight added under the screen", l != null)
	if l != null:
		check("size is the screen's", l.area_size.is_equal_approx(Vector2(4.0, 2.25)), str(l.area_size))
		check("energy and range from markup", is_equal_approx(l.light_energy, 2.0) and is_equal_approx(l.area_range, 9.0))
		check("turned half a turn about Y relative to the +Z-facing screen", absf(absf(l.rotation.y) - PI) < 1e-4 and l.get_parent() == scr, str(l.rotation))
	var we := r.root.get_node("WorldEnvironment") as WorldEnvironment
	check("ssr opt-in", we.environment.ssr_enabled)
	var r2 := PrimWorld.load_file(_world(null, false))
	check("no markup: no light, ssr off", r2.root.get_node(r2.placement.screen.path).get_node_or_null("ScreenLight") == null
		and not (r2.root.get_node("WorldEnvironment") as WorldEnvironment).environment.ssr_enabled)
	print("screen_light: %d failure(s)" % fails)
	quit(fails)


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail if not ok else ""])
	if not ok:
		fails += 1
