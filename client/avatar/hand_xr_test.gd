extends SceneTree
## The hand-data view in a real OpenXR session (tools/test-hand-xr.py runs it under xrprobe-run: a private Monado with the
## remote driver, whose controllers report simulated hand joints, and a private headless Weston). Debug builds only.
##
##   godot --path client -s res://avatar/hand_xr_test.gd -- --hand-xr-dir DIR      (needs the hand tracking extension on:
##                                                                                  the runner writes override.cfg)
##
## The rig main.gd builds in VR (an XROrigin3D, an XRCamera3D, the two controllers), the real LocalBody and FitDebug, a
## floor, a light and a sky. After the boot self-check it waits for the runtime's hand joints, then saves a full-resolution
## crop of both eye buffers (addons/xrprobe/eye_crop.gd: the image the headset gets) with the view off, then on, then on
## with the right thumb on the A button (the scenario touches it). DIR/hand-xr.json: what the hand trackers reported
## (source, valid joints), the view's labels, and per eye the fraction of pixels the view changed and how many of them are
## the joint dots' white and the axes' red/green/blue. The runner judges.

const LocalBody := preload("res://avatar/local_body.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const FitDebug := preload("res://avatar/fit_debug.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const EyeCrop := preload("res://addons/xrprobe/eye_crop.gd")

class Rig extends Node3D:
	var camera: Camera3D
	var xr_active := true
	var hand_nodes := {}
	var xr_origin: XROrigin3D

const RECT := Rect2(0.2, 0.3, 0.6, 0.6)
var args := {}
var rig: Rig
var lb
var fit
var probe: XRProbe
var crop
var dir := ""
var out := {"captures": {}}


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _frames(n: int) -> void:
	for _i in n:
		await process_frame


func _run() -> void:
	if not TestHook.native_debug():
		print("hand-xr: not a debug build; refusing")
		quit(2)
		return
	dir = str(args.get("hand-xr-dir", ""))
	DirAccess.make_dir_recursive_absolute(dir)
	var xr := XRServer.find_interface("OpenXR")
	out["openxr"] = xr != null and xr.is_initialized()
	out["hand_tracking_setting"] = ProjectSettings.get_setting("xr/openxr/extensions/hand_tracking", false)
	if not out["openxr"]:
		_finish("OpenXR did not start")
		return
	root.use_xr = true
	var skip := OS.get_environment("HANDXR_SKIP") # debugging the harness: "body" (no LocalBody/FitDebug), "crop"
	_scene(skip.contains("body"))
	probe = XRProbe.new()
	root.add_child(probe)
	if not skip.contains("attach"):
		probe.attach(rig.camera)
	if not skip.contains("crop"):
		crop = EyeCrop.new()
		var fx: Array[CompositorEffect] = rig.camera.compositor.compositor_effects
		fx.append(crop)
		rig.camera.compositor.compositor_effects = fx
	print("hand-xr: rig built, skip=[%s]" % skip)
	if skip.contains("attach"):
		for _i in 120:
			await process_frame
		print("hand-xr: 120 frames without the eye probe")
	out["boot"] = await probe.boot_check() if not skip.contains("attach") else false
	print("hand-xr: boot check done")
	if skip != "":
		_finish("skip " + skip)
		return
	# the runtime's hand joints (Monado's remote driver simulates them from the controllers' curls)
	var t0 := Time.get_ticks_msec()
	while Time.get_ticks_msec() - t0 < 15000 and not (_have("left") and _have("right")):
		await process_frame
	await _frames(30)
	out["trackers"] = {"left": _tracker_info("left"), "right": _tracker_info("right")}
	await _capture("off")
	fit.set_hand_view(true)
	await _frames(20)
	await _capture("on")
	# the scenario puts the right thumb on A after it sees the view on (state probe) ...
	probe.probe("hand_view_on", func(): return fit.hand_view.on)
	probe.probe("right_a_touch", func(): return (rig.hand_nodes["right"] as XRController3D).is_button_pressed("ax_touch"))
	var t1 := Time.get_ticks_msec()
	while Time.get_ticks_msec() - t1 < 15000 and not (rig.hand_nodes["right"] as XRController3D).is_button_pressed("ax_touch"):
		await process_frame
	await _frames(30)
	out["right_a_touch"] = (rig.hand_nodes["right"] as XRController3D).is_button_pressed("ax_touch")
	await _capture("touch")
	out["labels"] = {"left": fit.hand_view.label_text("left"), "right": fit.hand_view.label_text("right")}
	out["log"] = fit.hand_view.log_lines.duplicate()
	out["curls"] = Array(lb.body.finger_mod.curls) if lb.body != null else []
	_finish("")


func _have(side: String) -> bool:
	var t := XRServer.get_tracker(StringName("/user/hand_tracker/" + side)) as XRHandTracker
	return t != null and t.has_tracking_data


func _tracker_info(side: String) -> Dictionary:
	var t := XRServer.get_tracker(StringName("/user/hand_tracker/" + side)) as XRHandTracker
	if t == null:
		return {"present": false}
	var n := 0
	for j in XRHandTracker.HAND_JOINT_MAX:
		if int(t.get_hand_joint_flags(j)) & XRHandTracker.HAND_JOINT_FLAG_POSITION_VALID != 0:
			n += 1
	var w := t.get_hand_joint_transform(XRHandTracker.HAND_JOINT_WRIST)
	return {"present": true, "data": t.has_tracking_data, "source": int(t.hand_tracking_source), "valid": n,
		"wrist": [w.origin.x, w.origin.y, w.origin.z]}


func _scene(no_body := false) -> void:
	var env := WorldEnvironment.new()
	var e := Environment.new()
	e.background_mode = Environment.BG_SKY
	var sky := Sky.new()
	sky.sky_material = ProceduralSkyMaterial.new()
	e.sky = sky
	e.ambient_light_source = Environment.AMBIENT_SOURCE_SKY
	env.environment = e
	root.add_child(env)
	var sun := DirectionalLight3D.new()
	sun.rotation = Vector3(deg_to_rad(-50), deg_to_rad(30), 0)
	root.add_child(sun)
	var floor_body := StaticBody3D.new()
	floor_body.collision_layer = 2
	var shape := CollisionShape3D.new()
	var box := BoxShape3D.new()
	box.size = Vector3(40, 0.2, 40)
	shape.shape = box
	shape.position = Vector3(0, -0.1, 0)
	floor_body.add_child(shape)
	var fm := MeshInstance3D.new()
	var pm := PlaneMesh.new()
	pm.size = Vector2(40, 40)
	fm.mesh = pm
	floor_body.add_child(fm)
	root.add_child(floor_body)
	rig = Rig.new()
	rig.name = "Rig"
	root.add_child(rig)
	var origin := XROrigin3D.new()
	rig.add_child(origin)
	rig.xr_origin = origin
	var cam := XRCamera3D.new()
	cam.cull_mask = 0xFFFFF & ~(1 << 18) # as main.gd's player camera: not the third-person body
	cam.position = Vector3(0, 1.6, 0)
	origin.add_child(cam)
	cam.current = true
	cam.compositor = Compositor.new()
	rig.camera = cam
	for hand in ["left_hand", "right_hand"]:
		var c := XRController3D.new()
		c.tracker = hand
		origin.add_child(c)
		rig.hand_nodes[hand.trim_suffix("_hand")] = c
	if no_body:
		return
	LocalAvatar.reset()
	lb = LocalBody.new()
	root.add_child(lb)
	lb.setup(rig, null, null, func(): return false)
	fit = FitDebug.new()
	root.add_child(fit)
	fit.override_path = ProjectSettings.globalize_path("user://hand-xr-override.cfg")
	fit.wrist_path = ProjectSettings.globalize_path("user://hand-xr-wrist.json")
	fit.setup(rig, lb)


func _save(arr: PackedFloat32Array, w: int, h: int, path: String) -> Image:
	var img := Image.create_from_data(w, h, false, Image.FORMAT_RGBAF, arr.to_byte_array())
	img.convert(Image.FORMAT_RGBA8)
	img.save_png(path)
	return img


func _capture(tag: String) -> void:
	crop.request(RECT, tag)
	var cap := {}
	for _n in 90:
		await process_frame
		cap = crop.take()
		if not cap.is_empty():
			break
	if cap.is_empty():
		out["captures"][tag] = {"error": "no capture"}
		return
	var files := []
	for e in cap.eyes.size():
		var f := "%s-%s.png" % [tag, ["L", "R"][e]]
		_save(cap.eyes[e], cap.dim.x, cap.dim.y, dir.path_join(f))
		files.append(f)
	var h := XRServer.get_hmd_transform()
	out["captures"][tag] = {"files": files, "buf": [cap.size.x, cap.size.y], "dim": [cap.dim.x, cap.dim.y], "frame": cap.frame,
		"error": cap.error, "head": [h.origin.x, h.origin.y, h.origin.z], "hand_view": fit.hand_view.on}


func _finish(err: String) -> void:
	out["error"] = err
	var f := FileAccess.open(dir.path_join("hand-xr.json"), FileAccess.WRITE)
	if f != null:
		f.store_string(JSON.stringify(out, "  "))
		f.close()
	print("hand-xr: done %s" % err)
	if probe != null:
		probe.event("end", {"failures": probe.failures + 0})
	quit(0 if err == "" else 1)
