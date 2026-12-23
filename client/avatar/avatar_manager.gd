extends Node3D
const TestHook := preload("res://avatar/test_hook.gd")
## Draws every other member at the pose they publish. Owns its own `member/*/pose`
## subscription, so it survives scene hot reloads and works the same whoever started
## the daemon. An avatar is hidden when its pose stops arriving (STALE_S), when the
## daemon removes the record, when the member goes offline or leaves, and after a daemon
## reconnect until a new pose comes in.
##
## AV1 additions: remote members are Alicia (avatar.gd); the solved-body datagrams arrive here
## (channel body_wire.CHANNEL), are validated, and go to the member's avatar; this client says whether
## it is drawing avatars (`member/<me>/avatars`, 2 bytes: version 1, flag) and learns the same from
## everyone else, which is what the sender uses to decide who gets body datagrams (body_targets()).
## A floor collider on physics layer 2 gives the feet something to stand on.

const AvatarScript := preload("res://avatar/avatar.gd")
const Wire := preload("res://avatar/body_wire.gd")
const STALE_S := 2.0
const COLORS := [Color(1.0, 0.65, 0.15), Color(0.2, 0.85, 1.0), Color(0.85, 0.3, 0.95), Color(0.5, 1.0, 0.4)]

signal sample(key: String, head: Vector3) # for the model/verify: a pose arrived

var client: PrimClient
var me_fn: Callable # () -> own member key
var name_fn: Callable # (key) -> display name
var avatars := {} # key -> avatar
var sub := -1
var bad_records := 0
var received := 0
var stale_s := STALE_S
var drawing := true # this client is drawing avatars (published to everyone; senders skip us when false)
var sub_flag := -1
var peer_drawing := {} # member key -> bool, from `member/<id>/avatars`; absent = never said = no bodies
var body_rx := 0 # solved-body datagrams accepted
var body_bad := 0 # malformed, oversized or out-of-range ones dropped
var body_old := 0 # reordered/duplicate
var body_off := 0 # arrived while this client was not drawing (should stay 0: senders skip us)
var body_unknown := 0 # from a member with no avatar yet
var body_lost_sim := 0 # dropped by the test-only loss simulation
var fault_no_flag := TestHook.get_hook("PRIM_FAULT") == "no-flag"
var loss := 0.0 # PRIM_AVATAR_LOSS: test-only receive-side loss probability
var _rng := RandomNumberGenerator.new()
var body_log_path := "" # test hook: one JSON line per frame, per remote avatar (what is displayed)
var _flag_sent := -1 # what the daemon last showed us for our own flag record (-1 unknown)
var fault_flag_lost := TestHook.get_hook("PRIM_FAULT") in ["flag-lost", "flag-lost-noretry"]
var fault_no_retry := TestHook.get_hook("PRIM_FAULT") == "flag-lost-noretry" # what the old code did: no retry
var _flag_lost_done := false
const FLAG_BACKOFF_MIN := 1.0
const FLAG_BACKOFF_MAX := 30.0
var _flag_backoff := FLAG_BACKOFF_MIN # seconds between retries while the daemon has not shown our flag
var flag_attempts := 0 # writes attempted (a test reads it)
var flag_reject := false # test knob: refuse every write
var fault_flag_cache := TestHook.get_hook("PRIM_FAULT") == "flag-cache"
var _last_me := ""


func setup(c: PrimClient, me_callable: Callable, name_callable: Callable) -> void:
	client = c
	me_fn = me_callable
	name_fn = name_callable
	name = "Avatars"
	sub = client.subscribe("member/*/pose")
	sub_flag = client.subscribe("member/*/avatars")
	client.register_channel(Wire.CHANNEL)
	client.datagram_received.connect(_on_datagram)
	_add_floor()
	loss = TestHook.get_hook("PRIM_AVATAR_LOSS").to_float() if TestHook.get_hook("PRIM_AVATAR_LOSS") != "" else 0.0
	_rng.seed = TestHook.get_hook("PRIM_AVATAR_LOSS_SEED").to_int() if TestHook.get_hook("PRIM_AVATAR_LOSS_SEED") != "" else 1
	body_log_path = OS.get_environment("PRIM_AVATAR_BODY_LOG")
	client.state_value.connect(_on_value)
	client.state_removed.connect(_on_removed)
	client.state_reset.connect(_on_reset)
	client.member_event.connect(_on_member_event)


func _now() -> float:
	return Time.get_ticks_usec() / 1e6


func _add_floor() -> void:
	# The theater's floor has no collision; the feet need one. Layer 2 is what body.gd's placement casts at.
	var floor_body := StaticBody3D.new()
	floor_body.name = "AvatarFloor"
	floor_body.collision_layer = 2
	floor_body.collision_mask = 0
	var shape := CollisionShape3D.new()
	var box := BoxShape3D.new()
	box.size = Vector3(400.0, 0.2, 400.0)
	shape.shape = box
	shape.position = Vector3(0, -0.1, 0)
	floor_body.add_child(shape)
	add_child(floor_body)


## Is this client drawing avatars? Published as `member/<me>/avatars`; false hides every avatar and
## stops senders sending bodies here. Called on change, and each second as a refresh.
func set_drawing(on: bool) -> void:
	drawing = on
	_flag_backoff = FLAG_BACKOFF_MIN
	_flag_timer = FLAG_BACKOFF_MIN
	_publish_flag()


## The flag in the daemon is unknown again (own record removed, room reset or changed): ask afresh, soon.
func _flag_forget() -> void:
	if fault_flag_cache: # oracle fault: the old behaviour, the cached value outlives the record
		return
	_flag_sent = -1
	_flag_backoff = FLAG_BACKOFF_MIN
	_flag_timer = 0.0


## The flag counts as published only when the daemon hands our own record back (_on_flag); until then the
## once-a-second refresh in _process asks again, so a lost or rejected write heals by itself.
func _publish_flag() -> void:
	var want := 1 if drawing else 0
	if flag_reject: # test knob: every write is refused
		flag_attempts += 1
		return
	if fault_flag_lost and not _flag_lost_done: # oracle fault: the first write never reaches the daemon
		_flag_lost_done = true
		return
	if client.is_daemon_connected() and str(me_fn.call()) != "":
		flag_attempts += 1
		client.write_state("member", "avatars", false, false, PackedByteArray([1, want]))


## Members that said they draw avatars (and are not me): where the sender sends bodies.
func body_targets() -> Array:
	var out := []
	var me := str(me_fn.call())
	if fault_no_flag: # oracle fault: bodies go to everyone, flag or not
		for k in avatars:
			if k != me:
				out.append(k)
		return out
	for k in peer_drawing:
		if peer_drawing[k] and k != me:
			out.append(k)
	return out


func _on_flag(path: String, writer: String, value: PackedByteArray) -> void:
	var parts := path.split("/")
	if parts.size() != 3 or parts[0] != "member" or parts[2] != "avatars" or parts[1] != writer:
		return
	if writer == str(me_fn.call()):
		_flag_sent = value[1] if value.size() == 2 and value[0] == 1 else -1
		_flag_backoff = FLAG_BACKOFF_MIN
	if value.size() == 2 and value[0] == 1 and value[1] <= 1:
		peer_drawing[writer] = value[1] == 1
	else:
		peer_drawing.erase(writer) # unknown version: as if never said


func _on_datagram(from: String, channel: int, payload: PackedByteArray, age_ms: int) -> void:
	if channel != Wire.CHANNEL or from == str(me_fn.call()):
		return
	if not drawing:
		body_off += 1
		return
	if loss > 0.0 and _rng.randf() < loss:
		body_lost_sim += 1
		return
	if payload.size() > Wire.MAX_PAYLOAD:
		body_bad += 1
		return
	var snap := Wire.decode(payload)
	if snap.is_empty():
		body_bad += 1
		return
	var av = avatars.get(from)
	if av == null or av.body == null:
		body_unknown += 1
		return
	if av.push_body(_now(), age_ms / 1000.0, snap):
		body_rx += 1
	else:
		body_old += 1


func _on_value(s: int, path: String, writer: String, _live: bool, value: PackedByteArray) -> void:
	if s == sub_flag:
		_on_flag(path, writer, value)
		return
	if s != sub:
		return
	var parts := path.split("/")
	if parts.size() != 3 or parts[0] != "member" or parts[2] != "pose":
		return
	if writer == str(me_fn.call()):
		return
	var d: Dictionary = PrimPose.decode(value)
	if d.is_empty():
		bad_records += 1
		return
	received += 1
	var av = avatars.get(writer)
	if av == null and not drawing:
		sample.emit(writer, (d["head"] as Transform3D).origin) # the model's head track still wants it
		return
	if av == null:
		av = AvatarScript.new()
		av.setup(writer, COLORS[hash(writer) % COLORS.size()])
		avatars[writer] = av
		add_child(av)
	av.push(_now(), d)
	sample.emit(writer, (d["head"] as Transform3D).origin)


func _on_removed(s: int, path: String) -> void:
	if s == sub_flag:
		var fp := path.split("/")
		if fp.size() == 3:
			peer_drawing.erase(fp[1])
			if fp[1] == str(me_fn.call()):
				_flag_forget()
		return
	if s != sub:
		return
	var parts := path.split("/")
	if parts.size() == 3 and avatars.has(parts[1]):
		_drop(parts[1])


func _on_reset(s: int) -> void:
	if s == sub_flag:
		peer_drawing.clear()
		_flag_forget()
		return
	if s == sub:
		for k in avatars.keys():
			_drop(k)


func _on_member_event(key: String, what: String) -> void:
	if what in ["offline", "removed"] and avatars.has(key):
		_drop(key)


func _drop(key: String) -> void:
	var av = avatars.get(key)
	if av:
		av.queue_free()
		avatars.erase(key)


var _flag_timer := 0.0


func _process(dt: float) -> void:
	var now := _now()
	_flag_timer -= dt
	var me := str(me_fn.call())
	if me != _last_me: # joined, left or changed room
		_last_me = me
		_flag_forget()
	if _flag_timer <= 0.0 and me != "" and client.is_daemon_connected():
		_flag_timer = _flag_backoff
		# Minimised means not drawing (a later round may add an overlay-only mode); explicit set_drawing
		# calls (tests, --no-avatars) win while they stand.
		if (1 if drawing else 0) != _flag_sent and not (fault_no_retry and _flag_lost_done):
			_flag_backoff = minf(_flag_backoff * 2.0, FLAG_BACKOFF_MAX)
			_publish_flag()
		else:
			_flag_backoff = FLAG_BACKOFF_MIN
	if not drawing:
		for key in avatars:
			avatars[key].visible = false
		return
	for key in avatars:
		var av = avatars[key]
		var alive: bool = av.last_rx >= 0.0 and now - av.last_rx < stale_s
		av.visible = alive
		if alive:
			av.update(now)
			av.set_label(str(name_fn.call(key)) if str(name_fn.call(key)) != "" else key.left(6))
			if body_log_path != "" and av.body != null:
				_log_body(av)


## The head position the avatar is drawn at now, or null when it is not shown.
func head_position(key: String) -> Variant:
	var av = avatars.get(key)
	return av.head.global_position if av and av.visible else null


func visible_keys() -> Array:
	return avatars.keys().filter(func(k): return avatars[k].visible)


var _body_log: FileAccess


## Test hook (PRIM_AVATAR_BODY_LOG): what this client displays, per frame: mono stamp, source, the
## displayed bones in the room frame, every humanoid bone's local rotation, the shown finger curls.
func _log_body(av) -> void:
	if _body_log == null:
		_body_log = FileAccess.open(body_log_path, FileAccess.WRITE)
	var b = av.body
	var bones := {}
	for n in ["Hips", "Head", "LeftHand", "RightHand", "LeftLowerArm", "RightLowerArm", "LeftFoot", "RightFoot"]:
		var tf: Transform3D = b.bone_global(n)
		bones[n] = [tf.origin.x, tf.origin.y, tf.origin.z]
	var rots := []
	for i in Wire.N:
		var bi: int = b.bone_idx[i]
		var q: Quaternion = b._lpose(bi).basis.get_rotation_quaternion() if bi >= 0 else Quaternion.IDENTITY
		rots.append([q.x, q.y, q.z, q.w])
	var curls := []
	for h in 2:
		for f in 5:
			curls.append(b.shown_curl(h, f))
	_body_log.store_line(JSON.stringify({"mono_us": PrimRt.mono_us(), "key": av.key, "src": av.shown_source(),
		"seq": av.seq_newest, "bones": bones, "rots": rots, "curls": curls, "root": [b.global_position.x, b.global_position.y, b.global_position.z],
		"head_marker": [av.head.global_position.x, av.head.global_position.y, av.head.global_position.z],
		"rx": body_rx, "bad": body_bad, "old": body_old}))
	_body_log.flush()
