extends Node3D
const TestHook := preload("res://avatar/test_hook.gd")
## One remote member, drawn as Alicia. Two inputs, each its own stream (avatar_manager.gd feeds both):
##
##  * the head-and-hands live record (`member/<id>/pose`, 64 B, 20 Hz, always on): `push()`. It places
##    three plain markers (head, left, right) 100 ms in the past, interpolated, so everything that
##    wants "where is this person" (voice seats, the C2 and V1 oracles, the name tag) keeps working.
##  * the solved body (body_wire.gd datagrams): `push_body()`. While they keep arriving the bones are
##    applied as sent, interpolated between snapshots drawn BODY_BUFFER behind the newest. When they stop
##    for BODY_STALE_S (or never started: an older client, a peer that does not send, loss), the avatar
##    does NOT freeze on the last one: it falls back to posing itself with its own IK from the head
##    and hands record (fingers relaxed), and returns to the stream when snapshots resume.
##    The fallback is IK rather than a rest pose because the record is always there and a body that
##    follows the head and hands reads as a person; a rest pose would stand still while its head walked off.
##
## Left and right are the person's own: facing them, their left hand is on your right.

const Wire := preload("res://avatar/body_wire.gd")
const Body := preload("res://avatar/body.gd")

const BUFFER_S := 0.10 # the record's interpolation delay (as C2)
const BODY_BUFFER_S := 0.12 # the body stream's: two packets at 20 Hz plus a little
const BODY_STALE_S := 0.5 # no snapshot this long: fall back to IK
const KEEP := 12
const BODY_KEEP := 16
const JUMP_M := 1.5 # a root move between snapshots larger than this is a teleport, not motion

var key := ""
var head: Node3D
var left: Node3D
var right: Node3D
var label: Label3D
var body # body.gd
var samples: Array = [] # head-and-hands record: {t, head, left, right, flags, seq}; t = arrival, seconds
var body_samples: Array = [] # {t, snap}; t = arrival minus the datagram's reported age
var last_rx := -1.0
var last_body_rx := -1.0
var flags := 0
var snapshot_shown := false
var seq_newest := -1
var body_rx := 0
var body_old := 0
var failed := false
var fault_keep_seq := TestHook.get_hook("PRIM_FAULT") == "keep-seq" # oracle fault: the baseline survives a gap
var fault_nointerp := TestHook.get_hook("PRIM_FAULT") == "nointerp"
var fault_mirror := TestHook.get_hook("PRIM_FAULT") == "mirror-x"
## PRIM_FAULT=stale-forever: a snapshot never expires (the fallback never happens).
var fault_stale_forever := TestHook.get_hook("PRIM_FAULT") == "stale-forever"


func setup(member_key: String, _color: Color) -> void:
	key = member_key
	name = "Avatar_" + key.left(8)
	head = Node3D.new()
	head.name = "Head"
	left = Node3D.new()
	left.name = "LeftHand"
	right = Node3D.new()
	right.name = "RightHand"
	for n in [head, left, right]:
		add_child(n)
	label = Label3D.new()
	label.billboard = BaseMaterial3D.BILLBOARD_ENABLED
	label.no_depth_test = true
	label.pixel_size = 0.003
	label.font_size = 48
	label.outline_size = 10
	label.layers = Body.REMOTE
	label.position = Vector3(0, 0.34, 0)
	head.add_child(label)
	body = preload("res://avatar/local_avatar.gd").body_for(false, 1.6, preload("res://avatar/local_avatar.gd").choice()["remote"])
	if body == null:
		failed = true
		push_error("avatar: no avatar loaded: %s" % preload("res://avatar/alicia_loader.gd").last_error)
	else:
		body.name = "Body"
		add_child(body)
		body.mirror_lr = TestHook.get_hook("PRIM_FAULT") == "mirror-lr"
	visible = false


## The head-and-hands record (PrimPose.decode result), at arrival time `now`.
func push(now: float, decoded: Dictionary) -> void:
	var s := {"t": now, "head": decoded["head"], "left": decoded["left"],
		"right": decoded["right"], "flags": decoded["flags"], "seq": decoded["seq"]}
	if fault_mirror:
		for part in ["head", "left", "right"]:
			s[part] = _mirror_x(s[part])
	samples.append(s)
	if samples.size() > KEEP:
		samples.pop_front()
	last_rx = now


## A decoded solved-body datagram (Wire.decode), `age_s` after the sender made it, arriving at `now`.
## Returns false when it is older than one already taken (reordered or duplicated: dropped).
func push_body(now: float, age_s: float, snap: Dictionary) -> bool:
	# The sequence baseline only means something while snapshots are flowing. After a gap (the receiver was in
	# record fallback, or not drawing) the sender's counter may have moved on by more than half the u16 window,
	# and a valid new packet would look "older": take the first packet after BODY_STALE_S unconditionally.
	if last_body_rx >= 0.0 and now - last_body_rx >= BODY_STALE_S and not fault_keep_seq:
		seq_newest = -1
	if seq_newest >= 0 and not Wire.seq_newer(snap["seq"], seq_newest):
		body_old += 1
		return false
	seq_newest = snap["seq"]
	body_rx += 1
	var t := now - clampf(age_s, 0.0, 1.0)
	if not body_samples.is_empty() and t <= body_samples[body_samples.size() - 1]["t"]:
		t = body_samples[body_samples.size() - 1]["t"] + 1e-4 # keep the timeline increasing
	body_samples.append({"t": t, "snap": snap})
	if body_samples.size() > BODY_KEEP:
		body_samples.pop_front()
	last_body_rx = now
	return true


func _mirror_x(t: Transform3D) -> Transform3D:
	var m := Transform3D(Basis(Vector3(-1, 0, 0), Vector3(0, 1, 0), Vector3(0, 0, 1)), Vector3.ZERO)
	return m * t * m


static func _bracket(arr: Array, at: float) -> Array:
	## [a, b, w] around time `at`; holds the newest/oldest outside the buffer.
	var a: Dictionary = arr[0]
	var b: Dictionary = arr[arr.size() - 1]
	if at >= b["t"]:
		return [b, b, 0.0]
	if at < a["t"]:
		return [a, a, 0.0]
	for i in range(arr.size() - 1):
		if arr[i]["t"] <= at and at < arr[i + 1]["t"]:
			var w := clampf((at - arr[i]["t"]) / maxf(arr[i + 1]["t"] - arr[i]["t"], 1e-4), 0.0, 1.0)
			return [arr[i], arr[i + 1], w]
	return [b, b, 0.0]


func update(now: float) -> void:
	_update_markers(now)
	if body == null:
		return
	var fresh := last_body_rx >= 0.0 and (fault_stale_forever or now - last_body_rx < BODY_STALE_S)
	if fresh and not body_samples.is_empty():
		var br := _bracket(body_samples, now - BODY_BUFFER_S)
		var s := _lerp_snap(br[0]["snap"], br[1]["snap"], br[2])
		var jump: bool = not snapshot_shown or (br[0]["snap"]["root_pos"] as Vector3).distance_to(br[1]["snap"]["root_pos"]) > JUMP_M
		body.apply_snapshot(s, jump)
		snapshot_shown = true
	elif not samples.is_empty():
		if snapshot_shown or body.mode != Body.Mode.IK:
			body.set_mode(Body.Mode.IK)
			snapshot_shown = false
		var tracked := (1 if flags & PrimPose.FLAG_LEFT != 0 else 0) | (2 if flags & PrimPose.FLAG_RIGHT != 0 else 0)
		body.drive(head.global_transform, left.global_transform, right.global_transform, tracked, body.rest_curls)


func _update_markers(now: float) -> void:
	if samples.is_empty():
		return
	var at := now - BUFFER_S
	if fault_nointerp:
		at = INF
	var br := _bracket(samples, at)
	var a: Dictionary = br[0]
	var b: Dictionary = br[1]
	var w: float = br[2]
	head.transform = (a["head"] as Transform3D).interpolate_with(b["head"], w)
	left.transform = (a["left"] as Transform3D).interpolate_with(b["left"], w)
	right.transform = (a["right"] as Transform3D).interpolate_with(b["right"], w)
	flags = a["flags"] if w < 0.5 else b["flags"]
	left.visible = flags & PrimPose.FLAG_LEFT != 0
	right.visible = flags & PrimPose.FLAG_RIGHT != 0


static func _lerp_snap(a: Dictionary, b: Dictionary, w: float) -> Dictionary:
	if w <= 0.0 or a == b:
		return a
	if (a["root_pos"] as Vector3).distance_to(b["root_pos"]) > JUMP_M:
		return b if w >= 0.5 else a
	var rots: Array = []
	var ra: Array = a["rots"]
	var rb: Array = b["rots"]
	rots.resize(Wire.N)
	for i in Wire.N:
		rots[i] = (ra[i] as Quaternion).slerp(rb[i], w)
	return {"seq": b["seq"], "scale": lerpf(a["scale"], b["scale"], w),
		"root_pos": (a["root_pos"] as Vector3).lerp(b["root_pos"], w),
		"root_rot": (a["root_rot"] as Quaternion).slerp(b["root_rot"], w),
		"hips_pos": (a["hips_pos"] as Vector3).lerp(b["hips_pos"], w), "rots": rots}


func set_label(text: String) -> void:
	if label.text != text:
		label.text = text


## Where the body is drawn from: "snapshot" while the solved body is arriving, else "ik".
func shown_source() -> String:
	return "snapshot" if snapshot_shown else "ik"
