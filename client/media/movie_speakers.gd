extends Node
const TestHook := preload("res://avatar/test_hook.gd")
## The film's sound from the two speakers marked in the theater world (round M1).
##
## `PrimMovieSpeakers` (native, Rust) is a node libmpv-zero's `MPVPlayer` drives as its stereo
## audio target; it renders the film's left and right channels as point sources at the world's
## `prim_speaker` nodes, heard from the local camera (the XR head in VR), through prim-hrtf. This
## node tells it every frame where those are, and owns the one setting: spatial (default) or
## "direct stereo", the film's channels straight to the ears as before M1. The direct path is
## `direct_out`, the plain AudioStreamPlayer room_video.gd already made.
##
## Without the native node, or without two speakers in the world, the sound is direct stereo and
## `note` says why.

signal changed

const SETTINGS := "user://audio.cfg"

var player # MPVPlayer
var direct_out: Node
var speakers # PrimMovieSpeakers or null
var available := false
var spatial := true
var note := ""
## The mode actually playing: spatial setting and a world with two speakers.
var active_spatial := false
var left_pos := Vector3.ZERO
var right_pos := Vector3.ZERO
var _have_world := false
var _scan_t := 0.0
var _warned := {}
## PRIM_MOVIE_AUDIO=direct|spatial overrides the saved setting for a run (tests); not saved.
var _forced := OS.get_environment("PRIM_MOVIE_AUDIO")


func setup(p, out: Node) -> void:
	player = p
	direct_out = out
	available = ClassDB.class_exists("PrimMovieSpeakers")
	if not available:
		note = "this build has no spatial movie sound"
		print("movie-speakers: unavailable (%s)" % note)
		_apply()
		return
	speakers = ClassDB.instantiate("PrimMovieSpeakers")
	speakers.name = "PrimMovieSpeakers"
	add_child(speakers)
	var fault := TestHook.get_hook("PRIM_MOVIE_FAULT")
	if fault != "":
		speakers.set_fault(fault)
		print("movie-speakers: fault %s" % fault)
	spatial = _load_setting()
	if _forced != "":
		spatial = _forced != "direct"
	_apply()


func set_spatial(on: bool) -> void:
	if spatial == on:
		return
	spatial = on
	_save_setting()
	_apply()


func _load_setting() -> bool:
	var cf := ConfigFile.new()
	if cf.load(SETTINGS) != OK:
		return true
	return bool(cf.get_value("movie", "spatial", true))


func _save_setting() -> void:
	if _forced != "":
		return
	var cf := ConfigFile.new()
	cf.load(SETTINGS)
	cf.set_value("movie", "spatial", spatial)
	cf.save(SETTINGS)


## Point the player's stereo target at whichever path is wanted. MPVPlayer stops the old target
## and starts the new one inside one audio transaction, so the film's channels stay aligned.
func _apply() -> void:
	var want := available and spatial and _have_world
	var target: Node = speakers if want else direct_out
	if target != _applied_to:
		_applied_to = target
		player.set_stereo_audio_target(player.get_path_to(target))
	active_spatial = want
	if not available:
		note = "this build has no spatial movie sound"
	elif not spatial:
		note = "direct stereo"
	elif not _have_world:
		note = "no speakers in this world: direct stereo"
	else:
		note = ""
	print("movie-speakers: %s%s" % ["spatial" if want else "direct stereo", (" (" + note + ")") if note != "" else ""])
	changed.emit()


var _applied_to: Node


func _process(dt: float) -> void:
	if not available:
		return
	_scan_t -= dt
	if _scan_t <= 0.0:
		_scan_t = 0.5
		_scan()
	if not active_spatial:
		return
	var cam := _camera()
	if cam == null:
		return
	speakers.set_scene(left_pos, right_pos, cam.global_transform)


## The old world's speakers are about to be freed: until the new world is scanned there are none.
func world_replacing() -> void:
	if _have_world:
		_have_world = false
		_apply()


func rescan() -> void:
	_scan_t = 0.5
	_scan()


## The world's speakers: nodes in group prim_speaker, `channel` left or right in their markup.
func _scan() -> void:
	var l: Node3D
	var r: Node3D
	for n in get_tree().get_nodes_in_group("prim_speaker"):
		var m = n.get_meta("prim_world") if n.has_meta("prim_world") else null
		var ch := str(m.get("channel", "")) if m is Dictionary else ""
		if ch == "left" and n is Node3D:
			if l == null:
				l = n
			else:
				_warn_duplicate(ch, n)
		elif ch == "right" and n is Node3D:
			if r == null:
				r = n
			else:
				_warn_duplicate(ch, n)
	var have := l != null and r != null
	if have:
		left_pos = l.global_position
		right_pos = r.global_position
	if have != _have_world:
		_have_world = have
		_apply()


## Two nodes tagged with the same channel: the first one found is used. Say so once per node.
func _warn_duplicate(ch: String, n: Node) -> void:
	if _warned.has(n.get_instance_id()):
		return
	_warned[n.get_instance_id()] = true
	var msg := "movie-speakers: two speakers are tagged channel %s; using the first found, ignoring %s" % [ch, n.get_path()]
	push_warning(msg)
	print(msg)


## The listener: the local camera, which is the XR head in VR.
func _camera() -> Camera3D:
	var main := get_parent().get_parent()
	if main != null and main.get("camera") is Camera3D:
		return main.camera
	return get_viewport().get_camera_3d()


## For the oracles: what the audio side believes.
func stats() -> Dictionary:
	if speakers == null:
		return {"available": false}
	var d: Dictionary = speakers.get_stats()
	d["available"] = true
	d["active_spatial"] = active_spatial
	d["spatial_setting"] = spatial
	return d
