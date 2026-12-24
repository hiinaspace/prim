extends Node3D
## The hand-data view (a debug view, local to this client, off by default): what the OpenXR runtime reports for each hand,
## drawn over the avatar's own hand, so a twisted wrist or a backwards thumb can be placed in the runtime's data or in
## Prim's retargeting at a glance.
##
##   runtime joints  a thin triad and a white dot at each of the 26 XR_EXT_hand_tracking joints the hand tracker reports
##                   (XRServer "/user/hand_tracker/<side>"), white lines along each finger. Drawn exactly where the runtime
##                   puts them: the origin's transform times the joint (its position times the world scale). Godot's axes
##                   for a joint: +Y along the bone toward the fingertip, +Z out of the palm side, so the nail is -Z
##                   (the OpenXR joint basis turned by Godot's bone adjustment: OpenXR -Z along, +Y the back of the hand).
##   avatar bones    a thick triad on the avatar's Hand bone and its 15 finger bones, yellow lines between them. The
##                   avatar's bones have the humanoid profile's axes (avatar/rig_normalize.gd): +Y along the bone, the
##                   fingers bend about +X toward +Z. So the two sets read the same way: where a runtime thumb's triad
##                   and the avatar's disagree, the difference is Prim's.
##   label           per hand, above it: where the joints come from (optical hand tracking, the controller (emulated),
##                   not tracked, or no hand tracker: the runtime gives none unless the Fit page's hand probe was on at
##                   start), how many joints are valid, which of the controller's touch sensors are on (the capsense
##                   Prim's thumb reads), the grip and trigger values, and the ten finger curls Prim drives the avatar with.
##   log             while on, once a second a `hand-view:` line with the same and the thumb joints' rotations relative to
##                   the wrist joint, runtime and avatar (degrees, Euler YXZ), for a report.
##
## Toggle: the Fit page's "Hand data view", F4 on the desktop, or both thumbsticks clicked and held for COMBO_HOLD_S.
## Nothing is built until it is first switched on.

const Body := preload("res://avatar/body.gd")
const TestHook := preload("res://avatar/test_hook.gd")

const LAYERS := Body.LOCAL_FIRST | Body.LOCAL_THIRD # the player's camera and the mirror's; never peers'
const COMBO_HOLD_S := 0.6
const BONES := ["Hand", "ThumbMetacarpal", "ThumbProximal", "ThumbDistal", "IndexProximal", "IndexIntermediate", "IndexDistal",
	"MiddleProximal", "MiddleIntermediate", "MiddleDistal", "RingProximal", "RingIntermediate", "RingDistal",
	"LittleProximal", "LittleIntermediate", "LittleDistal"]
## Runtime joint chains (XRHandTracker.HandJoint), wrist first: lines are drawn along them.
const CHAINS := [[1, 2, 3, 4, 5], [1, 6, 7, 8, 9, 10], [1, 11, 12, 13, 14, 15], [1, 16, 17, 18, 19, 20], [1, 21, 22, 23, 24, 25]]
const AVATAR_CHAINS := [[0, 1, 2, 3], [0, 4, 5, 6], [0, 7, 8, 9], [0, 10, 11, 12], [0, 13, 14, 15]]
const TOUCH := [["ax_touch", "A/X"], ["by_touch", "B/Y"], ["primary_touch", "stick"], ["trigger_touch", "trigger"]]
const LOG_EVERY_S := 1.0

var rig # main.gd: camera, hand_nodes (XRController3D; their parent is the XR origin)
var local_body # local_body.gd: body, scale_k
var on := false
var fault := "" # PRIM_FAULT, debug builds only: handview-stale (the joints are placed once and never again)
var log_lines: Array = []
var _built := false
var _joints := {} # side -> Array[Node3D] (26)
var _bones := {} # side -> {bone name -> Node3D}
var _labels := {} # side -> Label3D
var _lines: MeshInstance3D
var _mats: Array[StandardMaterial3D] = []
var _line_mat: StandardMaterial3D
var _combo_t := 0.0
var _combo_armed := true
var _log_t := 0.0
var _text := {"left": "", "right": ""}
var _placed_once := false


func setup(r, lb, debug_gate: bool) -> void:
	rig = r
	local_body = lb
	name = "HandView"
	process_priority = 1100 # after LocalBody (1000): this frame's solved bones
	fault = TestHook.get_hook("PRIM_FAULT", debug_gate)
	visible = false


func set_on(v: bool) -> void:
	on = v
	if fault == "handview-off": # oracle fault (debug builds): the switch says on, nothing is drawn
		visible = false
		return
	if on and not _built:
		_build()
	visible = on
	_placed_once = false
	_log_t = 0.0


func toggle() -> void:
	set_on(not on)


## One line for the Fit page.
func summary() -> String:
	if not on:
		return "Hand data view off (F4, or both sticks held)"
	return "L: %s   R: %s" % [_short("left"), _short("right")]


func _short(side: String) -> String:
	var t := _tracker(side)
	if t == null:
		return "no hand tracker (hand probe off at start)"
	return "%s, %d joints" % [source_name(t), _valid_joints(t)]


func label_text(side: String) -> String:
	return _text.get(side, "")


func joint_marker(side: String, j: int) -> Node3D:
	if not _joints.has(side) or j < 0 or j >= (_joints[side] as Array).size():
		return null
	return _joints[side][j]


func bone_marker(side: String, bone: String) -> Node3D:
	return (_bones.get(side, {}) as Dictionary).get(bone)


static func source_name(t: XRHandTracker) -> String:
	if not t.has_tracking_data:
		return "not tracked"
	match t.hand_tracking_source:
		XRHandTracker.HAND_TRACKING_SOURCE_UNOBSTRUCTED:
			return "optical hand tracking"
		XRHandTracker.HAND_TRACKING_SOURCE_CONTROLLER:
			return "controller (emulated)"
		XRHandTracker.HAND_TRACKING_SOURCE_NOT_TRACKED:
			return "not tracked"
	return "source unknown"


func _tracker(side: String) -> XRHandTracker:
	return XRServer.get_tracker(StringName("/user/hand_tracker/" + side)) as XRHandTracker


static func _valid_joints(t: XRHandTracker) -> int:
	if t == null or not t.has_tracking_data:
		return 0
	var n := 0
	for j in XRHandTracker.HAND_JOINT_MAX:
		if int(t.get_hand_joint_flags(j)) & XRHandTracker.HAND_JOINT_FLAG_POSITION_VALID != 0:
			n += 1
	return n


# ---- input: the toggle combo and F4 ----------------------------------------------------------------

func _process(dt: float) -> void:
	_combo(dt)
	if on:
		_update()
		_log_t -= dt
		if _log_t <= 0.0:
			_log_t = LOG_EVERY_S
			_log_once()


func _combo(dt: float) -> void:
	if rig == null:
		return
	var both := true
	for side in ["left", "right"]:
		var n: XRController3D = rig.hand_nodes.get(side)
		both = both and n != null and n.is_button_pressed("primary_click")
	if not both:
		_combo_t = 0.0
		_combo_armed = true
		return
	_combo_t += dt
	if _combo_armed and _combo_t >= COMBO_HOLD_S:
		_combo_armed = false # once per hold
		toggle()


func _unhandled_key_input(ev: InputEvent) -> void:
	if get_tree().get_nodes_in_group("menu_open").size() > 0:
		return
	if ev is InputEventKey and ev.pressed and not ev.echo and ev.keycode == KEY_F4:
		toggle()


# ---- drawing -----------------------------------------------------------------------------------------

func _mat(c: Color) -> StandardMaterial3D:
	var m := StandardMaterial3D.new()
	m.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	m.albedo_color = c
	m.no_depth_test = true
	m.render_priority = 101
	m.vertex_color_use_as_albedo = false
	return m


func _build() -> void:
	_built = true
	for c in [Color(1, 0.15, 0.15), Color(0.2, 1, 0.2), Color(0.3, 0.45, 1), Color(1, 1, 1)]:
		_mats.append(_mat(c))
	_line_mat = _mat(Color.WHITE)
	_line_mat.vertex_color_use_as_albedo = true
	for side in ["left", "right"]:
		var js: Array[Node3D] = []
		for j in XRHandTracker.HAND_JOINT_MAX:
			js.append(_triad("Joint_%s_%d" % [side, j], 0.012, 0.0012, true))
		_joints[side] = js
		var bs := {}
		for b in BONES:
			bs[b] = _triad("Bone_%s_%s" % [side, b], 0.02, 0.0025, false)
		_bones[side] = bs
		var l := Label3D.new()
		l.name = "Label_" + side
		l.billboard = BaseMaterial3D.BILLBOARD_ENABLED
		l.no_depth_test = true
		l.render_priority = 102
		l.font_size = 28
		l.outline_size = 8
		l.pixel_size = 0.0006
		l.horizontal_alignment = HORIZONTAL_ALIGNMENT_LEFT
		l.layers = LAYERS
		l.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
		add_child(l)
		_labels[side] = l
	_lines = MeshInstance3D.new()
	_lines.name = "Lines"
	_lines.mesh = ImmediateMesh.new()
	_lines.material_override = _line_mat
	_lines.layers = LAYERS
	_lines.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	add_child(_lines)


func _triad(n: String, ln: float, th: float, dot: bool) -> Node3D:
	var t := Node3D.new()
	t.name = n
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
		m.material_override = _mats[k]
		m.layers = LAYERS
		m.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
		t.add_child(m)
	if dot:
		var s := MeshInstance3D.new()
		var sm := SphereMesh.new()
		sm.radius = th * 1.6
		sm.height = th * 3.2
		sm.radial_segments = 6
		sm.rings = 3
		s.mesh = sm
		s.material_override = _mats[3]
		s.layers = LAYERS
		s.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
		t.add_child(s)
	add_child(t)
	return t


## The world transform of runtime joint `j`: the XR origin times the joint, its position times the world scale.
func joint_world(side: String, t: XRHandTracker, j: int) -> Transform3D:
	var n: XRController3D = rig.hand_nodes.get(side) if rig != null else null
	var o: Transform3D = (n.get_parent() as Node3D).global_transform if n != null and n.get_parent() is Node3D else Transform3D.IDENTITY
	var jt := t.get_hand_joint_transform(j)
	return o * Transform3D(jt.basis, jt.origin * XRServer.world_scale)


func _update() -> void:
	var k: float = local_body.scale_k if local_body != null else 1.0
	var im := _lines.mesh as ImmediateMesh
	im.clear_surfaces()
	var segs: Array = [] # [a, b, color]
	var body = local_body.body if local_body != null else null
	var body_ok: bool = body != null and body.skeleton != null and body.ready_pose
	for side in ["left", "right"]:
		var t := _tracker(side)
		var have := t != null and t.has_tracking_data
		var pts := {}
		var stale := fault == "handview-stale" and _placed_once
		for j in XRHandTracker.HAND_JOINT_MAX:
			var m: Node3D = _joints[side][j]
			var valid := have and int(t.get_hand_joint_flags(j)) & XRHandTracker.HAND_JOINT_FLAG_POSITION_VALID != 0
			m.visible = valid
			if valid:
				var w := joint_world(side, t, j)
				pts[j] = w.origin
				if not stale:
					m.global_transform = Transform3D(w.basis.orthonormalized().scaled(Vector3.ONE * k), w.origin)
		for ch in CHAINS:
			for i in range(1, ch.size()):
				if pts.has(ch[i - 1]) and pts.has(ch[i]):
					segs.append([pts[ch[i - 1]], pts[ch[i]], Color.WHITE])
		var bp := []
		for b in BONES:
			var bm: Node3D = _bones[side][b]
			var ok: bool = body_ok and body.skeleton.find_bone(side.capitalize() + b) >= 0
			bm.visible = ok
			if ok:
				var tf: Transform3D = body.bone_global(side.capitalize() + b)
				bm.global_transform = Transform3D(tf.basis.orthonormalized().scaled(Vector3.ONE * k), tf.origin)
				bp.append(tf.origin)
			else:
				bp.append(null)
		for ch in AVATAR_CHAINS:
			for i in range(1, ch.size()):
				if bp[ch[i - 1]] != null and bp[ch[i]] != null:
					segs.append([bp[ch[i - 1]], bp[ch[i]], Color(1, 0.85, 0.1)])
		_text[side] = _label_for(side, t)
		var lab: Label3D = _labels[side]
		lab.text = _text[side]
		lab.pixel_size = 0.0006 * k
		var anchor: Vector3 = bp[0] if bp[0] != null else (pts.get(1, Vector3.ZERO) as Vector3)
		lab.global_position = anchor + Vector3(0, 0.09 * k, 0)
		lab.visible = true
	_placed_once = true
	if segs.is_empty():
		return
	im.surface_begin(Mesh.PRIMITIVE_LINES)
	for s in segs:
		im.surface_set_color(s[2])
		im.surface_add_vertex(s[0])
		im.surface_set_color(s[2])
		im.surface_add_vertex(s[1])
	im.surface_end()


func _label_for(side: String, t: XRHandTracker) -> String:
	var lines := []
	var head := "Left" if side == "left" else "Right"
	if t == null:
		lines.append("%s: no hand tracker (turn on the Fit page's hand probe and restart)" % head)
	else:
		lines.append("%s joints: %s, %d/26" % [head, source_name(t), _valid_joints(t)])
	var n: XRController3D = rig.hand_nodes.get(side) if rig != null else null
	if n != null and n.get_has_tracking_data():
		var on_t := []
		for p in TOUCH:
			if n.is_button_pressed(p[0]):
				on_t.append(p[1])
		lines.append("touch: %s   grip %.2f  trigger %.2f" % [", ".join(on_t) if not on_t.is_empty() else "none", n.get_float("grip"), n.get_float("trigger")])
	else:
		lines.append("controller: no pose")
	var body = local_body.body if local_body != null else null
	if body != null and body.finger_mod != null:
		var c: PackedFloat32Array = body.finger_mod.curls
		var o := 0 if side == "left" else 5
		lines.append("Prim curls T %.2f I %.2f M %.2f R %.2f L %.2f" % [c[o], c[o + 1], c[o + 2], c[o + 3], c[o + 4]])
	return "\n".join(lines)


# ---- the log -----------------------------------------------------------------------------------------

static func _euler(b: Basis) -> String:
	var e := b.orthonormalized().get_euler(EULER_ORDER_YXZ)
	return "%.0f,%.0f,%.0f" % [rad_to_deg(e.x), rad_to_deg(e.y), rad_to_deg(e.z)]


func _log_once() -> void:
	var parts := []
	var body = local_body.body if local_body != null else null
	for side in ["left", "right"]:
		var t := _tracker(side)
		var s := "%s=[%s" % [side, _text[side].replace("\n", " | ")]
		if t != null and t.has_tracking_data:
			var wb := t.get_hand_joint_transform(XRHandTracker.HAND_JOINT_WRIST).basis.orthonormalized()
			var th := []
			for j in [XRHandTracker.HAND_JOINT_THUMB_METACARPAL, XRHandTracker.HAND_JOINT_THUMB_PHALANX_PROXIMAL, XRHandTracker.HAND_JOINT_THUMB_PHALANX_DISTAL]:
				th.append(_euler(wb.inverse() * t.get_hand_joint_transform(j).basis))
			s += " | runtime thumb vs wrist " + " ".join(th)
		if body != null and body.skeleton != null and body.ready_pose:
			var hb: Basis = body.bone_global(side.capitalize() + "Hand").basis.orthonormalized()
			var ab := []
			for b in ["ThumbMetacarpal", "ThumbProximal", "ThumbDistal"]:
				ab.append(_euler(hb.inverse() * body.bone_global(side.capitalize() + b).basis))
			s += " | avatar thumb vs hand " + " ".join(ab)
		parts.append(s + "]")
	var line := "hand-view: " + " ".join(parts)
	log_lines.append(line)
	if log_lines.size() > 20:
		log_lines.pop_front()
	print(line)
