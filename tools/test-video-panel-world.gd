extends SceneTree
## Where a world puts the video panel: the test world's marker, the default behind the audience for a world with a screen
## and no marker, and nothing for a world with no screen. Loads the real glTF files through PrimWorld.
##   godot --headless --xr-mode off --path client --script ../tools/test-video-panel-world.gd
const PrimWorld := preload("res://world/prim_world.gd")
const Host := preload("res://media/video_panel/panel_host.gd")
var bad := 0


func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok:
		bad += 1


func _initialize() -> void:
	var t := PrimWorld.load_file("res://room/worlds/video-panel-test.glb")
	var p: Dictionary = t.placement
	check(t.root != null and p.video_panel != null, "the test world has a video_panel marker")
	if p.video_panel != null:
		check((p.video_panel.pos as Vector3).distance_to(Vector3(-3.95, 1.1, -1.0)) < 0.01, "at its place on the left wall: %s" % str(p.video_panel.pos))
		check((p.video_panel.normal as Vector3).distance_to(Vector3.RIGHT) < 0.01, "facing into the room (+X): %s" % str(p.video_panel.normal))
		check(is_equal_approx(p.video_panel.width, 2.0), "2 m wide")
		var pl: Dictionary = Host.placement_for(p)
		check(pl.get("source") == "marker" and absf(pl.width - 2.0) < 0.001, "placement_for uses the marker")
		check((pl.xf.basis.z as Vector3).distance_to(Vector3.RIGHT) < 0.01 and (pl.xf.basis.y as Vector3).distance_to(Vector3.UP) < 0.01, "its basis faces +X and stays upright")
		check(p.warnings.size() == 0, "and loads without warnings: %s" % str(p.warnings))
	var g := PrimWorld.load_file("res://room/greybox.glb")
	var gp: Dictionary = g.placement
	check(gp.video_panel == null, "the default greybox has no marker")
	var d: Dictionary = Host.placement_for(gp)
	check(d.get("source") == "default", "a world with a screen and no marker gets the default")
	if d.has("xf"):
		var o: Vector3 = d.xf.origin
		check(o.z > 0.0 and absf(o.x) < 4.0 and o.z < 6.0, "behind the audience, inside the room: %s" % str(o))
		check((d.xf.basis.z as Vector3).distance_to(Vector3(0, 0, -1)) < 0.01, "turned to face the screen wall")
		check(absf(o.y - 1.095) < 0.02, "centre %.2f m up: its lower edge is 0.55 m off the floor" % o.y)
		check(o.distance_to(gp.spawn.pos) > 4.0, "well away from the spawn point (the audience) so it does not sit on them")
	check(Host.placement_for({"video_panel": null, "screen": null, "spawn": null}).is_empty(), "no screen and no marker: no panel")
	# the golden: adding the key does not change what the golden world summary reports for the old keys
	check(gp.screen != null and gp.spawn != null and gp.speakers.size() == 2, "the old placement keys are as before")
	print("test-video-panel-world: %s" % ("FAILED (%d)" % bad if bad > 0 else "all passed"))
	quit(1 if bad > 0 else 0)
