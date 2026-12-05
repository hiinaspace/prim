extends SceneTree
## The default room holds only what it should: every node by name, nothing emissive, one unshadowed
## light, the grid and its labels. Stray debug objects (the glowing capsule, pillars) fail here.
##   godot --headless --path client --script res://world/tests/run_greybox.gd
## Exit code is the number of failed checks.

const PrimWorld := preload("res://world/prim_world.gd")
const ScaleMarks := preload("res://world/scale_marks.gd")

## Every node the room may contain, with why it is there (docs/PRIM_WORLD.md, "the default room").
const EXPECTED := {
	"Floor": "the grid floor", "Ceiling": "plain ceiling", "WallScreen": "wall the screen is on",
	"WallBack": "wall behind the viewers", "WallLeft": "left wall", "WallRight": "right wall",
	"AxisX": "floor line along X through the origin", "AxisZ": "floor line along Z through the origin",
	"OriginMark": "plate at the origin", "ForwardArrow": "points toward the screen (-Z)",
	"Screen": "the film", "ScreenFrame": "dark frame behind the film",
	"LeftSpeaker": "left movie speaker", "RightSpeaker": "right movie speaker", "Spawn": "where a member starts",
	"Sun": "the one light, no shadows", "WorldEnvironment": "added by the loader from the markup"}
const SCALE_MARK_COUNT := 6 + 10 + 3
var fails := 0


func _init() -> void:
	var w := PrimWorld.load_file("res://room/greybox.glb")
	check("greybox.glb loads", w.root != null)
	if w.root == null:
		quit(1)
		return
	var got := []
	for c in w.root.get_children():
		got.append(str(c.name))
	got.sort()
	var want := EXPECTED.keys()
	want.sort()
	check("the room contains exactly the expected nodes", got == want, "got %s" % str(got))
	var meshes: Array = w.root.find_children("*", "MeshInstance3D", true, false)
	var lights: Array = w.root.find_children("*", "Light3D", true, false)
	check("exactly one light, directional, no shadow", lights.size() == 1 and lights[0] is DirectionalLight3D
		and not (lights[0] as DirectionalLight3D).shadow_enabled, str(lights))
	var emissive := 0
	var capsules := 0
	var maxdim := 0.0
	for m in meshes:
		var mesh: Mesh = (m as MeshInstance3D).mesh
		if mesh is CapsuleMesh or mesh is CylinderMesh or mesh is SphereMesh:
			capsules += 1
		for i in mesh.get_surface_count():
			var mat := mesh.surface_get_material(i) as BaseMaterial3D
			if mat != null and mat.emission_enabled:
				emissive += 1
		maxdim = maxf(maxdim, (m as MeshInstance3D).get_aabb().size.length())
	check("nothing emissive", emissive == 0)
	check("no capsule, cylinder or sphere", capsules == 0)
	check("room is no bigger than 8 x 12 x 3.6 m (diagonal %.2f)" % maxdim, maxdim < Vector3(8, 3.6, 12).length() + 0.01)
	var floor_mat := ((w.root.get_node("Floor") as MeshInstance3D).mesh.surface_get_material(0) as BaseMaterial3D)
	check("floor has the generated grid texture, mipmapped and anisotropic", floor_mat.albedo_texture != null
		and floor_mat.albedo_texture.get_image().has_mipmaps()
		and floor_mat.texture_filter == BaseMaterial3D.TEXTURE_FILTER_LINEAR_WITH_MIPMAPS_ANISOTROPIC)
	check("environment: flat ambient, no glow", w.placement.environment.has("ambient") and w.placement.environment.get("glow") == false)
	var marks := ScaleMarks.build(w.placement.scale_marks)
	check("scale marks: %d labels" % marks.get_child_count(), marks.get_child_count() == SCALE_MARK_COUNT)
	var texts := []
	for l in marks.get_children():
		texts.append((l as Label3D).text)
	check("scale marks read x=-3..3, z=-5..5 (no 0), y=1..3", "x=3" in texts and "x=-3" in texts and "z=-5" in texts
		and "z=5" in texts and "y=2" in texts and not "x=0" in texts, str(texts))
	print("greybox: %d failure(s)" % fails)
	quit(fails)


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail if not ok else ""])
	if not ok:
		fails += 1
