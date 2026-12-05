extends RefCounted
## Metre labels for a world that asks for them (`scale_marks` in its PRIM_world root, docs/PRIM_WORLD.md):
## text a screenshot can be read against. glTF cannot carry text, so the client draws it.
## "x=2" every metre along the floor's X axis, "z=-3" along its Z axis, "y=2" up the left wall.
## Flat on the floor the text is upright for someone facing -Z (the screen). PRIM_SCALE_MARKS=0 turns them off.

static func build(marks: Dictionary) -> Node3D:
	var root := Node3D.new()
	root.name = "ScaleMarks"
	if marks.is_empty() or OS.get_environment("PRIM_SCALE_MARKS") == "0":
		return root
	var x: Array = marks.get("x", [])
	var z: Array = marks.get("z", [])
	for i in range(int(x[0]), int(x[1]) + 1) if x.size() == 2 else []:
		if i != 0:
			root.add_child(_label("x=%d" % i, Vector3(i, 0.012, 0.28), true))
	for i in range(int(z[0]), int(z[1]) + 1) if z.size() == 2 else []:
		if i != 0:
			root.add_child(_label("z=%d" % i, Vector3(0.34, 0.012, i), true))
	for h in marks.get("heights", []):
		var l := _label("y=%d" % int(h), Vector3(float(marks.get("wall_x", -3.98)), float(h), -5.0), false)
		l.rotation = Vector3(0, deg_to_rad(90.0), 0) # on the left wall, facing +X
		root.add_child(l)
	return root


static func _label(text: String, pos: Vector3, flat: bool) -> Label3D:
	var l := Label3D.new()
	l.name = text.replace("=", "_").replace("-", "m")
	l.text = text
	l.position = pos
	l.pixel_size = 0.0035
	l.font_size = 64
	l.outline_size = 10
	l.modulate = Color(0.16, 0.16, 0.16)
	l.outline_modulate = Color(0.75, 0.75, 0.75)
	l.shaded = false
	l.double_sided = false
	if flat:
		l.rotation = Vector3(deg_to_rad(-90.0), 0, 0)
	return l
