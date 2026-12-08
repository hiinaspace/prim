# Prints the default world's spawn pose and the screen, and the spawn-to-screen distance and bearing.
#   godot --headless --path client --script tools/spawn-check.gd
extends SceneTree
func _initialize() -> void:
	var P = load("res://world/prim_world.gd")
	var l = P.load_file("res://room/greybox.glb")
	var pl = l.placement
	var sp = pl.spawn
	var sc = pl.screen
	print("spawn pos=", sp.pos, " yaw_deg=", rad_to_deg(sp.yaw))
	print("screen pos=", sc.pos, " size=", sc.size, " keys=", sc.keys())
	var fwd := Vector3(0, 0, -1).rotated(Vector3.UP, sp.yaw)
	var to: Vector3 = sc.pos - sp.pos
	var flat := Vector3(to.x, 0, to.z)
	print("horizontal distance=", flat.length(), " eye(1.6) distance=", (sc.pos - (sp.pos + Vector3(0, 1.6, 0))).length())
	print("bearing off straight ahead deg=", rad_to_deg(fwd.signed_angle_to(flat.normalized(), Vector3.UP)))
	print("elevation to screen centre from eye deg=", rad_to_deg(atan2(sc.pos.y - (sp.pos.y + 1.6), flat.length())))
	print("screen angular width deg=", rad_to_deg(2.0 * atan(sc.size.x / 2.0 / flat.length())))
	quit()
