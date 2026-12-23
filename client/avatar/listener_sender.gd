extends Node
const TestHook := preload("res://avatar/test_hook.gd")
## Sends this client's head to `prim voice` on rt.sock once per rendered frame, so the ears
## turn with the head at head rate. (The 20 Hz `member/<me>/pose` record is for other
## people's screens; it is not what the listener hears through.) The head is the camera in
## room coordinates, the same frame as that record. PrimRt holds the daemon's tracking lease
## and reconnects by itself; without a voice process the poses are simply not wanted.
##
## Runs after everything that moves the camera (process_priority), so the pose is this
## frame's. PRIM_FAULT=freeze-listener sends the first pose forever (negative control for
## the V1 oracle).

var rt: PrimRt
var rig # main.gd: camera
var enabled := true
var frozen := TestHook.get_hook("PRIM_FAULT") == "freeze-listener"
## PRIM_FAULT=invert-listener-yaw sends the head turned the other way about the vertical axis
## (yaw negated; pitch, roll and position as they are). A turn of 0 or 180 degrees is its own
## inverse, so only a quarter turn tells it apart (V1 oracle, check C90).
var invert_yaw := TestHook.get_hook("PRIM_FAULT") == "invert-listener-yaw"
var _frozen_pose := Transform3D.IDENTITY
var _have_frozen := false
var sent := 0
var log_path := "" # test hook: append "<mono_us> <yaw_deg>" per sent pose


func setup(r, rt_socket: String) -> void:
	rig = r
	name = "ListenerSender"
	process_priority = 1000
	rt = PrimRt.new()
	rt.start(rt_socket, false)


func _process(_dt: float) -> void:
	if not enabled or rt == null or rig == null or rig.camera == null:
		return
	var head: Transform3D = rig.camera.global_transform
	if frozen:
		if not _have_frozen:
			_frozen_pose = head
			_have_frozen = true
		head = _frozen_pose
	if invert_yaw:
		var e := head.basis.get_euler()
		head.basis = Basis.from_euler(Vector3(e.x, -e.y, e.z))
	var t := PrimRt.mono_us()
	if rt.send_pose(head, t):
		sent += 1


func _exit_tree() -> void:
	if rt != null:
		rt.stop()
