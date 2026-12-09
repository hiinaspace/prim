extends Node
## Avatar fit tools (the menu's Fit page): a personal mirror, debug triads, the wrist-pose switch and the
## hand-data probe. Everything here is local to this client, and what peers see is the solved body (the wire is unchanged); the wrist offsets are saved (avatar/wrist_fit.gd);
## the probe's start-up flag is the other saved thing, and has to be read before OpenXR starts.
##
##   mirror     a mono SubViewport camera behind a quad `MIRROR_DIST` ahead of where the player stood when it
##              was switched on. The camera sees the whole local body (LOCAL_THIRD, with the head the first-
##              person camera hides) and the room, never the first-person variant or the quad itself. The quad
##              is on FIT_MIRROR, which the main camera draws and the mirror camera does not; its shader flips
##              U, because a mirror shows your right hand on the right of the picture. The viewport is a fixed
##              size and renders only while the mirror is on.
##   overlay    axis triads (X red, Y green, Z blue) at each controller's grip, aim and palm pose (long, medium,
##              short) and at the avatar's Head and Hand bones (thick). Drawn without depth test on both local
##              layers, so the player and the mirror see them (the head triad only in the mirror: it sits at the eye).
##   offsets    the per-controller wrist offsets (roll, nudge) are WristFit's (avatar/wrist_fit.gd); this node only holds the
##              page's controls for them and saves through it. What peers see is the solved body, so they follow.
##   source     which OpenXR pose drives each wrist target: "default" (the hand nodes' own pose, as before; WristFit.DEFAULT_SOURCE is the one constant that picks the shipped one),
##              "grip", "aim" or "palm". Applied by giving LocalBody the source's own pose node to build the wrists from; the hand nodes main.gd made stay on aim, so the pointer never moves with the source.
##              The wrist reads it in LocalBody.drive's caller; sample() and the body are untouched. The action map's default pose is bound to aim.
##   probe      the controller-inferred hand-data source: needs `xr/openxr/extensions/hand_tracking` and
##              `..._controller_data_source` before OpenXR starts, so the toggle writes (or removes) an
##              `override.cfg` beside the project for the next start. While the extension is on, once a second
##              it logs `hand_tracking_source` and the valid joint count per hand. No finger driving.
##
##   height     the person's saved standing eye height (cm; WristFit holds and saves it) and "Measure now" (LocalBody samples); the
##              world scale k = avatar eye height / that height is applied by LocalBody (avatar/fit_scale.gd). The mirror and the
##              triads here are drawn in avatar space, so they follow the avatar's size (the mirror) or k (the triads).
##
## `report()` is the numbers, `info()` the same in the shape prim-view's `FitInfo` reads.

const Body := preload("res://avatar/body.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const WristFit := preload("res://avatar/wrist_fit.gd")

const FIT_MIRROR := 1 << 16 # the mirror quad: drawn by the main camera, not by the mirror's own
const OVERLAY_LAYERS := Body.LOCAL_FIRST | Body.LOCAL_THIRD
const SOURCES := ["default", "grip", "aim", "palm"]
const POSES := ["grip", "aim", "palm"]
const MIRROR_SIZE := Vector2(1.5, 2.0) # metres, the quad
const MIRROR_RES := Vector2i(576, 768) # pixels, fixed
const MIRROR_DIST := 1.5 # from where the player stood, along the way they faced
const MIRROR_CAM_BEHIND := 1.1 # the camera is this far behind the glass, looking back at the body
const MIRROR_CENTER_Y := 1.0
const MIRROR_FOV := 48.0
const TRIAD_LEN := {"grip": 0.04, "aim": 0.06, "palm": 0.025, "bone": 0.025, "head": 0.04}
const TRIAD_THICK := {"grip": 0.0025, "aim": 0.0025, "palm": 0.002, "bone": 0.003, "head": 0.003}
const FLIP_SHADER := "shader_type spatial;\nrender_mode unshaded, cull_back;\nuniform sampler2D mirror_tex : source_color, filter_linear;\nvoid fragment() {\n\tALBEDO = texture(mirror_tex, vec2(1.0 - UV.x, UV.y)).rgb;\n}\n"
const LEGEND := "Triads: long = aim, medium = grip, short = palm, thick = avatar bone. X red, Y green, Z blue."
const PROBE_KEYS := ["openxr/extensions/hand_tracking", "openxr/extensions/hand_tracking_controller_data_source"]
const PROBE_MARK := "prim_fit/hand_probe" # (section/key) Fit's own key: the probe runs only where Fit asked for it, never because hand tracking was already on
const PROBE_LOG_MAX := 20

## Oracle faults (PRIM_FAULT=fit-source-noop: the wrist source switch does nothing; fit-no-flip: the mirror is not flipped)
## and every other test entry are read only when the native library says it is a debug build (avatar/test_hook.gd): never in a
## shipped package. `debug_gate` is what the tests inject to show the gate holds.
var debug_gate: bool = TestHook.native_debug()
var rig # main.gd: camera, xr_active, hand_nodes
var local_body # local_body.gd: body
var source := WristFit.DEFAULT_SOURCE
var wrist # wrist_fit.gd: the source's frame and the offsets; LocalBody reads it
var mirror_on := false
var overlay_on := false
var status := ""
var wrist_path := "" # where the wrist offsets are saved ("" = beside prim-menu.json); tests point it elsewhere, before setup
var override_path := "" # where the probe flag is written ("" = beside the project); tests point it elsewhere
var probe_forced := false # test hook: poll the hand trackers although the extension is not on
var mirror_root: Node3D # null until the mirror is first switched on
var mirror_viewport: SubViewport
var mirror_camera: Camera3D
var mirror_quad: MeshInstance3D
var overlay_root: Node3D
var _pose_nodes := {} # side -> pose -> XRController3D
var _triads := {} # key -> Node3D
var _axis_mats: Array[StandardMaterial3D] = []
var _applied_hands := 0
var _next_cache := false
var _probe_acc := 0.0
var _probe_text := {"left": "", "right": ""}
var probe_log: Array = [] # the last PROBE_LOG_MAX lines logged


## May a test entry (the Fit pictures, the headless report) run here? Only in a debug-assertions native build.
static func entry_allowed(debug: bool = TestHook.native_debug()) -> bool:
	return debug


func _fault(n: String) -> bool:
	return TestHook.get_hook("PRIM_FAULT", debug_gate) == n


func setup(r, lb) -> void:
	rig = r
	local_body = lb
	name = "FitDebug"
	process_priority = 1100 # after LocalBody (1000): this frame's solved bones
	_next_cache = _read_next()
	_fit_marked = _next_cache # the marker as this process started (the keys are read at start)
	wrist = WristFit.new()
	if wrist_path == "":
		wrist_path = TestHook.get_hook("PRIM_FIT_WRIST_PATH", debug_gate) # debug builds only: a test's scratch file
	if wrist_path != "":
		wrist.path = wrist_path
	wrist.fault = TestHook.get_hook("PRIM_FAULT", debug_gate)
	wrist.load_saved() # the saved source and offsets (a user who never touched anything has WristFit.DEFAULT_SOURCE and none)
	wrist.source_changed.connect(_on_wrist_source)
	wrist.watch() # profiles bound later, controllers coming and going
	local_body.wrist_fit = wrist
	local_body.fit_changed.connect(_on_fit_changed)
	_on_wrist_source()
	_wake()


## The body, the world scale or the arm scale changed (an avatar swap, a new height): an open mirror is sized and placed for the avatar it shows.
func _on_fit_changed() -> void:
	if _fault("mirror-no-refit"):
		return
	if mirror_on and mirror_root != null:
		_place_mirror()


# ---- the pose nodes: only while something needs them ------------------------------------------

## The pose nodes (a hand's grip, aim or palm pose, each an XRController3D subscribed to its pose): only the one the wrist
## source reads (two nodes at the shipped Grip default, none for the old mapping), and all three per hand while the triads
## are on. The others are made when a switch needs them and freed when nothing does.
func _sync_pose_nodes() -> void:
	var want: Array = POSES if overlay_on else ([source] if source != "default" else [])
	for side in rig.hand_nodes:
		var hand: XRController3D = rig.hand_nodes[side]
		if not _pose_nodes.has(side):
			_pose_nodes[side] = {}
		for p in POSES:
			var have: bool = _pose_nodes[side].has(p)
			if want.has(p) and not have:
				var c := XRController3D.new()
				c.name = "Fit_%s_%s" % [side, p]
				c.tracker = hand.tracker
				c.pose = StringName(p)
				hand.get_parent().add_child(c)
				_pose_nodes[side][p] = c
			elif have and not want.has(p):
				(_pose_nodes[side][p] as Node).queue_free()
				_pose_nodes[side].erase(p)
	if want.is_empty():
		_pose_nodes.clear()


# ---- switches ------------------------------------------------------------------------------

func set_source(s: String) -> bool:
	if not SOURCES.has(s):
		return false
	if _fault("fit-source-noop"):
		source = s
		_sync_pose_nodes()
		return true
	if not wrist.set_source(s): # refused while the edited hand's controller is unbound; else saved per profile
		return false
	source = wrist.source
	_sync_pose_nodes()
	_apply_source()
	return true


## The wrist source changed under us (a saved one loaded, a controller profile bound, Reset): follow it.
func _on_wrist_source() -> void:
	if _fault("fit-source-noop"):
		return
	source = wrist.source
	_sync_pose_nodes()
	_apply_source()


## Put the source on the hand nodes main.gd made (they exist only in VR, and later than setup: see _process).
func _apply_source() -> void:
	_applied_hands = rig.hand_nodes.size()
	if _fault("fit-source-noop"):
		return # the fault: the switch changes nothing on the hands
	# The hand nodes main.gd made (the pointer, grab and menu ray hang off them) are never touched: they stay on the aim pose
	# whatever the source. The source's own node (made by _sync_pose_nodes) is what LocalBody reads for the wrists.
	var nodes := {}
	if wrist.source != "default":
		for side in _pose_nodes:
			nodes[side] = _pose_nodes[side][wrist.source]
	if _fault("fit-source-on-hands"): # the fault: the old way, the source rewrites the hand nodes' pose (and with it the pointer)
		for side in rig.hand_nodes:
			(rig.hand_nodes[side] as XRController3D).pose = StringName(wrist.source)
		nodes = {}
	local_body.wrist_nodes = nodes


## ---- wrist offsets (the page's controls; saved when they settle) ----

func set_edit_side(side: String) -> void:
	if side == "left" or side == "right":
		wrist.edit_side = side


func set_link(on: bool) -> void:
	wrist.set_link(on, wrist.edit_side)


func set_roll(deg: float) -> void:
	wrist.set_field(wrist.edit_side, "roll", deg)


func set_nudge(axis: String, cm: float) -> void:
	wrist.set_field(wrist.edit_side, axis, cm)


## ---- standing height, Measure now and the arm fit (the page's controls) ----

func set_height_cm(cm: float) -> void:
	wrist.set_height_cm(cm)


func measure_now() -> void:
	local_body.measure_now()


func set_arm_fit(on: bool) -> void:
	wrist.set_arm_fit(on)


## An edit is complete (slider released, step pressed): write it.
func flush() -> void:
	if wrist != null:
		wrist.flush()


func reset_offsets() -> void:
	wrist.reset(wrist.edit_side)


func _exit_tree() -> void:
	if wrist != null:
		wrist.flush()


func set_overlay(on: bool) -> void:
	overlay_on = on
	_sync_pose_nodes()
	if on and overlay_root == null:
		_build_overlay()
	if overlay_root != null:
		overlay_root.visible = on
	status = LEGEND if on else ""
	_wake()


func set_mirror(on: bool) -> void:
	if on == mirror_on:
		return
	mirror_on = on
	if on:
		if mirror_root == null:
			_build_mirror()
		_place_mirror()
	if mirror_root != null:
		mirror_root.visible = on
		mirror_viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS if on else SubViewport.UPDATE_DISABLED


func probe_active() -> bool:
	return probe_forced or (bool(ProjectSettings.get_setting("xr/" + PROBE_KEYS[0], false)) and _fit_marked)


## Wanted at the next start: Fit's own marker key says so (read at setup and when it is changed).
func probe_next() -> bool:
	return _next_cache


## The probe runs only where Fit itself asked for it: the marker key must be set. A hand-tracking setting that
## was already there (someone else's) is not consent.
var _fit_marked := false
var _wrote: Array = [] # the keys Fit added (so that off removes only those)


func _read_next() -> bool:
	var cf := ConfigFile.new()
	if cf.load(_override()) != OK:
		return false
	return bool(cf.get_value("prim_fit", "hand_probe", false))


func set_probe_next(on: bool) -> bool:
	var path := _override()
	var cf := ConfigFile.new()
	if FileAccess.file_exists(path):
		var lerr := cf.load(path)
		if lerr != OK:
			status = "Could not read the existing override.cfg, so the probe setting was not changed."
			return false
	if on:
		var wrote: Array = cf.get_value("prim_fit", "wrote", []) # enabling twice keeps what the first time recorded
		for k in PROBE_KEYS:
			if not cf.has_section_key("xr", k):
				cf.set_value("xr", k, true)
				wrote.append(k)
		cf.set_value("prim_fit", "hand_probe", true)
		cf.set_value("prim_fit", "wrote", wrote)
	else:
		if not cf.has_section_key("prim_fit", "hand_probe"):
			status = "The hand-data probe is off from the next start."
			_next_cache = false
			return true # not ours: leave the file and every key in it alone
		for k in cf.get_value("prim_fit", "wrote", []):
			if cf.has_section_key("xr", k):
				cf.erase_section_key("xr", k)
		for k in ["hand_probe", "wrote"]: # only Fit's own two keys; anything else in the section stays
			if cf.has_section_key("prim_fit", k):
				cf.erase_section_key("prim_fit", k)
	var err := OK
	if not on and cf.get_sections().is_empty():
		err = DirAccess.remove_absolute(path)
	else:
		err = cf.save(path)
	_next_cache = _read_next()
	if err != OK:
		status = "Could not save the probe setting: this install is read-only."
		return false
	status = ("The hand-data probe will run at the next start." if on else "The hand-data probe is off from the next start.") + (" (A runtime may then show optical hands instead of controllers.)" if on else "")
	return true


func _override() -> String:
	return override_path if override_path != "" else ProjectSettings.globalize_path("res://override.cfg")


func _wake() -> void:
	set_process(overlay_on or probe_active())


# ---- the numbers ---------------------------------------------------------------------------

## Per hand: whether a pose arrives, the wrist target (driving pose plus today's wrist offset), the solved
## hand bone, and the distance and angle between them; the eye point against the tracked head.
func report() -> Dictionary:
	var out := {"source": source, "mirror": mirror_on, "overlay": overlay_on, "probe_next": probe_next(), "probe_now": probe_active(), "hands": {}}
	var body = local_body.body if local_body != null else null
	for side in ["left", "right"]:
		var h := {"tracked": false, "pos_cm": 0.0, "rot_deg": 0.0, "probe": _probe_text.get(side, "")}
		var node: XRController3D = rig.hand_nodes.get(side)
		if node != null and node.get_has_tracking_data() and body != null and body.skeleton != null and body.ready_pose:
			var target: Transform3D = wrist.wrist_for(side, local_body.wrist_pose(side, node.global_transform))
			var bone: Transform3D = body.bone_global(("Left" if side == "left" else "Right") + "Hand")
			var d := bone.origin - target.origin
			h["tracked"] = true
			h["pos_cm"] = d.length() * 100.0
			h["rot_deg"] = rad_to_deg((target.basis.orthonormalized().inverse() * bone.basis.orthonormalized()).get_rotation_quaternion().get_angle())
			h["target"] = [target.origin.x, target.origin.y, target.origin.z]
			h["bone"] = [bone.origin.x, bone.origin.y, bone.origin.z]
		var present := {}
		for p in _pose_nodes.get(side, {}):
			present[p] = (_pose_nodes[side][p] as XRController3D).get_has_tracking_data()
		h["poses_present"] = present
		h["profile"] = wrist.profile_of(side)
		h["offset_user"] = wrist.user_of(side)
		h["offset_base"] = wrist.base_of(side)
		out["hands"][side] = h
	var eye := {"tracked_m": null, "avatar_m": null, "error_cm": null}
	if body != null and body.skeleton != null and body.ready_pose and rig.camera != null:
		var head: Transform3D = rig.camera.global_transform
		var e := eye_point(body)
		# "tracked" is the person's own height (real metres); the error is between the drawn eye and the camera, both in avatar space
		eye = {"tracked_m": local_body.real_head().y, "avatar_m": body.native_eye_height(), "world_m": head.origin.y, "error_cm": (e - head.origin).length() * 100.0, "dy_cm": (e.y - head.origin.y) * 100.0}
	out["eye"] = eye
	return out


## The drawn eye point: the head bone plus the avatar's eye offset, turned with the head bone and scaled
## (the same reading tools-side rig_probe.gd uses).
static func eye_point(b) -> Vector3:
	var hb: Transform3D = b.bone_global("Head")
	var rest_head: Basis = b.skeleton.global_transform.basis.orthonormalized() * b.skeleton.get_bone_global_rest(b.skeleton.find_bone("Head")).basis.orthonormalized()
	var model_frame: Basis = b.model.global_transform.basis.orthonormalized()
	return hb.origin + hb.basis.orthonormalized() * rest_head.inverse() * (model_frame * b.view_offset) * b.model_scale


## The report in the shape of prim-view's `FitInfo`.
func info() -> Dictionary:
	var r := report()
	var hands := {}
	for side in ["left", "right"]:
		var h: Dictionary = r["hands"][side]
		hands[side] = {"side": side, "tracked": h["tracked"], "pos_cm": h["pos_cm"], "rot_deg": h["rot_deg"], "probe": h["probe"]}
	var eye: Dictionary = r["eye"]
	var u: Dictionary = wrist.user_of(wrist.edit_side)
	var st := status
	if st == "" and source != "default":
		for side in ["left", "right"]:
			var h: Dictionary = r["hands"][side]
			if not h["tracked"] and (h["poses_present"] as Dictionary).values().has(true):
				st = "No %s pose from the %s controller here (another pose arrives). Pick another source." % [source, side]
	return {"mirror": mirror_on, "overlay": overlay_on, "source": source, "probe_next": r["probe_next"], "probe_now": r["probe_now"],
		"left": hands["left"], "right": hands["right"], "eye_tracked_m": eye["tracked_m"], "eye_avatar_m": eye["avatar_m"], "status": st,
		"edit_side": wrist.edit_side, "link": wrist.link, "profile": wrist.profile_name(wrist.edit_side), "bound": wrist.is_bound(wrist.edit_side),
		"roll_deg": u["roll"], "along_cm": u["along"], "across_cm": u["across"], "out_cm": u["out"],
		"height_cm": wrist.height_cm, "height_set": wrist.height_set, "arm_fit": wrist.arm_fit, "measuring": local_body.measure.running, "can_measure": local_body.can_measure(),
		"measure_note": local_body.measure.note, "world_scale": local_body.scale_k, "arm_scale": local_body.body.arm_scale if local_body.body != null else 1.0}


# ---- frame loop: triads and the probe ------------------------------------------------------

func _process(dt: float) -> void:
	if rig.hand_nodes.size() != _applied_hands:
		_sync_pose_nodes()
		_apply_source() # the hand nodes appeared (VR starts after setup): give them the source
	if overlay_on and overlay_root != null:
		_update_overlay()
	if probe_active():
		_probe_acc += dt
		if _probe_acc >= 1.0:
			_probe_acc = fmod(_probe_acc, 1.0)
			_probe_once()


func _probe_once() -> void:
	for side in ["left", "right"]:
		_probe_text[side] = _probe_of(side)
	var line := "fit-probe: left=[%s] right=[%s]" % [_probe_text["left"], _probe_text["right"]]
	probe_log.append(line)
	if probe_log.size() > PROBE_LOG_MAX:
		probe_log.pop_front()
	print(line)


func _probe_of(side: String) -> String:
	var t := XRServer.get_tracker(StringName("/user/hand_tracker/" + side)) as XRHandTracker
	if t == null:
		return "no tracker"
	var src := "unknown"
	match t.hand_tracking_source:
		XRHandTracker.HAND_TRACKING_SOURCE_UNOBSTRUCTED:
			src = "unobstructed"
		XRHandTracker.HAND_TRACKING_SOURCE_CONTROLLER:
			src = "controller"
		XRHandTracker.HAND_TRACKING_SOURCE_NOT_TRACKED:
			src = "not tracked"
	var n := 0
	if t.has_tracking_data: # a tracker with no data has no valid joints, whatever its flags hold
		for j in XRHandTracker.HAND_JOINT_MAX:
			if int(t.get_hand_joint_flags(j)) & XRHandTracker.HAND_JOINT_FLAG_POSITION_VALID != 0:
				n += 1
	return "%s, %d joints%s" % [src, n, "" if t.has_tracking_data else ", no data"]


# ---- overlay -------------------------------------------------------------------------------

func _axis_materials() -> void:
	if not _axis_mats.is_empty():
		return
	for c in [Color(1, 0.15, 0.15), Color(0.2, 1, 0.2), Color(0.3, 0.45, 1)]:
		var m := StandardMaterial3D.new()
		m.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
		m.albedo_color = c
		m.no_depth_test = true
		m.render_priority = 100
		_axis_mats.append(m)


func _build_overlay() -> void:
	_axis_materials()
	overlay_root = Node3D.new()
	overlay_root.name = "FitOverlay"
	add_child(overlay_root)
	for side in _pose_nodes:
		for p in POSES:
			_triad("%s_%s" % [side, p], p)
	for k in ["head", "left_hand", "right_hand"]:
		_triad(k, "head" if k == "head" else "bone")


func _triad(key: String, kind: String) -> void:
	var ln: float = TRIAD_LEN[kind]
	var th: float = TRIAD_THICK[kind]
	var n := Node3D.new()
	n.name = "Triad_" + key
	for k in 3:
		var m := MeshInstance3D.new()
		var box := BoxMesh.new()
		var sz := Vector3(th, th, th)
		sz[k] = ln
		box.size = sz
		m.mesh = box
		var o := Vector3.ZERO
		o[k] = ln * 0.5
		m.position = o
		m.material_override = _axis_mats[k]
		m.layers = Body.LOCAL_THIRD if kind == "head" else OVERLAY_LAYERS # the head triad is at the player's own eye: the mirror shows it, their own camera must not
		m.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
		n.add_child(m)
	overlay_root.add_child(n)
	_triads[key] = n


func _update_overlay() -> void:
	var k: float = local_body.scale_k if local_body != null else 1.0 # the triads are drawn at the size they have on the person's real hand
	for side in _pose_nodes:
		for p in POSES:
			var node: XRController3D = _pose_nodes[side][p]
			var t: Node3D = _triads["%s_%s" % [side, p]]
			t.visible = node.get_has_tracking_data()
			if t.visible:
				t.global_transform = Transform3D(node.global_transform.basis.orthonormalized().scaled(Vector3.ONE * k), node.global_transform.origin)
	var body = local_body.body if local_body != null else null
	var ok: bool = body != null and body.skeleton != null and body.ready_pose
	for pair in [["head", "Head"], ["left_hand", "LeftHand"], ["right_hand", "RightHand"]]:
		var t: Node3D = _triads[pair[0]]
		t.visible = ok
		if ok:
			var tf: Transform3D = body.bone_global(pair[1])
			t.global_transform = Transform3D(tf.basis.orthonormalized().scaled(Vector3.ONE * k), tf.origin)


# ---- mirror --------------------------------------------------------------------------------

func _build_mirror() -> void:
	mirror_root = Node3D.new()
	mirror_root.name = "FitMirror"
	add_child(mirror_root)
	mirror_viewport = SubViewport.new()
	mirror_viewport.name = "MirrorViewport"
	mirror_viewport.size = MIRROR_RES
	mirror_viewport.msaa_3d = Viewport.MSAA_DISABLED
	mirror_viewport.gui_disable_input = true
	mirror_viewport.audio_listener_enable_3d = false
	mirror_viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	mirror_root.add_child(mirror_viewport)
	mirror_camera = Camera3D.new()
	mirror_camera.name = "MirrorCamera"
	mirror_camera.fov = MIRROR_FOV
	mirror_camera.keep_aspect = Camera3D.KEEP_HEIGHT
	mirror_camera.cull_mask = 0xFFFFF & ~(Body.LOCAL_FIRST | FIT_MIRROR)
	mirror_viewport.add_child(mirror_camera)
	mirror_quad = MeshInstance3D.new()
	mirror_quad.name = "MirrorQuad"
	var q := QuadMesh.new()
	q.size = MIRROR_SIZE
	mirror_quad.mesh = q
	var sh := Shader.new()
	sh.code = FLIP_SHADER.replace("1.0 - UV.x", "UV.x") if _fault("fit-no-flip") else FLIP_SHADER
	var mat := ShaderMaterial.new()
	mat.shader = sh
	mat.set_shader_parameter("mirror_tex", mirror_viewport.get_texture())
	mirror_quad.material_override = mat
	mirror_quad.layers = FIT_MIRROR
	mirror_quad.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	mirror_root.add_child(mirror_quad)


## The mirror is drawn in avatar space, sized for the avatar: its own eye height over the 1.6 m the sizes below were made for.
func mirror_scale() -> float:
	return clampf(local_body.avatar_eye_height() / 1.6, 0.25, 4.0) if local_body != null and local_body.body != null else 1.0


## Put the mirror where the player stands now: the quad MIRROR_DIST ahead, upright, facing them; the camera
## behind it looking back at where they stand.
func _place_mirror() -> void:
	var m := mirror_scale()
	(mirror_quad.mesh as QuadMesh).size = MIRROR_SIZE * m
	var head: Transform3D = rig.camera.global_transform
	var fwd := -head.basis.z
	fwd.y = 0.0
	fwd = fwd.normalized() if fwd.length_squared() > 0.01 else Vector3.FORWARD
	var stand := Vector3(head.origin.x, 0.0, head.origin.z)
	var glass := stand + fwd * MIRROR_DIST * m + Vector3(0, MIRROR_CENTER_Y * m, 0)
	mirror_quad.global_transform = Transform3D(Basis.looking_at(fwd, Vector3.UP), glass) # its +Z faces the player
	var cam_pos := glass + fwd * MIRROR_CAM_BEHIND * m
	mirror_camera.global_transform = Transform3D(Basis.looking_at(-fwd, Vector3.UP), cam_pos)
	mirror_camera.current = true
