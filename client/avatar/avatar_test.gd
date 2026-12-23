extends Node
## AV1 oracle probe, started by `--avatar-test MODE --test-dir DIR` (tools/test-avatar-ik.py, tools/test-avatar-body.py).
##
##   ik     M1: pose the local Alicia from fixed head-and-hands targets (LocalBody.script_override) and
##          measure the engine's own bones: hands on their targets, elbows bending the right way, feet on
##          the floor, head on the head, left/right on the right sides, fingers curled by the scripted curls;
##          then render the front of the head from two cameras that differ only in cull mask (what the owner
##          sees and what a mirror or another person sees) and compare. Writes DIR/ik.report.json and stills.
##   greybox  stills and measurements of the default room (tools/test-greybox-stills.py): the screen shows a
##          generated test pattern; PNGs from the spawn, the back corner, straight down, and with two Alicias in frame
##          (the local one posed by the IK probe, a second Body driven the same way); DIR/greybox.report.json holds
##          the measurements (grid spacing against a 1 m box, screen against room luminance, the node list).
##   body   M2/M3: a probe for product-path runs, polling DIR/cmd.txt:
##            drive NAME | stop        scripted motion on/off (the --drive motions)
##            drawing 0|1              set_drawing (the member record)
##            shot NAME                a PNG of the viewport
##            quit
##          and logging DIR/probe.jsonl (stats every second; stamped PrimRt.mono_us()).
##
## Everything measured here comes from the engine (skeleton bone transforms, rendered pixels), and the targets are
## restated in this file rather than read back from the body, so a wrong body cannot agree with itself.

const Body := preload("res://avatar/body.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const Motion := preload("res://avatar/motion.gd")
const Wire := preload("res://avatar/body_wire.gd")

var app
var dir := ""
var mode := ""
var checks: Array = []
var _off := 0
var _busy := false


func run(main, m: String, d: String) -> void:
	app = main
	dir = d
	mode = m
	name = "AvatarTest"
	process_priority = -1000
	if mode == "ik":
		_ik.call_deferred()
	elif mode == "body":
		_stat_loop.call_deferred()
	elif mode == "greybox":
		_greybox.call_deferred()
	elif mode == "fit" and TestHook.native_debug():
		var fs = preload("res://avatar/fit_shots.gd").new() # the Fit tools' pictures (tools/test-fit-shots.py)
		add_child(fs)
		fs.run(app, d)
	elif mode == "avatars" and TestHook.native_debug():
		var avs = preload("res://avatar/avatar_shots.gd").new() # the Avatars page's pictures (tools/test-avatars-shots.py)
		add_child(avs)
		avs.run(app, d)
	elif mode == "library" and TestHook.native_debug():
		var ls = preload("res://avatar/library_shots.gd").new() # the Avatars and Worlds pages with nothing configured (tools/test-avatars-shots.py --library)
		add_child(ls)
		ls.run(app, d)

	elif mode in ["worldstills", "worldstills3", "worldstills4", "worldstills5", "worldstills_r2"]: # grown-theater stills harnesses (worlds/grown-theater)
		var ws = load("res://world/tests/%s.gd" % mode.replace("worldstills", "world_stills")).new()
		add_child(ws)
		ws.run(main, d)
	elif mode == "vinestills": # vine auditions (worlds/grown-theater/vines_r1)
		var vs = load("res://world/tests/vine_stills.gd").new()
		add_child(vs)
		vs.run(main, d)


func _check(n: String, ok: bool, detail := {}) -> bool:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("avatar-test[%s]: %s %s %s" % [mode, "PASS" if ok else "FAIL", n, JSON.stringify(detail)])
	return ok


func _wait(pred: Callable, secs: float) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return pred.call()


func _settle(secs: float) -> void:
	await get_tree().create_timer(secs).timeout
	await get_tree().process_frame


func _jl(path: String, v: Dictionary) -> void:
	v["mono_us"] = PrimRt.mono_us()
	var f := FileAccess.open(path, FileAccess.READ_WRITE if FileAccess.file_exists(path) else FileAccess.WRITE)
	f.seek_end()
	f.store_line(JSON.stringify(v))
	f.close()


func _snap_png(n: String) -> void:
	# the menu and the status text hidden: a still of the scene, not of the HUD
	var hidden := []
	var stack: Array = [app]
	while not stack.is_empty():
		var nd: Node = stack.pop_back()
		for c in nd.get_children():
			if (c is Control or c is CanvasLayer) and c.visible:
				c.visible = false
				hidden.append(c)
			elif not c is Viewport:
				stack.append(c)
	await get_tree().process_frame
	await RenderingServer.frame_post_draw
	get_viewport().get_texture().get_image().save_png(dir.path_join(n + ".png"))
	for c in hidden:
		c.visible = true


# ---- M1 -----------------------------------------------------------------------------------

func _wrist(grip: Transform3D) -> Vector3:
	# Restated from the design: the humanoid wrist sits 6 cm along the grip's +Y.
	return grip.origin + grip.basis.y * 0.06


func _pole_ok(shoulder: Vector3, elbow: Vector3, hand: Vector3) -> Dictionary:
	var mid := shoulder.lerp(hand, 0.5)
	var d := hand - shoulder
	var along := clampf((elbow - shoulder).dot(d) / maxf(d.length_squared(), 1e-6), 0.0, 1.0)
	var pole := elbow - (shoulder + d * along)
	return {"below": pole.y <= 0.03, "pole": pole, "mid_y": mid.y}


func _measure(label: String, motion: String, base: Vector3, yaw: float, crouch_to: float = -1.0) -> Dictionary:
	var lb = app.local_body
	var b = lb.body
	var s := Motion.sample(motion, 0.0, base, yaw)
	lb.script_override = s
	app.camera.global_transform = s["head"]
	await _settle(2.2)
	var head: Transform3D = s["head"]
	var scale: float = b.model_scale
	var out := {"label": label}
	var ok := true
	var rows := {}
	for i in 2:
		var side := "Left" if i == 0 else "Right"
		var grip: Transform3D = s["left"] if i == 0 else s["right"]
		var want := _wrist(grip)
		var hb: Vector3 = b.bone_global(side + "Hand").origin
		var err := hb.distance_to(want)
		var sh: Vector3 = b.bone_global(side + "UpperArm").origin
		var el: Vector3 = b.bone_global(side + "LowerArm").origin
		var p := _pole_ok(sh, el, hb)
		var rel := head.basis.inverse() * (hb - head.origin)
		# the person's left is -X in the head's frame (right +X), whichever way they face
		var side_ok := (rel.x < 0.0) if i == 0 else (rel.x > 0.0)
		var want_rel := head.basis.inverse() * (want - head.origin)
		var side_want := (want_rel.x < 0.0) if i == 0 else (want_rel.x > 0.0)
		rows[side] = {"hand_err_m": snappedf(err, 0.001), "elbow_below": p["below"], "pole": [snappedf(p["pole"].x, 0.001), snappedf(p["pole"].y, 0.001), snappedf(p["pole"].z, 0.001)],
			"side_ok": side_ok or not side_want, "hand": [hb.x, hb.y, hb.z], "want": [want.x, want.y, want.z]}
	out["hands"] = rows
	# feet: on the floor, near the head's footprint
	var feet := {}
	for side in ["Left", "Right"]:
		var f: Vector3 = b.bone_global(side + "Foot").origin
		var rest_y: float = b.skeleton.get_bone_global_rest(b.skeleton.find_bone(side + "Foot")).origin.y * scale
		feet[side] = {"y": snappedf(f.y, 0.001), "rest_y": snappedf(rest_y, 0.001), "dy": snappedf(f.y - rest_y, 0.001),
			"xz_from_head": snappedf(Vector2(f.x - head.origin.x, f.z - head.origin.z).length(), 0.001)}
	out["feet"] = feet
	var hp: Vector3 = b.bone_global("Head").origin
	out["head"] = {"bone_y": snappedf(hp.y, 0.001), "eye_y": snappedf(head.origin.y, 0.001),
		"xz_err": snappedf(Vector2(hp.x - head.origin.x, hp.z - head.origin.z).length(), 0.001)}
	return out


func _ik() -> void:
	var ready: bool = await _wait(func(): return app.local_body != null and app.local_body.body != null and app.local_body._fitted, 60.0)
	_check("local Alicia loaded and fitted", ready, {"fault": OS.get_environment("PRIM_FAULT")})
	if not ready:
		_finish()
		return
	await _settle(0.5)
	var scn := [
		await _measure("stand_pose", "pose", Vector3(0, 1.7, 3.5), 0.0),
		await _measure("turned_pose", "pose", Vector3(-3.0, 1.7, -1.0), deg_to_rad(110.0)),
		await _measure("crouch_reach", "reach", Vector3(-1.0, 1.15, 2.5), deg_to_rad(-40.0)),
	]
	await _snap_png("pose_turned")
	for sc in scn:
		var l: String = sc["label"]
		for side in ["Left", "Right"]:
			var h: Dictionary = sc["hands"][side]
			_check("%s: %s hand bone within 5 cm of its target" % [l, side], h["hand_err_m"] <= 0.05, h)
			_check("%s: %s elbow bends the right way (below the shoulder-hand line)" % [l, side], h["elbow_below"], {"pole": h["pole"]})
			_check("%s: %s hand on the %s of the head" % [l, side, side.to_lower()], h["side_ok"], {})
		for side in ["Left", "Right"]:
			var f: Dictionary = sc["feet"][side]
			# the ankle may tilt in a crouch (heel up, toe down): require it above the floor and not floating
			_check("%s: %s foot on the floor (ankle 0.02 m above ground up to 4 cm over its standing height)" % [l, side], f["y"] >= 0.02 and f["dy"] <= 0.04, f)
			_check("%s: %s foot under the body (within 0.6 m of the head's footprint)" % [l, side], f["xz_from_head"] <= 0.6, f)
		_check("%s: head bone under the eye point (within 12 cm plus the avatar's own eye-forward offset)" % l, sc["head"]["xz_err"] <= 0.12 + absf(app.local_body.body.view_offset.z) * app.local_body.body.model_scale and sc["head"]["bone_y"] < sc["head"]["eye_y"] and sc["head"]["bone_y"] > sc["head"]["eye_y"] - 0.25, sc["head"])
	# fingers: the scripted curls are what is shown
	var lb = app.local_body
	var curl_ok := true
	var shown := []
	var want_c: PackedFloat32Array = lb.script_override["curls"]
	for h in 2:
		for f in 5:
			var c: float = lb.body.shown_curl(h, f)
			shown.append(snappedf(c, 0.001))
			if absf(c - want_c[h * 5 + f]) > 0.03:
				curl_ok = false
	_check("fingers show the scripted curls (each within 0.03)", curl_ok, {"shown": shown, "want": Array(want_c)})
	await _fingers_signed()
	await _palms()
	# first-person head hiding
	await _headhide()
	await _hand_stills()
	_finish()


# The geometry below uses only drawn bone positions (and the rest pose for a sign convention), never the driver's own numbers.
func _hand_geom(side: String) -> Dictionary:
	var b = app.local_body.body
	var w: Vector3 = b.bone_global(side + "Hand").origin
	var mid: Vector3 = b.bone_global(side + "MiddleProximal").origin
	var idx: Vector3 = b.bone_global(side + "IndexProximal").origin
	var lit: Vector3 = b.bone_global(side + "LittleProximal").origin
	var f := (mid - w).normalized()
	var n := f.cross(idx - lit).normalized()
	# sign: Alicia's rest pose is a T with palms down, so her palm normal at rest points down
	var sk: Skeleton3D = b.skeleton
	var r := func(n_: String) -> Vector3: return sk.get_bone_global_rest(sk.find_bone(side + n_)).origin
	var rf: Vector3 = ((r.call("MiddleProximal") as Vector3) - (r.call("Hand") as Vector3)).normalized()
	var rn := rf.cross((r.call("IndexProximal") as Vector3) - (r.call("LittleProximal") as Vector3)).normalized()
	if rn.y > 0.0:
		n = -n
	return {"f": f, "n": n, "wrist": w}


func _bend(side: String, finger: String) -> float:
	# how far the fingertip (distal bone) sits on the palm side of the finger's base: positive = curled toward the palm
	var b = app.local_body.body
	var g := _hand_geom(side)
	var d: Vector3 = b.bone_global(side + finger + "Distal").origin - b.bone_global(side + finger + "Proximal").origin
	return d.dot(g["n"])


func _fingers_signed() -> void:
	var lb = app.local_body
	var s := Motion.sample("reach", 0.0, Vector3(0, 1.7, 3.5), 0.0)
	var res := {}
	for c in [0.0, 1.0]:
		s["curls"] = PackedFloat32Array([c, c, c, c, c, c, c, c, c, c])
		lb.script_override = s
		app.camera.global_transform = s["head"]
		await _settle(1.2)
		for side in ["Left", "Right"]:
			for fg in ["Index", "Middle", "Ring", "Little"]:
				res["%s%s@%s" % [side, fg, str(int(c))]] = _bend(side, fg)
			var b = lb.body
			res["%sThumbIdx@%s" % [side, str(int(c))]] = (b.bone_global(side + "ThumbDistal").origin - b.bone_global(side + "IndexProximal").origin).length()
	for side in ["Left", "Right"]:
		for fg in ["Index", "Middle", "Ring", "Little"]:
			var d: float = res["%s%s@1" % [side, fg]] - res["%s%s@0" % [side, fg]]
			_check("fingers: %s %s moves toward the palm as curl goes 0 to 1 (>= 2 cm)" % [side, fg], d >= 0.02, {"bend_0": res["%s%s@0" % [side, fg]], "bend_1": res["%s%s@1" % [side, fg]]})
		var t0: float = res["%sThumbIdx@0" % side]
		var t1: float = res["%sThumbIdx@1" % side]
		_check("fingers: %s thumb tip moves toward the index base (>= 10%%)" % side, t1 <= t0 * 0.9, {"d0": t0, "d1": t1})


func _v(v: Vector3) -> Array:
	return [snappedf(v.x, 0.01), snappedf(v.y, 0.01), snappedf(v.z, 0.01)]


func _angle_deg(a: Vector3, b: Vector3) -> float:
	return rad_to_deg(acos(clampf(a.dot(b), -1.0, 1.0)))


func _palms() -> void:
	# The intended hand is the motion's own flat orientation (fingers -Z, palm -Y at identity), not the grip.
	var lb = app.local_body
	for pose in ["pose", "reach", "roll"]:
		var s := Motion.sample(pose, 0.0, Vector3(0, 1.7, 3.5), deg_to_rad(30.0))
		s["curls"] = PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
		lb.script_override = s
		app.camera.global_transform = s["head"]
		await _settle(1.5)
		for i in 2:
			var side := "Left" if i == 0 else "Right"
			var grip: Transform3D = s["left"] if i == 0 else s["right"]
			var g := _hand_geom(side)
			var flat: Transform3D = s["left_flat"] if i == 0 else s["right_flat"]
			var want_n: Vector3 = -flat.basis.y
			var want_f: Vector3 = -flat.basis.z
			var an := _angle_deg(g["n"], want_n)
			var af := _angle_deg(g["f"], want_f)
			_check("palm: %s %s palm faces the way the controller's does (within 20 deg)" % [pose, side], an <= 20.0, {"deg": snappedf(an, 0.1), "n_in_grip": _v(grip.basis.inverse() * g["n"]), "f_in_grip": _v(grip.basis.inverse() * g["f"])})
			_check("palm: %s %s fingers point the way the controller's do (within 20 deg)" % [pose, side], af <= 20.0, {"deg": snappedf(af, 0.1)})


func _hand_stills() -> void:
	var lb = app.local_body
	var s := Motion.sample("roll", 0.0, Vector3(-3.0, 1.7, 0.5), 0.0)
	s["curls"] = PackedFloat32Array([0.4, 0.5, 0.5, 0.5, 0.5, 0.4, 0.5, 0.5, 0.5, 0.5])
	lb.script_override = s
	app.camera.global_transform = s["head"]
	await _settle(1.5)
	var cam := Camera3D.new()
	add_child(cam)
	cam.fov = 35.0
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	for side in ["Left", "Right"]:
		var g := _hand_geom(side)
		var c: Vector3 = lb.body.bone_global(side + "MiddleProximal").origin
		cam.global_position = c + g["n"] * 0.32 + g["f"] * -0.05
		cam.look_at(c, g["f"])
		cam.current = true
		await _settle(0.4)
		await _snap_png("hand_" + side.to_lower())
	cam.queue_free()
	app.camera.current = true


func _region_diff(a: Image, b: Image, c: Vector2, r: float) -> int:
	var n := 0
	var x0 := maxi(0, int(c.x - r))
	var x1 := mini(a.get_width() - 1, int(c.x + r))
	var y0 := maxi(0, int(c.y - r))
	var y1 := mini(a.get_height() - 1, int(c.y + r))
	for y in range(y0, y1 + 1):
		for x in range(x0, x1 + 1):
			var p := a.get_pixel(x, y)
			var q := b.get_pixel(x, y)
			if absf(p.r - q.r) + absf(p.g - q.g) + absf(p.b - q.b) > 0.12:
				n += 1
	return n


func _headhide() -> void:
	var lb = app.local_body
	var b = lb.body
	var s := Motion.sample("pose", 0.0, Vector3(-3.0, 1.7, 0.5), 0.0)
	lb.script_override = s
	app.camera.global_transform = s["head"]
	await _settle(1.5)
	var cam := Camera3D.new()
	add_child(cam)
	var h: Vector3 = b.bone_global("Head").origin + Vector3(0, 0.1, 0)
	var fwd := -(s["head"] as Transform3D).basis.z
	cam.global_position = h + fwd * 0.8
	cam.look_at(h, Vector3.UP)
	cam.current = true
	var fp_mask := 0xFFFFF & ~Body.LOCAL_THIRD # what the owner's own camera draws
	var tp_mask := 0xFFFFF & ~Body.LOCAL_FIRST # what a mirror or a second camera draws
	cam.cull_mask = fp_mask
	await _settle(0.4)
	await RenderingServer.frame_post_draw
	var fp := get_viewport().get_texture().get_image()
	cam.cull_mask = tp_mask
	await _settle(0.3)
	await RenderingServer.frame_post_draw
	var tp := get_viewport().get_texture().get_image()
	b.visible = false
	cam.cull_mask = fp_mask
	await _settle(0.3)
	await RenderingServer.frame_post_draw
	var none := get_viewport().get_texture().get_image()
	b.visible = true
	fp.save_png(dir.path_join("head_firstperson.png"))
	tp.save_png(dir.path_join("head_secondcamera.png"))
	none.save_png(dir.path_join("head_nobody.png"))
	var c := cam.unproject_position(h)
	var edge := cam.unproject_position(h + cam.global_transform.basis.x * 0.12)
	var r := maxf(8.0, c.distance_to(edge))
	var d_fp := _region_diff(fp, none, c, r)
	var d_tp := _region_diff(tp, none, c, r)
	var area := int((2 * r) * (2 * r))
	_check("first person: the head is not drawn (head region equals the empty scene)", d_fp < area * 0.02, {"diff_px": d_fp, "area": area})
	_check("second camera: the head is drawn", d_tp > area * 0.15, {"diff_px": d_tp, "area": area})
	cam.queue_free()
	app.camera.current = true


func _finish() -> void:
	var fails := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(dir.path_join("%s.report.json" % mode), FileAccess.WRITE)
	f.store_string(JSON.stringify({"checks": checks, "failures": fails, "fault": OS.get_environment("PRIM_FAULT")}, "  "))
	f.close()
	print("avatar-test[%s]: done, failures=%d" % [mode, fails])
	get_tree().quit(1 if fails else 0)


# ---- M2/M3 probe ------------------------------------------------------------------------------

var _stat_t := 0.0


func _stat_loop() -> void:
	_jl(dir.path_join("probe.jsonl"), {"ev": "ready"})
	while true:
		await get_tree().process_frame
		var text := FileAccess.get_file_as_string(dir.path_join("cmd.txt"))
		var lines := text.split("\n")
		if _off < lines.size() - 1 and not _busy:
			var line := lines[_off]
			_off += 1
			_busy = true
			await _do(line.strip_edges())
			_busy = false
		_stat_t -= get_process_delta_time()
		if _stat_t <= 0.0:
			_stat_t = 0.5
			_stats()


func _stats() -> void:
	var m = app.avatars
	var lb = app.local_body
	var av := {}
	for k in m.avatars:
		var a = m.avatars[k]
		av[k] = {"src": a.shown_source(), "body_rx": a.body_rx, "visible": a.visible, "seq": a.seq_newest}
	_jl(dir.path_join("probe.jsonl"), {"ev": "stat", "drawing": m.drawing, "body_rx": m.body_rx, "body_bad": m.body_bad, "body_old": m.body_old,
		"body_off": m.body_off, "body_unknown": m.body_unknown, "body_lost_sim": m.body_lost_sim, "received_pose": m.received,
		"sent": lb.sent, "sent_to": lb.sent_to, "peer_drawing": m.peer_drawing, "flag_sent": m._flag_sent, "me": str(m.me_fn.call()).left(8), "daemon": m.client.is_daemon_connected(), "flag_attempts": m.flag_attempts, "avatars": av, "drive": lb.drive_name})


func _do(line: String) -> void:
	var w := line.split(" ", false)
	if w.is_empty():
		return
	match w[0]:
		"drive":
			app.local_body.start_drive(w[1])
			_jl(dir.path_join("probe.jsonl"), {"ev": "drive", "name": w[1]})
		"stop":
			app.local_body.stop_drive()
			_jl(dir.path_join("probe.jsonl"), {"ev": "stop"})
		"rejectflags":
			app.avatars.flag_reject = w[1] == "1"
		"drawing":
			app.avatars.set_drawing(w[1] == "1")
			_jl(dir.path_join("probe.jsonl"), {"ev": "drawing", "on": w[1] == "1"})
		"shot":
			await _snap_png(w[1])
			_jl(dir.path_join("probe.jsonl"), {"ev": "shot", "name": w[1]})
		"loss":
			app.avatars.loss = float(w[1])
			_jl(dir.path_join("probe.jsonl"), {"ev": "loss", "p": app.avatars.loss})
		"stopsend":
			app.local_body.send_enabled = false
			_jl(dir.path_join("probe.jsonl"), {"ev": "stopsend"})
		"startsend":
			app.local_body.send_enabled = true
			_jl(dir.path_join("probe.jsonl"), {"ev": "startsend"})
		"view":
			app.camera.position = Vector3(float(w[1]), float(w[2]), float(w[3]))
			app.mover.yaw = deg_to_rad(float(w[4]))
			app.mover.camera.basis = Basis.from_euler(Vector3(0.0, app.mover.yaw, 0.0))
		"viewbody":
			# stand 2.2 m in front of the first remote avatar, looking at it
			for k in app.avatars.avatars:
				var h: Transform3D = app.avatars.avatars[k].head.global_transform
				var fwd := -h.basis.z
				fwd.y = 0.0
				fwd = fwd.normalized()
				app.camera.position = Vector3(h.origin.x, 1.5, h.origin.z) + fwd * 2.2
				app.mover.yaw = Basis.looking_at(-fwd, Vector3.UP).get_euler().y
				app.mover.camera.basis = Basis.from_euler(Vector3(0.0, app.mover.yaw, 0.0))
				break
		"localbody":
			app.local_body.body.visible = w[1] == "1"
		"seqjump":
			app.local_body.jump_seq(int(w[1]))
		"place":
			app.camera.position = Vector3(float(w[1]), float(w[2]), float(w[3]))
		"chase":
			app.local_body.toggle_chase()
		"quit":
			_jl(dir.path_join("probe.jsonl"), {"ev": "quit"})
			get_tree().quit()


# ---- greybox stills ------------------------------------------------------------------------------

var _second # Body: the second Alicia in the stills, driven every frame by _process
var _second_s := {}


func _process(_dt: float) -> void:
	if _second != null and not _second_s.is_empty():
		_second.drive(_second_s["head"], _second_s["left"], _second_s["right"], 3, _second_s["curls"])


## A 1280x720 test pattern, the film's stand-in: colour bars, a grey ramp, a white block (full white
## is what the room has to stay below), a frame and a centre cross.
func _pattern() -> ImageTexture:
	var img := Image.create(1280, 720, false, Image.FORMAT_RGB8)
	img.fill(Color(0.10, 0.10, 0.10))
	var bars := [Color(0.75, 0.75, 0.75), Color(0.75, 0.75, 0.0), Color(0.0, 0.75, 0.75), Color(0.0, 0.75, 0.0),
		Color(0.75, 0.0, 0.75), Color(0.75, 0.0, 0.0), Color(0.0, 0.0, 0.75)]
	for i in bars.size():
		img.fill_rect(Rect2i(i * 1280 / 7, 40, 1280 / 7 + 1, 430), bars[i])
	for x in range(1280):
		var v := float(x) / 1279.0
		img.fill_rect(Rect2i(x, 480, 1, 130), Color(v, v, v))
	img.fill_rect(Rect2i(1040, 620, 200, 80), Color.WHITE)
	for r in [Rect2i(0, 0, 1280, 8), Rect2i(0, 712, 1280, 8), Rect2i(0, 0, 8, 720), Rect2i(1272, 0, 8, 720)]:
		img.fill_rect(r, Color.WHITE)
	img.fill_rect(Rect2i(0, 358, 1280, 4), Color(0.95, 0.95, 0.95))
	img.fill_rect(Rect2i(638, 0, 4, 720), Color(0.95, 0.95, 0.95))
	return ImageTexture.create_from_image(img)


func _luma(c: Color) -> float:
	return 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b


func _rect_of(cam: Camera3D, corners: Array) -> Rect2:
	var lo := Vector2(1e9, 1e9)
	var hi := Vector2(-1e9, -1e9)
	for p in corners:
		var q: Vector2 = cam.unproject_position(p)
		lo = lo.min(q)
		hi = hi.max(q)
	return Rect2(lo, hi - lo)


func _greybox() -> void:
	var ready: bool = await _wait(func(): return app.local_body != null and app.local_body.body != null and app.local_body._fitted and app.view != null and app.view.placement.get("screen") != null, 60.0)
	_check("local Alicia loaded and the world placed", ready)
	if not ready:
		_finish()
		return
	var old := OS.get_environment("PRIM_STILLS_OLD") != ""
	var view = app.view
	var scr: Dictionary = view.placement.screen
	var screen_node := get_tree().get_first_node_in_group("prim_screen") as MeshInstance3D
	var mat := StandardMaterial3D.new()
	mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	mat.albedo_texture = _pattern()
	screen_node.material_override = mat
	var sp: Transform3D = view.spawn_transform()
	var eye := 1.7
	var cam := Camera3D.new()
	cam.name = "StillsCamera"
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	add_child(cam)
	var report := {"old": old, "screen": {"pos": _v(scr.pos), "size": [scr.size.x, scr.size.y]}, "spawn": _v(sp.origin), "views": {}}
	var names := []
	for c in app.view.get_children():
		names.append(str(c.name))
	report["roomview_children"] = names
	# ---- 1. the desktop view from the spawn point (the camera the client starts with) ------------------
	var spawn_xf := sp * Transform3D(Basis.IDENTITY, Vector3(0, eye, 0))
	if old:
		spawn_xf = Transform3D(Basis.IDENTITY, Vector3(0, 1.7, 3.5)).looking_at(Vector3(0, 1.1, -1.0), Vector3.UP)
		spawn_xf.origin = Vector3(0, 1.7, 3.5)
	app.camera.global_transform = spawn_xf
	app.mover.setup(app.camera)
	await _settle(1.0)
	await _snap_png("spawn")
	var img := get_viewport().get_texture().get_image()
	report["views"]["spawn"] = _measure_view(img, app.camera, scr, old)
	# ---- 2. the back corner ----------------------------------------------------------------------------
	var corner := Vector3(3.5, 1.7, 5.5) # the back corner of the new room; the old room had no corner this close
	cam.global_position = corner
	cam.look_at(Vector3(0, 1.4 if not old else 1.1, scr.pos.z + 1.0), Vector3.UP)
	cam.current = true
	await _settle(0.6)
	await _snap_png("corner")
	img = get_viewport().get_texture().get_image()
	report["views"]["corner"] = _measure_view(img, cam, scr, old)
	if old:
		cam.queue_free()
		_check("old-world stills taken", true)
		_write_report(report)
		_finish()
		return
	# ---- 3. straight down ----------------------------------------------------------------------------
	cam.fov = 55.0
	cam.global_position = Vector3(0, 12.0, 0.01)
	cam.look_at(Vector3(0, 0, 0), Vector3.FORWARD)
	cam.current = true
	await _settle(0.6)
	await _snap_png("topdown")
	img = get_viewport().get_texture().get_image()
	report["views"]["topdown"] = _measure_view(img, cam, scr, old)
	# ---- 4. a 1 m box on the floor: the grid's spacing against a known object --------------------------
	var ref := MeshInstance3D.new()
	ref.name = "ReferenceBox"
	var bm := BoxMesh.new()
	bm.size = Vector3(1, 1, 1)
	ref.mesh = bm
	var rm := StandardMaterial3D.new()
	rm.albedo_color = Color(0.9, 0.3, 0.2)
	ref.material_override = rm
	ref.position = Vector3(-2.0, 0.5, 1.0)
	add_child(ref)
	cam.fov = 40.0
	cam.global_position = Vector3(-2.0, 9.0, 1.0)
	cam.look_at(Vector3(-2.0, 0.0, 1.0), Vector3.FORWARD)
	await _settle(0.6)
	await _snap_png("refbox")
	# the box's top face (1 m wide) and the floor line spacing are compared offline, on this still
	var p0 := cam.unproject_position(Vector3(-2.5, 1.0, 1.0))
	var p1 := cam.unproject_position(Vector3(-1.5, 1.0, 1.0))
	var f0 := cam.unproject_position(Vector3(-3.0, 0.0, 3.0))
	var f1 := cam.unproject_position(Vector3(-2.0, 0.0, 3.0))
	report["refbox"] = {"top_edge_px_per_m": snappedf(p0.distance_to(p1), 0.01), "floor_px_per_m": snappedf(f0.distance_to(f1), 0.01),
		"camera_height": 9.0, "box_top_height": 1.0}
	ref.queue_free()
	# ---- 5. two Alicias ------------------------------------------------------------------------------
	var lb = app.local_body
	var s1 := Motion.sample("pose", 0.0, Vector3(-0.9, 1.7, 0.8), deg_to_rad(8.0))
	lb.script_override = s1
	app.camera.global_transform = s1["head"]
	var b2 := Body.new()
	b2.name = "StillsSecondBody"
	if b2.setup(false, 1.6):
		add_child(b2)
		_second = b2
		_second_s = Motion.sample("pose", 0.0, Vector3(0.7, 1.6, 0.4), deg_to_rad(-12.0))
	await _settle(1.8)
	cam.global_position = Vector3(1.9, 1.75, 3.6)
	cam.look_at(Vector3(-0.1, 1.45, -0.6), Vector3.UP)
	cam.current = true
	await _settle(0.6)
	await _snap_png("avatars")
	img = get_viewport().get_texture().get_image()
	report["views"]["avatars"] = _measure_view(img, cam, scr, old)
	_check("second Alicia loaded", _second != null)
	_write_report(report)
	_finish()


## Screen mean luma against the room: the brightest 1% of non-screen pixels and their mean.
func _measure_view(img: Image, cam: Camera3D, scr: Dictionary, old: bool) -> Dictionary:
	var half: Vector2 = scr.size / 2.0
	var c: Vector3 = scr.pos
	var corners := [c + Vector3(-half.x, -half.y, 0), c + Vector3(half.x, -half.y, 0), c + Vector3(half.x, half.y, 0), c + Vector3(-half.x, half.y, 0)]
	var behind := cam.is_position_behind(c)
	var r := _rect_of(cam, corners)
	var out := {"screen_rect": [snappedf(r.position.x, 0.1), snappedf(r.position.y, 0.1), snappedf(r.size.x, 0.1), snappedf(r.size.y, 0.1)], "screen_in_front": not behind}
	var w := img.get_width()
	var h := img.get_height()
	var rr := Rect2i(Vector2i(r.position), Vector2i(r.size)).grow(2)
	var room: Array = []
	var sum_room := 0.0
	var sum_scr := 0.0
	var n_scr := 0
	var n := 0
	for y in range(0, h, 3):
		for x in range(0, w, 3):
			var l := _luma(img.get_pixel(x, y))
			if rr.has_point(Vector2i(x, y)):
				if not behind and r.grow(-6).has_point(Vector2(x, y)):
					sum_scr += l
					n_scr += 1
				continue
			room.append(l)
			sum_room += l
			n += 1
	room.sort()
	if n > 0:
		out["room_mean_luma"] = snappedf(sum_room / n, 0.001)
		out["room_p99_luma"] = snappedf(room[int(n * 0.99)], 0.001)
		out["room_max_luma"] = snappedf(room[n - 1], 0.001)
	if n_scr > 0:
		out["screen_mean_luma"] = snappedf(sum_scr / n_scr, 0.001)
	return out


func _write_report(report: Dictionary) -> void:
	var f := FileAccess.open(dir.path_join("greybox.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify(report, "  "))
	f.close()
