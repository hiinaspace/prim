extends Node
## This client's own body (AV1): samples tracking, poses a local Alicia with IK, and sends the solved
## body to the peers that draw avatars. `tracking` is also what the head-and-hands record publisher
## (pose_publisher.gd) reads, so the two streams always agree.
##
## Tracking comes from, in order: a scripted motion (--drive NAME, env PRIM_AVATAR_DEMO=NAME[@b],
## the F2 key), the headset and controllers (XR), the desktop camera (hands hang at the sides).
## Fingers: XR controller grip/trigger/thumb values; scripted on the desktop.
##
## Send path: at SEND_HZ the solved bones are read (this node runs after the skeleton updated: process
## priority 1000), encoded (body_wire.gd, 248 B) and sent as an app datagram to each member whose
## `member/<id>/avatars` record says they are drawing avatars (avatar_manager.gd keeps that set).
## A peer that never said so gets nothing (older clients cannot parse it, and a minimised window does
## not want it). Datagrams, not state: newest wins, loss is fine, the head-and-hands record is the net.
##
## PRIM_FAULT=bone-order: the sender's bone list is rotated by one (the receiver's order is the
## protocol's); PRIM_FAULT=swap-hands: the scripted/tracked hands are given to the wrong IK targets.

const Wire := preload("res://avatar/body_wire.gd")
const Body := preload("res://avatar/body.gd")
const Motion := preload("res://avatar/motion.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const FitScale := preload("res://avatar/fit_scale.gd")
const TestHook := preload("res://avatar/test_hook.gd")

const SEND_HZ := 20.0
const MAX_AGE_MS := 100 # the daemon drops a body datagram that has waited this long to leave

var rig # main.gd: camera, xr_active, hand_nodes
var client: PrimClient
var manager # avatar_manager.gd: wants_body(key) -> bool, member keys
var ready_fn: Callable
var body # body.gd, local
var tracking := {}
var drive_name := ""
var drive_t0 := 0.0
var drive_base := Vector3.ZERO
var drive_yaw := 0.0
var seq := 0
var sent := 0 # datagrams handed to the daemon
var sent_to := {} # member key -> count
var log_path := "" # test hook: one JSON line per datagram sent (the snapshot it carried)
var fault_bone_order := OS.get_environment("PRIM_FAULT") == "bone-order"
var fault_swap_hands := OS.get_environment("PRIM_FAULT") == "swap-hands"
var _acc := 0.0
signal fit_changed # the body, the world scale or the arm scale changed
var scale_recalcs := 0 # how many times the world scale and arm fit were worked out (they are only when an input changes; the oracle counts)
var _scale_stale := true
# the inputs of the last calculation, as scalars (compared each frame without building anything): the body (instance id, size, rig
# measurements), the saved height, XR on, the arm fit switch, the settings object
var _in_body := 0
var _in_ms := 0.0
var _in_fit := 0.0
var _in_sw := 0.0
var _in_al := 0.0
var _in_cm := -1.0
var _in_xr := false
var _in_arm := false
var _in_wf := 0
var scale_k := 1.0 # the world scale now applied to the tracked space (fit_scale.gd); 1 on the desktop
var measure := FitScale.Measure.new() # the Fit page's "Measure now"
var _sim_sized: Node3D = null # the body already sized to a stand-in person
var _fitted := false # the avatar is posed and scaled (tests wait for it)
var _fault := "" # PRIM_FAULT, only where the native library says debug (avatar/test_hook.gd)
var debug_gate: bool = TestHook.native_debug()
var chase: Camera3D # F3: a camera in front of me, looking back, to see my own body
var send_enabled := true # test hook: stop sending the body (the log still records what would be sent)
var wrist_nodes := {} # side -> XRController3D on the chosen wrist source's pose (FitDebug); empty = the hand nodes' own (aim) pose
var wrist_fit # wrist_fit.gd or null: the wrist source's frame and the per-controller offsets (set by FitDebug); null = the plain grip mapping
var script_override := {}
func jump_seq(n: int) -> void: # test knob: advance the counter as a long pause would
	seq = (seq + n) & 0xffff
 # test hook: a fixed tracking dictionary (the IK oracle), wins over everything


signal body_replaced

## The Avatars page's wear path: a thin call to set_body (the one entry), so a worn avatar always ends at its own native size with the
## world scale and arm fit worked out for it and `fit_changed` emitted once. `nb` is a Body that already adopted its model (avatar_job.gd).
func replace_body(nb) -> void:
	if _fault == "wear-bypass": # fault: the old wear path (the body is swapped in by hand: no native size, no scale, no signal)
		var old = body
		if old != null:
			remove_child(old)
		nb.name = "Body"
		add_child(nb)
		body = nb
		if old != null:
			old.free()
	else:
		set_body(nb)
	body_replaced.emit()


func setup(r, c: PrimClient, mgr, ready_callable: Callable) -> void:
	rig = r
	client = c
	manager = mgr
	ready_fn = ready_callable
	name = "LocalBody"
	process_priority = 1000
	_fault = TestHook.get_hook("PRIM_FAULT", debug_gate)
	measure.fault = _fault
	var first = LocalAvatar.body_for(true, 1.6, true)
	if first != null:
		set_body(first)
	else:
		push_error("local body: no avatar loaded: %s" % preload("res://avatar/alicia_loader.gd").last_error)
	if LocalAvatar.notice != "":
		print("avatar: ", LocalAvatar.notice)
		_show_notice(LocalAvatar.notice)
	chase = Camera3D.new()
	chase.name = "ChaseCamera"
	chase.cull_mask = 0xFFFFF & ~Body.LOCAL_FIRST
	rig.add_child(chase)
	var demo := OS.get_environment("PRIM_AVATAR_DEMO")
	if demo != "":
		var parts := demo.split("@")
		var who := OS.get_environment("PRIM_NAME")
		if parts.size() == 1 or who.ends_with("-" + parts[1]):
			start_drive(parts[0])


## The one way a body becomes the local body (setup, an avatar swap, the Avatars page's replace_body): LocalBody owns the conversion, so
## nobody can hand it a pre-scaled body. The avatar keeps its own size (use_native_size, whatever size the caller built it at), the old body
## is freed, and the world scale and arm fit are worked out afresh for the new rig. Listeners (the Fit mirror) hear `fit_changed`.
func set_body(nb: Node3D) -> void:
	if nb == null or nb == body:
		return
	var old = body
	if old != null:
		if old.get_parent() == self:
			remove_child(old)
		old.free()
	body = nb
	body.name = "Body"
	if _fault != "set-body-prescaled": # the fault: the body is taken as it came (a rig built at a person's height stays that size)
		body.use_native_size() # the avatar keeps its own size; the person's tracked space is scaled to it (fit_scale.gd)
	add_child(body)
	_sim_sized = null
	_fitted = false
	_scale_stale = true
	_recompute_scale()
	fit_changed.emit() # once, whatever the swap changed


## A few seconds of plain words in front of the owner (the avatar they asked for could not be worn).
func _show_notice(text: String) -> void:
	var l := Label3D.new()
	l.name = "AvatarNotice"
	l.text = text
	l.width = 900
	l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	l.pixel_size = 0.0012
	l.font_size = 40
	l.outline_size = 12
	l.no_depth_test = true
	l.position = Vector3(0, -0.12, -1.0)
	l.layers = 1 << 17 # visible to the owner's own camera only (LOCAL_FIRST)
	rig.camera.add_child(l)
	get_tree().create_timer(14.0).timeout.connect(l.queue_free)


## A scripted or driven person (tests, PRIM_AVATAR_DEMO, the drive key) is a stand-in of a fixed size: the avatar is sized to their head
## height, as it was before the device scaling. A real desktop or headset user never is: they wear the avatar's own size.
func _size_to_sim(head_y: float, again := false) -> void:
	if body != null and (again or body != _sim_sized) and not bool(rig.get("xr_active")):
		_sim_sized = body
		body.refit(head_y)


func start_drive(motion: String) -> void:
	drive_name = motion
	drive_t0 = Time.get_ticks_usec() / 1e6
	drive_base = rig.camera.global_position
	_size_to_sim(drive_base.y, true) # each drive is a stand-in standing where it starts
	drive_yaw = rig.camera.global_transform.basis.get_euler().y


func stop_drive() -> void:
	drive_name = ""


func toggle_drive() -> void:
	if drive_name == "":
		start_drive("wave")
	else:
		stop_drive()


func toggle_chase() -> void:
	chase.current = not chase.current
	if not chase.current:
		rig.camera.current = true


func _unhandled_key_input(ev: InputEvent) -> void:
	# The desktop menu is open (it joins this group): its keys are not the avatar's.
	if get_tree().get_nodes_in_group("menu_open").size() > 0:
		return
	if ev is InputEventKey and ev.pressed and not ev.echo:
		if ev.keycode == KEY_F2:
			toggle_drive()
		elif ev.keycode == KEY_F3:
			toggle_chase()


## What the tracking layer reports now (also read by the head-and-hands publisher).
func sample() -> Dictionary:
	if not script_override.is_empty():
		if script_override.has("head"):
			_size_to_sim((script_override["head"] as Transform3D).origin.y)
		return script_override
	var cam: Camera3D = rig.camera
	if drive_name != "":
		var t := Time.get_ticks_usec() / 1e6 - drive_t0
		var s := Motion.sample(drive_name, t, drive_base, drive_yaw)
		cam.global_transform = s["head"]
		return s
	var head := cam.global_transform
	var flags := PrimPose.FLAG_VR if rig.xr_active else 0
	var l := head * Transform3D(Basis.IDENTITY, Vector3(-0.3, -0.5, -0.2))
	var r := head * Transform3D(Basis.IDENTITY, Vector3(0.3, -0.5, -0.2))
	var curls := PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
	for side in ["left", "right"]:
		var node: XRController3D = rig.hand_nodes.get(side)
		if node != null and node.get_has_tracking_data():
			var o := 0 if side == "left" else 5
			var grip := clampf(node.get_float("grip"), 0.0, 1.0)
			var trig := clampf(node.get_float("trigger"), 0.0, 1.0)
			# the thumb is up when it rests on a face button or the stick (the touch sensors, not the
			# clicks: posing the hand must not press anything)
			var thumb := node.is_button_pressed("ax_touch") or node.is_button_pressed("by_touch") or node.is_button_pressed("primary_touch")
			curls[o] = 0.7 if thumb else 0.0
			curls[o + 1] = trig
			curls[o + 2] = grip
			curls[o + 3] = grip
			curls[o + 4] = grip
			if side == "left":
				l = node.global_transform
				flags |= PrimPose.FLAG_LEFT
			else:
				r = node.global_transform
				flags |= PrimPose.FLAG_RIGHT
	return {"head": head, "left": l, "right": r, "flags": flags, "curls": curls}


## The pose the wrist is built from: the source's own node when it has data, else the hand node's (aim) pose.
func wrist_pose(side: String, fallback: Transform3D) -> Transform3D:
	var n = wrist_nodes.get(side)
	if n != null and is_instance_valid(n) and (n as XRController3D).get_has_tracking_data():
		return (n as XRController3D).global_transform
	return fallback


## The avatar's standing eye height, which is where a desktop camera goes and what the person's eyes are mapped to in a headset.
func avatar_eye_height() -> float:
	return body.native_eye_height() if body != null else 1.6


## The head in the person's own metres: the origin-local camera position over the world scale (the tracked space is scaled by k).
func real_head() -> Vector3:
	var o = rig.get("xr_origin")
	var cam: Camera3D = rig.camera
	if o is Node3D and cam != null:
		return (o as Node3D).to_local(cam.global_position) / maxf(scale_k, 0.001)
	return cam.global_position if cam != null else Vector3.ZERO


## Work out the world scale and the arm scale from the avatar and the saved standing height, and apply them if they changed: the XR
## origin's world scale (tracked head, hands and the stereo separation), the near plane, the wrist's real-hand offsets, the arm fit.
## Never from the live head height: seated or standing, a start never decides the scale. `fit_changed` is emitted once, when anything changed.
func _apply_scale() -> void:
	if _recompute_scale():
		fit_changed.emit()


## The calculation itself; true when the world scale or the arm scale changed. (set_body emits for itself, once.)
func _recompute_scale() -> bool:
	if body == null or body.skeleton == null:
		return false
	var cm: float = wrist_fit.height_cm if wrist_fit != null else FitScale.DEFAULT_EYE_CM
	var xr := bool(rig.get("xr_active"))
	var armfit: bool = wrist_fit == null or wrist_fit.arm_fit
	var wfid: int = wrist_fit.get_instance_id() if wrist_fit != null else 0
	# Only when an input changed (a cheap compare otherwise); the faults that read the live head or want it every frame skip the cache.
	# The rig measurements are inputs too: a refit of the same body changes its eye height reference and its arm lengths.
	var fit_ref: float = body.fit_ref if _fault != "scale-key-narrow" else _in_fit
	var sw_ref: float = body.shoulder_w_ref if _fault != "scale-key-narrow" else _in_sw
	var al_ref: float = body.arm_len_ref if _fault != "scale-key-narrow" else _in_al
	if not _scale_stale and _fault != "scale-live-head" and _fault != "scale-every-frame" and body.get_instance_id() == _in_body and body.model_scale == _in_ms and fit_ref == _in_fit and sw_ref == _in_sw and al_ref == _in_al and cm == _in_cm and xr == _in_xr and armfit == _in_arm and wfid == _in_wf:
		return false
	var resized: bool = body.get_instance_id() == _in_body and (body.model_scale != _in_ms or fit_ref != _in_fit) and _fault != "refit-no-emit" # the same body refit to a new size (the desktop's mirror must follow)
	_scale_stale = false
	_in_body = body.get_instance_id()
	_in_ms = body.model_scale
	_in_fit = body.fit_ref
	_in_sw = body.shoulder_w_ref
	_in_al = body.arm_len_ref
	_in_cm = cm
	_in_xr = xr
	_in_arm = armfit
	_in_wf = wfid
	if _fault == "arm-fit-bone-scale":
		for l in body.limbs:
			l.fault_bone_scale = true
	if _fault == "extra-identity":
		for l in body.limbs:
			l.fault_extra_identity = true
	scale_recalcs += 1
	var changed := resized
	var k := FitScale.world_scale(body.native_eye_height(), cm)
	if _fault == "scale-live-head" and tracking.has("head"): # the old behaviour: the live head decides
		k = FitScale.world_scale(body.native_eye_height(), maxf((tracking["head"] as Transform3D).origin.y, 0.5) * 100.0)
	if _fault == "k-clamp-narrow": # the old limits
		k = clampf(k, 0.2, 5.0)
	if not xr or _fault == "scale-off":
		k = 1.0
	var arm := 1.0
	if armfit:
		arm = body.arm_fit_scale()
		if _fault == "arm-fit-noclamp":
			arm = clampf(FitScale.ARM_HALF_SPAN_PER_EYE * body.native_eye_height() - 0.5 * body.shoulder_w_ref, 0.1, 10.0) / maxf(body.arm_len_ref, 0.001)
		elif _fault == "arm-fit-noop":
			arm = 1.0
	if k != scale_k:
		scale_k = k
		body.hand_k = k
		var o = rig.get("xr_origin")
		if o is XROrigin3D:
			(o as XROrigin3D).world_scale = k
		if xr and rig.camera != null:
			rig.camera.near = clampf(FitScale.NEAR_PLANE * k, 0.01, 0.2) if _fault == "near-floor" else FitScale.near_plane(k)
		changed = true
		if _fault == "emit-each": # the old behaviour: one signal per change, and set_body's own on top
			fit_changed.emit()
	if body.hand_k != k:
		body.hand_k = k # also for a body that was swapped in after the scale was applied
	if wrist_fit != null and wrist_fit.scale_k != k: # also when the settings object arrives after the first scale was applied
		wrist_fit.scale_k = k
	if arm != body.arm_scale:
		if _fault == "arm-fit-noclamp":
			for i in body.limbs.size():
				if i % 2 == 0:
					body.limbs[i].length_scale = arm
			body.arm_scale = arm
		else:
			body.set_arm_scale(arm)
		changed = true
		if _fault == "emit-each": # the old behaviour: one signal per change, and set_body's own on top
			fit_changed.emit()
	return changed


## The HMD's "head" tracker pose when it has tracking data this frame (a frozen pose after tracking loss has none), else null.
func head_pose() -> XRPose:
	var t := XRServer.get_tracker(&"head") as XRPositionalTracker
	if t == null:
		return null
	var pose: XRPose = t.get_pose(&"default")
	if pose == null or not pose.has_tracking_data or pose.tracking_confidence == XRPose.XR_TRACKING_CONFIDENCE_NONE:
		return null
	return pose


## True when a headset is worn and tracking the head right now: XR is running AND the HMD's "head" tracker has a pose with data this frame.
func head_tracked() -> bool:
	if not bool(rig.get("xr_active")) and _fault != "measure-desktop":
		return false
	return head_pose() != null


## The person's head in their own metres (origin-local, as the runtime reports it, before the world scale), read from the same tracked
## pose whose flags head_tracked() checks, never from the camera node (a scripted drive or a test can move that).
func measured_head() -> Vector3:
	if _fault == "measure-from-camera":
		return real_head()
	var pose := head_pose()
	# the adjusted transform carries the world scale (the runtime's tracking space is the person's metres): back to the person's own scale
	return pose.get_adjusted_transform().origin / maxf(XRServer.world_scale, 0.001) if pose != null else Vector3.INF


## Whether the Fit page may offer "Measure now": a headset on and tracked, and no scripted or driven stand-in moving the head. On the
## desktop there is nothing to measure (the camera is the avatar's own eye height), so it is off, and the saved height is never touched from there.
func can_measure() -> bool:
	if (drive_name != "" or not script_override.is_empty()) and _fault != "measure-drive":
		return false
	return head_tracked()


## "Measure now" from the Fit page: a short run that averages the head height while it is steady and tracked. Refused (and says why)
## unless a headset is on and tracking the head.
func measure_now() -> void:
	if not can_measure():
		measure.cancel()
		measure.result = "untracked"
		measure.note = "Measure needs your headset on and tracking. Nothing was changed."
		return
	measure.start()


func _measure_done() -> void:
	if measure.result == "ok" and wrist_fit != null and (bool(rig.get("xr_active")) or _fault == "measure-desktop"): # never from the desktop
		wrist_fit.set_height_cm(measure.cm)
		wrist_fit.flush()


func _process(dt: float) -> void:
	tracking = sample()
	if body == null:
		return
	_apply_scale()
	_fitted = true
	if measure.running and measure.tick(dt, measured_head(), can_measure()):
		_measure_done()
	var flags: int = tracking["flags"]
	var tracked := (1 if flags & PrimPose.FLAG_LEFT != 0 else 0) | (2 if flags & PrimPose.FLAG_RIGHT != 0 else 0)
	var lg: Transform3D = tracking["left"]
	var rg: Transform3D = tracking["right"]
	if wrist_fit != null and wrist_fit.active: # one cached boolean (false until a source other than Today's or an offset is set: then main's code runs unchanged); what the body is given is the grip frame after the source's geometry and the offsets; `tracking` (and what peers get as the head-and-hands record) stays the raw pose
		if tracked & 1 != 0:
			lg = wrist_fit.grip_for("left", wrist_pose("left", lg))
		if tracked & 2 != 0:
			rg = wrist_fit.grip_for("right", wrist_pose("right", rg))
	if fault_swap_hands:
		var tmp := lg
		lg = rg
		rg = tmp
	body.drive(tracking["head"], lg, rg, tracked, tracking["curls"])
	if chase != null and chase.current:
		var h: Transform3D = tracking["head"]
		var fwd := -h.basis.z
		fwd.y = 0.0
		fwd = fwd.normalized() if fwd.length_squared() > 0.01 else Vector3.FORWARD
		chase.global_position = Vector3(h.origin.x, h.origin.y - 0.1, h.origin.z) + fwd * 2.2
		chase.look_at(Vector3(h.origin.x, h.origin.y - 0.35, h.origin.z), Vector3.UP)
	_acc += dt
	if _acc >= 1.0 / SEND_HZ:
		_acc = fmod(_acc, 1.0 / SEND_HZ)
		_send()


func _send() -> void:
	if client == null or not ready_fn.call() or not body.ready_pose:
		return
	var snap: Dictionary = body.read_snapshot(seq)
	if fault_bone_order:
		var rots: Array = snap["rots"]
		rots.push_back(rots.pop_front())
	var bytes := Wire.encode(snap)
	seq = (seq + 1) & 0xffff
	var any := false
	for key in (manager.body_targets() if send_enabled else []):
		if client.send_datagram(key, Wire.CHANNEL, bytes, MAX_AGE_MS):
			sent_to[key] = int(sent_to.get(key, 0)) + 1
			any = true
	if any:
		sent += 1
	if log_path != "":
		_log(snap, bytes.size())


func _log(snap: Dictionary, size: int) -> void:
	var f := FileAccess.open(log_path, FileAccess.READ_WRITE if FileAccess.file_exists(log_path) else FileAccess.WRITE)
	f.seek_end()
	var bones := {}
	for n in ["Hips", "Head", "LeftHand", "RightHand", "LeftLowerArm", "RightLowerArm", "LeftFoot", "RightFoot"]:
		var tf: Transform3D = body.bone_global(n)
		bones[n] = [tf.origin.x, tf.origin.y, tf.origin.z]
	var rots_out := []
	for q in (snap["rots"] as Array):
		rots_out.append([q.x, q.y, q.z, q.w])
	f.store_line(JSON.stringify({"mono_us": PrimRt.mono_us(), "seq": snap["seq"], "size": size, "bones": bones,
		"curls": [body.shown_curl(0, 0), body.shown_curl(0, 1), body.shown_curl(0, 2), body.shown_curl(0, 3), body.shown_curl(0, 4),
			body.shown_curl(1, 0), body.shown_curl(1, 1), body.shown_curl(1, 2), body.shown_curl(1, 3), body.shown_curl(1, 4)],
		"want_curls": Array(tracking["curls"]), "rots": rots_out}))
	f.close()
