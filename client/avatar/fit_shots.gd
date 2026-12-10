extends Node
## `--avatar-test fit --test-dir DIR` (tools/test-fit-shots.py): rendered pictures of the Fit tools in the real desktop client,
## and the one check only pixels can make: the mirror is flipped left to right.
##
## The desktop has no controllers, so this puts the pieces the headset has on the desktop rig: two XRControllerTrackers
## scripted through the XRServer, the XRController3D hand nodes main.gd makes only in VR, and the FitDebug tools set up
## again on top of them. The head stays the desktop camera; the hands are scripted relative to it every frame, so the
## avatar's right hand is raised and the left hangs. The scripted aim pose is pitched 40 degrees from the grip, as in
## fit_test.gd, so the source switch moves the avatar's hands by something a person can see.
##
## Pictures (DIR/*.png, 1280x720): the Fit page, the mirror, and a close-up of the right wrist with the pose triads under
## each wrist source. Checks (DIR/fit.report.json): a magenta ball on the avatar's right hand bone and a yellow one on its
## left foot (third-person layer only, so the player's own camera never sees them) must show up in the quad's picture on
## the right of its centre and below the cyan one on the head; the mirror's own texture must hold the same balls the
## other way round. PRIM_FAULT=fit-no-flip makes the mirror not flip: the right-of-centre check must then fail.

const Body := preload("res://avatar/body.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const Loader := preload("res://avatar/alicia_loader.gd")

var app
var dir := ""
var checks: Array = []
var trackers := {}
var scripted := {} # side -> {pose -> Transform3D relative to the head, yaw only}
var d_aim := Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-40.0)), Vector3(0.0, 0.01, -0.05))
var d_palm := Transform3D(Basis(Vector3.RIGHT, deg_to_rad(10.0)), Vector3(0.0, 0.02, 0.03))
var markers := {}
var _live := false


func run(main, d: String) -> void:
	app = main
	dir = d
	name = "FitShots"
	process_priority = -1000
	_go.call_deferred()


func _check(n: String, ok: bool, detail := {}) -> bool:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("fit-shots: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail)])
	return ok


func _wait(pred: Callable, secs: float) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return pred.call()


func _frames(n: int) -> void:
	for _i in n:
		await get_tree().process_frame


func _yaw_basis() -> Basis:
	var f: Vector3 = -app.camera.global_transform.basis.z
	f.y = 0.0
	f = f.normalized() if f.length_squared() > 0.01 else Vector3.FORWARD
	return Basis.looking_at(f, Vector3.UP)


## What the runtime does each frame, for the scripted pose: every pose of both controllers, in the origin's own frame.
func _process(_dt: float) -> void:
	if not _live:
		return
	var head: Vector3 = app.camera.global_transform.origin
	var frame := Transform3D(_yaw_basis(), head)
	var to_origin: Transform3D = app.xr_origin.global_transform.affine_inverse()
	for side in trackers:
		for p in scripted[side]:
			trackers[side].set_pose(StringName(p), to_origin * (frame * (scripted[side][p] as Transform3D)), Vector3.ZERO, Vector3.ZERO, XRPose.XR_TRACKING_CONFIDENCE_HIGH)
	var b = app.local_body.body
	if b != null and b.skeleton != null and b.ready_pose:
		(markers["hand"] as Node3D).global_position = b.bone_global("RightHand").origin
		(markers["foot"] as Node3D).global_position = b.bone_global("LeftFoot").origin
		(markers["head"] as Node3D).global_position = b.bone_global("Head").origin + Vector3(0, 0.3 * (app.fit.mirror_avatar_scale() if app.fit != null else 1.0), 0) # above the head, in the mirror quad (which follows the avatar's size)


func _script_hand(side: String, grip: Transform3D) -> void:
	scripted[side] = {"grip": grip, "aim": grip * d_aim, "palm": grip * d_palm, "default": grip * d_aim}


func _tracker(side: String) -> void:
	var t := XRControllerTracker.new()
	t.profile = "/interaction_profiles/oculus/touch_controller" # a bound controller: the offset controls are editable
	t.name = &"%s_hand" % side
	t.hand = XRPositionalTracker.TRACKER_HAND_LEFT if side == "left" else XRPositionalTracker.TRACKER_HAND_RIGHT
	XRServer.add_tracker(t)
	trackers[side] = t
	var c := XRController3D.new()
	c.tracker = t.name
	app.xr_origin.add_child(c)
	app.hand_nodes[side] = c


func _marker(key: String, color: Color, radius: float) -> void:
	var m := MeshInstance3D.new()
	var s := SphereMesh.new()
	s.radius = radius
	s.height = radius * 2.0
	m.mesh = s
	var mat := StandardMaterial3D.new()
	mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	mat.albedo_color = color
	m.material_override = mat
	m.layers = Body.LOCAL_THIRD # the mirror's camera sees it; the player's own does not
	m.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	app.add_child(m)
	markers[key] = m


func _shot(n: String) -> Image:
	await RenderingServer.frame_post_draw
	var img: Image = get_viewport().get_texture().get_image()
	img.save_png(dir.path_join(n + ".png"))
	return img


func _click(id: String) -> void:
	var vp = app.menu.voice_panel
	vp._do(vp.menu.activate(id))
	await _frames(4)


func _near(c: Color, want: Color, tol: float) -> bool:
	return absf(c.r - want.r) < tol and absf(c.g - want.g) < tol and absf(c.b - want.b) < tol


## The centroid and count of pixels near a colour, in a rectangle of the image.
func _blob(img: Image, want: Color, rect: Rect2i, tol := 0.28) -> Dictionary:
	var n := 0
	var sx := 0.0
	var sy := 0.0
	var r := rect.intersection(Rect2i(Vector2i.ZERO, img.get_size()))
	for y in range(r.position.y, r.end.y):
		for x in range(r.position.x, r.end.x):
			if _near(img.get_pixel(x, y), want, tol):
				n += 1
				sx += x
				sy += y
	return {"n": n, "x": sx / maxf(n, 1.0), "y": sy / maxf(n, 1.0)}


const MAGENTA := Color(1, 0, 1)
const YELLOW := Color(1, 1, 0)
const CYAN := Color(0, 1, 1)


func _closeup(source: String, n: String) -> void:
	app.fit.set_source(source)
	await _frames(40)
	var b = app.local_body.body
	var hand: Vector3 = b.bone_global("RightHand").origin
	for m in markers.values():
		m.visible = false
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF
	cam.near = 0.02
	cam.fov = 34.0
	app.add_child(cam)
	cam.global_position = hand + _yaw_basis() * Vector3(0.46, 0.16, -0.10) # from the player's right, along the forearm's side
	cam.look_at(hand + Vector3(0, 0.02, 0), Vector3.UP)
	cam.current = true
	await _frames(3)
	await _shot(n)
	app.camera.current = true
	cam.queue_free()
	for m in markers.values():
		m.visible = true
	await _frames(2)


func _go() -> void:
	if OS.get_environment("PRIM_AVATAR") != "":
		print("fit-shots: PRIM_AVATAR is set; refusing to run with anything but the bundled avatar")
		get_tree().quit(2)
		return
	# The scenario sets and resets offsets and sources: it runs only against a scratch wrist-settings file, never the real one.
	var scratch := TestHook.get_hook("PRIM_FIT_WRIST_PATH")
	if scratch == "":
		print("fit-shots: PRIM_FIT_WRIST_PATH is not set (or this is not a debug build); refusing to touch the real Fit settings")
		get_tree().quit(2)
		return
	var ready: bool = await _wait(func(): return app.local_body != null and app.local_body.body != null and app.local_body._fitted and app.fit != null, 90.0)
	if not _check("the local body is wearing the avatar and fitted", ready):
		_finish()
		return
	if app.fit.wrist.path != scratch:
		print("fit-shots: the Fit settings are not at the scratch path; refusing")
		get_tree().quit(2)
		return
	_tracker("left")
	_tracker("right")
	# The right hand held up beside the head height, the left hanging, both pitched as a hand holds a controller.
	_script_hand("right", Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), Vector3(0.32, -0.08, -0.42)))
	_script_hand("left", Transform3D(Basis(Vector3.RIGHT, deg_to_rad(-20.0)), Vector3(-0.28, -0.55, -0.30)))
	_marker("hand", MAGENTA, 0.045)
	_marker("foot", YELLOW, 0.06)
	_marker("head", CYAN, 0.06)
	_live = true
	await _frames(90)
	app.menu.set_open(false)
	var report := {"fault": OS.get_environment("PRIM_FAULT"), "window": get_window().size}

	# (a) the Fit page, as it opens: nothing on, today's wrist source, numbers for both hands
	app.menu.set_open(true)
	await _frames(4)
	await _click("tab.fit")
	await _frames(30)
	await _shot("a_fit_page_height")
	report["page_height"] = app.fit.info()
	# the height page's controls through the panel: the toggle and a typed height (scratch settings), then the numbers it shows
	await _click("fit.armfit")
	_check("the Arm fit toggle on the Fit page turns it off (it is on by default)", not app.fit.wrist.arm_fit, {})
	await _click("fit.armfit")
	app.fit.set_height_cm(172.0)
	await _frames(20)
	_check("a typed height lands on the Fit page and in the settings", app.fit.info()["height_cm"] == 172.0 and app.fit.info()["height_set"], app.fit.info())
	await _shot("a1_fit_page_height_172")
	# the owner's property: dragging the height slider never moves the world or the menu; one press of Apply rescales once
	await _shot("r3e_fit_page_height")
	var vp_h = app.menu.voice_panel
	var rc0: int = app.local_body.scale_recalcs
	var h0: float = app.fit.info()["height_cm"]
	var apply_off: bool = not vp_h.menu.activate("fit.apply").contains("fit_height") # nothing pending: a press asks for nothing
	for v in [175.0, 181.0, 190.0, 185.0]:
		vp_h.set_slider("fit.height", v)
		await _frames(3)
	var held: bool = app.fit.info()["height_cm"] == h0 and app.local_body.scale_recalcs == rc0
	_check("dragging the eye height slider changes nothing in the world (height %.0f cm kept, no rescale)" % h0, held and apply_off, {"h": app.fit.info()["height_cm"], "recalcs": app.local_body.scale_recalcs, "was": rc0})
	await _shot("r3e_fit_page_pending")
	await _click("fit.apply")
	await _frames(20)
	_check("one press of Apply sets the height once (185 cm) and the world is rescaled once", app.fit.info()["height_cm"] == 185.0 and app.local_body.scale_recalcs == rc0 + 1, {"h": app.fit.info()["height_cm"], "recalcs": app.local_body.scale_recalcs, "was": rc0})
	await _shot("r3e_fit_page_applied")
	app.fit.set_height_cm(172.0)
	await _frames(20)
	await _click("pager.next") # the tools are on the page's second page
	await _frames(20)
	await _shot("a_fit_page_tools")
	report["page_default"] = app.fit.report()

	# (a2) an ordinary mono camera with no override: the same picture on a stock engine and on the patched one
	report["off_identity"] = await _off_identity()

	# (b) the mirror, switched on from the page; then the page closed so the picture is the mirror's
	await _click("fit.mirror")
	if not ClassDB.class_has_method(&"Camera3D", &"set_override_projection"):
		# A stock engine (no patch 0008): the mirror hides itself and nothing crashes.
		await _frames(30)
		var shown: bool = app.fit.mirror_root != null and app.fit.mirror_root.quad != null and app.fit.mirror_root.quad.visible
		_check("stock engine: the mirror knows it cannot draw and hides its glass", app.fit.mirror_root != null and not app.fit.mirror_root.override_supported and not shown, {"supported": app.fit.mirror_root.override_supported if app.fit.mirror_root != null else null})
		_check("stock engine: no mirror viewport renders", app.fit.mirror_root.views.all(func(v): return v["vp"].render_target_update_mode == SubViewport.UPDATE_DISABLED), {})
		await _shot("b_stock_engine")
		_finish()
		return
	await _click("fit.overlay")
	await _click("fit.source.grip")
	await _frames(40)
	await _shot("a2_fit_page_all_on_grip")
	report["page_grip"] = app.fit.report()
	# the offset controls with something set: roll and a nudge on the left hand, then the page as it shows them
	app.fit.set_edit_side("left")
	app.fit.set_roll(20.0)
	app.fit.set_nudge("along", 1.5)
	await _frames(30)
	await _click("pager.next") # the offsets are on the page's third page
	await _frames(30)
	await _shot("a3_fit_page_offsets_set")
	report["page_offsets"] = app.fit.info()
	# a real slider through the panel: the press moves it and writes nothing, the release writes the settings file (scratch)
	var vp = app.menu.voice_panel
	DirAccess.remove_absolute(scratch)
	var ev := InputEventMouseButton.new()
	ev.button_index = MOUSE_BUTTON_LEFT
	ev.pressed = true
	ev.position = Vector2((vp._controls["fit.roll"].get_node("Bar") as Control).size.x * 0.85, 4.0)
	vp._bar_input(ev, "fit.roll")
	var on_press := FileAccess.file_exists(scratch)
	ev.pressed = false
	vp._bar_input(ev, "fit.roll")
	_check("a slider released on the Fit page writes the settings file at once (not on the press)", not on_press and FileAccess.file_exists(scratch), {"on_press": on_press})
	await _click("pager.prev")
	await _click("pager.prev")
	app.fit.reset_offsets()
	await _frames(10)
	app.menu.set_open(false)
	await _frames(30)
	# What the player sees looking at it: their own camera (same layers), tipped down 18 degrees so the whole 2 m quad is on screen.
	var look := Camera3D.new()
	look.cull_mask = app.camera.cull_mask
	look.fov = app.camera.fov
	app.add_child(look)
	look.global_transform = Transform3D(app.camera.global_transform.basis * Basis(Vector3.RIGHT, deg_to_rad(-18.0)), app.camera.global_transform.origin)
	look.current = true
	app.fit.mirror_root.source_camera = look # the mirror draws for the camera that looks at it
	await _frames(30)
	var img: Image = await _shot("b_mirror")
	var where := {}
	for k in app.fit._triads:
		var t: Node3D = app.fit._triads[k]
		where[k] = {"visible": t.visible, "screen": [look.unproject_position(t.global_position).x, look.unproject_position(t.global_position).y], "dist": look.global_position.distance_to(t.global_position)}
	report["triads_on_screen"] = where
	_judge_mirror(img, look, report)
	app.fit.set_overlay(false) # the same mirror with no triads: what it is without the overlay
	await _frames(30)
	await _shot("b2_mirror_no_triads")
	app.fit.set_overlay(true)
	look.queue_free()
	app.camera.current = true
	app.fit.mirror_root.source_camera = app.camera
	var tex: Image = app.fit.mirror_root.views[0]["vp"].get_texture().get_image()
	tex.save_png(dir.path_join("b_mirror_texture_raw.png"))
	_judge_texture(tex, report)
	# the mirror's own oracles (mirror_shots.gd): geometry, stereo, sky, brightness, edges, leak, off, override
	var ms = load("res://avatar/mirror_shots.gd").new()
	add_child(ms)
	report["mirror_oracles"] = await ms.run(self, OS.get_environment("PRIM_FAULT"))
	app.fit.set_mirror(false)

	# (c) and (d) the pose triads at the right wrist, under each wrist source, without the mirror in the way
	app.fit.set_mirror(false)
	await _closeup("default", "c_triads_todays")
	report["closeup_default"] = app.fit.report()
	await _closeup("grip", "d_triads_grip")
	report["closeup_grip"] = app.fit.report()
	await _closeup("palm", "d_triads_palm")
	report["closeup_palm"] = app.fit.report()
	await _closeup("aim", "d_triads_aim")
	report["closeup_aim"] = app.fit.report()
	app.fit.set_source("default")
	# a short and a tall avatar, on the desktop (world scale 1 there): each keeps its own size next to a 1.7 m person's marker
	await _size_shot(1.2, "e_short_avatar_1_2m", report)
	await _size_shot(1.9, "e_tall_avatar_1_9m", report)
	report["checks"] = checks
	var f := FileAccess.open(dir.path_join("fit.shots.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify(report, "  "))
	f.close()
	_finish()


## Wear Alicia scaled so her eye height is `eye` and photograph her from the front with a 1.7 m pole beside her.
func _size_shot(eye: float, n: String, report: Dictionary) -> void:
	var lb = app.local_body
	var nb := Body.new()
	var m := Loader.instantiate()
	var sk := Loader.find_skeleton(m)
	var f: float = eye / Body.alicia_ref() # relative to the bundled avatar, whatever is worn now
	for bi in sk.get_bone_count():
		var rest := sk.get_bone_rest(bi)
		sk.set_bone_rest(bi, Transform3D(rest.basis, rest.origin * f))
		sk.set_bone_pose_position(bi, rest.origin * f)
	if not nb.adopt_model(m, true, 1.6, true):
		_check("%s: the synthetic avatar was worn" % n, false)
		return
	lb.set_body(nb)
	await _frames(60)
	for m2 in markers.values():
		m2.visible = false
	var hips: Vector3 = nb.bone_global("Hips").origin
	var pos := Vector3(hips.x, 0.0, hips.z) # the avatar's spot on the floor
	var yaw := _yaw_basis()
	var pole := MeshInstance3D.new()
	var box := BoxMesh.new()
	box.size = Vector3(0.04, 1.7, 0.04)
	pole.mesh = box
	app.add_child(pole)
	pole.global_position = pos + yaw * Vector3(0.9, 0.85, -0.2)
	var cam := Camera3D.new()
	cam.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	cam.fov = 40.0
	app.add_child(cam)
	cam.global_position = pos + yaw * Vector3(0.45, 0.95, -4.2)
	cam.look_at(pos + yaw * Vector3(0.45, 0.85, 0.0), Vector3.UP)
	cam.current = true
	await _frames(4)
	await _shot(n)
	app.camera.current = true
	cam.queue_free()
	pole.queue_free()
	for m2 in markers.values():
		m2.visible = true
	var ae: float = lb.avatar_eye_height()
	_check("%s: the avatar wears its own size (eye height %.2f m, wanted %.2f)" % [n, ae, eye], absf(ae - eye) < 0.04, {"eye": ae})
	report[n] = {"eye": ae, "world_scale": lb.scale_k}


## The picture the player sees: the balls (third-person layer only) are in the quad's picture, the right hand's on the
## right of the quad's centre, the head's above the foot's.
## A fixed scene in its own viewport: a sky, an omni light, a shadowed directional light, volumetric fog and a few
## shapes, one ordinary mono camera whose override_projection is left alone (or set to the zero matrix, where the
## engine has the property). tools/test-fit-shots.py --compare-off checks the picture against the same run on an
## engine without patch 0008: it must be the same pixels.
func _off_identity() -> Dictionary:
	var vp := SubViewport.new()
	vp.size = Vector2i(320, 240)
	vp.msaa_3d = Viewport.MSAA_DISABLED
	vp.own_world_3d = true
	vp.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	add_child(vp)
	var cam := Camera3D.new()
	cam.fov = 70.0
	vp.add_child(cam)
	cam.current = true
	cam.transform = Transform3D(Basis.looking_at(Vector3(0.2, -0.25, -1.0).normalized(), Vector3.UP), Vector3(0, 1.5, 3.0))
	var env := Environment.new()
	env.background_mode = Environment.BG_SKY
	var sm := ProceduralSkyMaterial.new()
	var sky := Sky.new()
	sky.sky_material = sm
	env.sky = sky
	env.ambient_light_source = Environment.AMBIENT_SOURCE_SKY
	env.volumetric_fog_enabled = true
	env.volumetric_fog_density = 0.04
	cam.environment = env
	var mat := StandardMaterial3D.new()
	mat.albedo_color = Color(0.7, 0.55, 0.4)
	var floor_m := MeshInstance3D.new()
	var pl := PlaneMesh.new()
	pl.size = Vector2(12, 12)
	floor_m.mesh = pl
	floor_m.material_override = mat
	vp.add_child(floor_m)
	for k in 3:
		var b := MeshInstance3D.new()
		b.mesh = SphereMesh.new() if k != 1 else BoxMesh.new()
		b.material_override = mat
		b.position = Vector3(-1.2 + k * 1.2, 0.5, -0.5 - k * 0.7)
		vp.add_child(b)
	var sun := DirectionalLight3D.new()
	sun.shadow_enabled = true
	sun.rotation_degrees = Vector3(-50, 30, 0)
	vp.add_child(sun)
	var om := OmniLight3D.new()
	om.light_color = Color(1.0, 0.6, 0.3)
	om.omni_range = 4.0
	om.position = Vector3(0.4, 1.2, 0.2)
	vp.add_child(om)
	var has_prop := ClassDB.class_has_method(&"Camera3D", &"set_override_projection")
	if has_prop:
		cam.set("override_projection", Projection(Vector4(), Vector4(), Vector4(), Vector4())) # zero: off
	await _frames(12)
	await RenderingServer.frame_post_draw
	var img: Image = vp.get_texture().get_image()
	img.save_png(dir.path_join("m_off_mono.png"))
	var ctx := HashingContext.new()
	ctx.start(HashingContext.HASH_SHA256)
	ctx.update(img.get_data())
	var out := {"has_override_property": has_prop, "sha256": ctx.finish().hex_encode(), "size": [img.get_width(), img.get_height()]}
	var jf := FileAccess.open(dir.path_join("off_identity.json"), FileAccess.WRITE)
	jf.store_string(JSON.stringify(out))
	jf.close()
	vp.queue_free()
	await _frames(2)
	return out


func _judge_mirror(img: Image, cam: Camera3D, report: Dictionary) -> void:
	var quad: MeshInstance3D = app.fit.mirror_root.quad
	var c: Vector2 = cam.unproject_position(quad.global_position)
	# the quad's rectangle on screen, from its corners
	var tl: Vector2 = cam.unproject_position(quad.global_transform * Vector3(-0.6, 1.0, 0.0))
	var br: Vector2 = cam.unproject_position(quad.global_transform * Vector3(0.6, -1.0, 0.0))
	var rect := Rect2i(Vector2i(mini(int(tl.x), int(br.x)), mini(int(tl.y), int(br.y))), Vector2i(absi(int(br.x - tl.x)), absi(int(br.y - tl.y))))
	var hand := _blob(img, MAGENTA, rect)
	var foot := _blob(img, YELLOW, rect)
	var head := _blob(img, CYAN, rect)
	report["mirror_picture"] = {"centre": [c.x, c.y], "rect": [rect.position.x, rect.position.y, rect.size.x, rect.size.y], "hand": hand, "foot": foot, "head": head}
	_check("the quad's picture holds the right-hand, left-foot and head balls", hand["n"] >= 20 and foot["n"] >= 20 and head["n"] >= 20, {"hand": hand["n"], "foot": foot["n"], "head": head["n"]})
	_check("mirror: the avatar's right hand shows on the right of the quad's centre (flipped left to right)", hand["n"] >= 20 and hand["x"] > c.x + 8.0, {"hand_x": hand["x"], "centre_x": c.x})
	_check("mirror: the head ball shows above the foot ball (upright)", head["n"] >= 20 and foot["n"] >= 20 and head["y"] < foot["y"] - 40.0, {"head_y": head["y"], "foot_y": foot["y"]})


## The mirror's own texture is the view from the glass back at the player, not flipped: their right hand is on its left.
func _judge_texture(tex: Image, report: Dictionary) -> void:
	var whole := Rect2i(Vector2i.ZERO, tex.get_size())
	var hand := _blob(tex, MAGENTA, whole)
	report["mirror_texture"] = {"size": [tex.get_width(), tex.get_height()], "hand": hand}
	_check("the mirror's texture holds the right-hand ball on its left half (seen from the front)", hand["n"] >= 10 and hand["x"] < tex.get_width() * 0.5, {"hand_x": hand["x"], "n": hand["n"]})


func _finish() -> void:
	var fails := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(dir.path_join("fit.report.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify({"checks": checks, "failures": fails, "fault": OS.get_environment("PRIM_FAULT")}, "  "))
	f.close()
	print("fit-shots: done, failures=%d" % fails)
	get_tree().quit(1 if fails else 0)
