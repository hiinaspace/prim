extends SceneTree
## The Steam Frame controller's shipped grip start values reach the wrist target (VRChat probe 2026-12-16; tools/test-fit-vrc-defaults.py pins the
## numbers to the measurements). WristFit alone: no native library, no avatar, no window.
##
##   godot --headless --path client -s res://avatar/wrist_fit_frame_test.gd
##
## Oracles restated here: on a Frame profile with the grip source and nothing set by the person, the idle shortcut is off and the wrist is 1.25 cm further
## along the fingers and 3.5 cm onto the back of the hand than the plain grip mapping (real cm, k times as far in avatar space); Index and Touch stay idle
## and plain; the "default" source stays plain on a Frame. Exit code 0 when all pass.

const WristFit := preload("res://avatar/wrist_fit.gd")
const Body := preload("res://avatar/body.gd")
const FRAME := "/interaction_profiles/valve/frame_controller_valve"
const INDEX := "/interaction_profiles/valve/index_controller"
const TOUCH := "/interaction_profiles/oculus/touch_controller"

var fails := 0


func _check(n: String, ok: bool, detail = "") -> void:
	print(("ok   " if ok else "FAIL ") + n + ("" if ok else "  " + str(detail)))
	if not ok:
		fails += 1


func _pose(side: String) -> Transform3D:
	var x := -0.3 if side == "left" else 0.3
	return Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)) * Basis(Vector3.UP, deg_to_rad(25.0)), Vector3(x, 1.15, -0.35))


func _init() -> void:
	for k in [1.0, 0.7]:
		var wf := WristFit.new()
		wf.path = "/nonexistent-dir/prim-fit.json"
		wf.scale_k = k
		wf.profile_override = {"left": FRAME, "right": FRAME}
		_check("frame (k %.1f): grip is the default source, the idle shortcut is off and the cache says active" % k, wf.source == "grip" and not wf.idle and wf.active, {"src": wf.source, "idle": wf.idle, "active": wf.active})
		for side in ["left", "right"]:
			var pose: Transform3D = _pose(side)
			var plain: Transform3D = Body.wrist_of(pose, side == "left", k)
			var got: Transform3D = wf.wrist_for(side, pose)
			var local: Vector3 = pose.basis.inverse() * (got.origin - plain.origin)
			var sx := 1.0 if side == "left" else -1.0
			var want: Vector3 = Vector3(sx * -0.035, -0.0125, 0.0) * k # grip frame: +X the left palm normal, -Y the fingers
			_check("frame (k %.1f) %s: the wrist is %.2f cm along and %.2f cm out from the plain mapping" % [k, side, -local.y * 100.0, sx * local.x * 100.0], local.distance_to(want) < 0.0005, {"local_cm": local * 100.0, "want_cm": want * 100.0})
		wf.source = "default"
		wf._recompute()
		_check("frame (k %.1f): the default (old aim) source gets no start values" % k, wf.idle or wf.base_of("left").values().all(func(v): return v == 0.0), wf.base_of("left"))
	for p in [INDEX, TOUCH]:
		var wf := WristFit.new()
		wf.path = "/nonexistent-dir/prim-fit.json"
		wf.profile_override = {"left": p, "right": p}
		var pose: Transform3D = _pose("left")
		_check("%s: grip stays idle and plain" % p.get_file(), wf.idle and not wf.active and wf.wrist_for("left", pose).origin.is_equal_approx(Body.wrist_of(pose, true).origin))
	print("FAILED %d" % fails if fails else "all passed")
	quit(1 if fails else 0)
