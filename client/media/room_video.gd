extends Node
## The theater screen's video, kept on the same moment as everyone else's by prim-cowatch.
##
## Three parts. `PrimCowatch` (native, Rust) is the shared-playback machine on its own daemon
## connection; this node is its player: it turns the machine's commands (load, seek, pause,
## speed) into calls on libmpv-zero's `MPVPlayer`, and tells it every frame what the player
## is doing (`report`). The screen mesh found through the world's "prim_screen" group shows
## the `MPVTexture`; the film's sound comes from the world's two speakers (movie_speakers.gd), or
## plain stereo when the person turns that off.
## Person commands (`load_source`, `toggle`, `seek_to`, ...) go to the machine, never straight
## to the player, so a pause or seek from here reaches everyone including this player.
##
## Without the libmpv-zero extension or without a rendering device (headless) `available` is
## false and nothing starts: no capability record is advertised, so the room never expects
## this client to play.

signal changed
## The file the machine loaded (`token`) played to its end. Once per load: the video panel advances its queue on it.
signal ended(token: int, source: String)
## The room's queue turned an edit of ours down, or this room cannot hold one (`text` is for the person).
signal queue_notice(kind: String, text: String)

var session
var cowatch # PrimCowatch
var player # MPVPlayer
var tex # MPVTexture
var movie # MovieSpeakers (media/movie_speakers.gd): where the film's sound comes from
var available := false
var why_not := ""
var token := 0
var current_source := ""
var status_text := "Nothing loaded."
var notice_text := ""
var started_me := ""

var _load_pending := false
var _errored := false
var _finished := false
var _seek_target := -1.0
var _seek_issued_ms := 0
var _last_pos := 0.0
var _ended_token := -1
var _screen: Node
var _mat: StandardMaterial3D
var _shown := false
var _status_timer := 0.0
var last_report := {}
## What the machine told the player to do, counted by kind and logged with wall-clock time, so a
## test can say "no seeks and no speed changes happened in this window".
var cmd_counts := {}
var mpv_loads := 0 # loads handed to mpv (the film-end oracle checks this is one per entry per client)
var _loaded_frame := -1000 # the frame mpv said "file loaded" in, for this load
var cmd_log: Array = []
var last_age := 0.0
var last_now := {}
## Longest get_position_now call so far, microseconds (the call waits for mpv's core).
var pn_dur_max_us := 0
## Faults for the oracles (PRIM_VIDEO_FAULT): "no_correction" turns the drift correction off,
## "offset:S" also seeks S seconds past every target (so this screen runs S early, uncorrected),
## "ignore_load", "ignore_volume" and "no_ended" drop a load, a volume change and the `ended` signal (the video panel tests); "ignore_pause" drops pause requests from this client before they reach the machine,
## "truncate_off" treats every end of stream as a clean finish, "stale_sample" reports the
## position from mpv's frame-drained property queue instead of reading it at report time,
## "no_start_gate" lets the film start the moment the room says play, before its first picture, and
## "late_picture:S" keeps the screen from showing the video until S seconds after a load (a slow picture path,
## for the start oracle). They combine with a comma: "late_picture:3,no_start_gate".
## Read through the debug gate (TestHook): a shipped client never takes a fault from the environment.
var fault: String = preload("res://avatar/test_hook.gd").get_hook("PRIM_VIDEO_FAULT")
var fault_offset := 0.0

## A start waits for the first picture. After a load the player stays paused until mpv has its first frame
## (the video texture exists and the position is readable); only then does Play reach it, so the sound never
## runs ahead of a picture that is still coming over the network. `START_WAIT_MS` bounds the wait: a stream that
## never shows a picture (sound only, or broken video) starts anyway.
const START_WAIT_MS := 15000
const END_SETTLE_FRAMES := 3
const SOUND_ONLY_GRACE_MS := 2500
var _want_play := false # the machine's last set_paused(false)
var _start_gated := false # a load has not reached its first picture yet
var _gate_wait_ms := 0 # when play was first wanted while gated (0 = not yet)
var _gate_pos_ms := 0 # when the position first became readable
var _load_ms := 0


func setup(s) -> void:
	session = s
	if DisplayServer.get_name() == "headless" or RenderingServer.get_rendering_device() == null:
		why_not = "no rendering device (headless)"
	elif not ClassDB.class_exists("MPVPlayer") or not ClassDB.class_exists("MPVTexture"):
		why_not = "this build has no libmpv-zero video runtime"
	elif not ClassDB.class_exists("PrimCowatch"):
		why_not = "this build has no PrimCowatch"
	if why_not != "":
		status_text = "Video unavailable: " + why_not
		print("room-video: unavailable (%s)" % why_not)
		return
	available = true
	tex = ClassDB.instantiate("MPVTexture")
	player = ClassDB.instantiate("MPVPlayer")
	player.name = "MPVPlayer"
	player.output_texture = tex
	add_child(player)
	var out := AudioStreamPlayer.new()
	out.name = "ScreenAudio"
	out.bus = _media_bus()
	add_child(out)
	player.set_stereo_audio_target(player.get_path_to(out))
	player.set_direct_stereo(true)
	movie = preload("res://media/movie_speakers.gd").new()
	movie.name = "MovieSpeakers"
	add_child(movie)
	movie.setup(player, out)
	movie.changed.connect(func(): changed.emit())
	player.file_loaded.connect(_on_file_loaded)
	player.playback_error.connect(_on_error)
	# An end-of-file event that arrives while a load is pending belongs to the film being replaced.
	player.playback_finished.connect(func():
		if not _load_pending:
			_finished = true)
	cowatch = ClassDB.instantiate("PrimCowatch")
	cowatch.name = "PrimCowatch"
	add_child(cowatch)
	cowatch.player_cmd.connect(_on_cmd)
	cowatch.notice.connect(_on_notice)
	cowatch.stopped.connect(func(reason): notice_text = "Lost the room: " + reason; changed.emit())
	if fault == "no_correction" or fault.begins_with("offset:"):
		cowatch.set_fault_no_correction(true)
	if fault.begins_with("offset:"):
		fault_offset = float(fault.substr(7))
	if fault == "truncate_off":
		cowatch.set_fault_truncate_off(true)
	session.changed.connect(_session_changed)
	_session_changed()


func _session_changed() -> void:
	if not available:
		return
	if session.me != "" and session.lifecycle == "open" and started_me != session.me:
		started_me = session.me
		cowatch.start(session.socket, session.me)
		print("room-video: cowatch started as %s" % session.short(session.me))
	elif session.me == "" and started_me != "":
		started_me = ""
		cowatch.stop()
		player.stop()
		current_source = ""


# ---- person commands (the menu and the test driver call these) ----------------------

# ---- the room's queue (prim-cowatch, docs/VIDEO_QUEUE.md) -------------------------------------------

## Whether everyone sees the same film, in words (empty when all is well). The cowatch view says who
## shows another film and whether anyone orders the room's film (2026-12-23: the coordinator's arbiter
## is the only writer; a split room or a missing arbiter is shown, not hidden).
func sync_text() -> String:
	if not available or not cowatch.is_ready():
		return ""
	# Someone dropped (or just left): said first, by name, so the room can decide to wait for them.
	var people: String = session.people_notice() if session != null and session.has_method("people_notice") else ""
	if people != "":
		return people
	var v: Dictionary = cowatch.view()
	if bool(v.get("sync_ok", true)):
		return ""
	match str(v.get("sync_room", "ok")):
		"no_coordinator":
			return "Out of sync: no one is running the room's video"
		"coordinator_unresponsive":
			return "Out of sync: the room's host is not answering"
		"no_film_service":
			return "No one is running the queue (the room's host has no video service)"
		"taking_over":
			return "Reconnecting the room's video…"
	var diff: int = (v.get("sync_different", []) as Array).size()
	if diff > 0:
		return "%d %s a different video" % [diff, "person sees" if diff == 1 else "people see"]
	var gone: int = (v.get("sync_unreachable", []) as Array).size()
	if gone > 0:
		return "%d %s not reachable and may see something else" % [gone, "person is" if gone == 1 else "people are"]
	if str(v.get("sync_own", "ok")) == "failed":
		return "This video could not play here; the others go on"
	return ""


## The member that holds the playback authority understands the shared queue. Otherwise the panel keeps its own.
func queue_capable() -> bool:
	return available and cowatch.is_ready() and bool(cowatch.view().get("queue_capable", false))


func queue_stamp() -> int:
	return cowatch.queue_stamp() if available and cowatch.is_ready() else 0


func queue_view() -> Dictionary:
	return cowatch.queue_view() if available and cowatch.is_ready() else {}


func queue_add(url: String, next: bool, play: bool) -> void:
	if play and fault == "ignore_load":
		return # the seeded fault of the film oracle: the load never reaches the room
	cowatch.queue_add(url, next, play)


func queue_remove(id: int) -> void:
	cowatch.queue_remove(id)


func queue_move(id: int, after: int) -> void:
	cowatch.queue_move(id, after)


func queue_clear() -> void:
	cowatch.queue_clear()


func queue_play_at(id: int) -> void:
	if fault == "ignore_load":
		return
	cowatch.queue_play_at(id)


func queue_next() -> void:
	cowatch.queue_next()


func queue_previous() -> void:
	cowatch.queue_previous()


func queue_set_mode(repeat: int, shuffle: int) -> void:
	cowatch.queue_set_mode(repeat, shuffle)


func load_source(src: String) -> void:
	if _blocked("Load") or fault == "ignore_load":
		return
	cowatch.load_source(src)


func toggle() -> void:
	if fault == "ignore_pause" and not is_paused():
		return # the fault drops a pause, from the toggle as well
	if not _blocked("Play/Pause"):
		cowatch.user_toggle()


func play() -> void:
	if not _blocked("Play"):
		cowatch.user_play()


func pause() -> void:
	if fault != "ignore_pause" and not _blocked("Pause"):
		cowatch.user_pause()


func seek_to(t: float) -> void:
	if not _blocked("Seek"):
		cowatch.user_seek_to(t)


func seek_by(dt: float) -> void:
	if not _blocked("Seek"):
		cowatch.user_seek_by(dt)


## True (and the theater says why) when a person command cannot act right now. A press is never
## dropped silently: the status line of the Theater page and the notice carry the reason.
func _blocked(what: String) -> bool:
	var why := block_reason()
	if why == "":
		return false
	status_text = "%s did nothing: %s" % [what, why]
	notice_text = status_text
	print("room-video: ", status_text)
	changed.emit()
	return true


## Why a command cannot reach the shared player right now, or "" when it can.
func block_reason() -> String:
	if not available:
		return "video is unavailable here (%s)." % why_not
	if started_me == "":
		return "you are not in a room yet (one starts when Prim opens; try again in a moment)."
	if not cowatch.is_ready():
		return "the room has not answered yet; try again in a moment."
	return ""


## The bus all film sound plays on (stereo and speakers), so one slider scales it and nothing else.
func _media_bus() -> String:
	if AudioServer.get_bus_index("Media") < 0:
		AudioServer.add_bus()
		var i := AudioServer.bus_count - 1
		AudioServer.set_bus_name(i, "Media")
		AudioServer.set_bus_send(i, "Master")
	return "Media"


## Media volume in percent (100 = as recorded), from the voice and audio menu.
func set_media_volume(percent: float) -> void:
	var i := AudioServer.get_bus_index("Media")
	if i >= 0 and fault != "ignore_volume":
		AudioServer.set_bus_volume_db(i, linear_to_db(maxf(percent, 0.0) / 100.0))


## Film sound from the room's speakers (true) or plain stereo (false); saved for next time.
func set_spatial(on: bool) -> void:
	if available:
		movie.set_spatial(on)


func is_spatial() -> bool:
	return available and movie.spatial


func position_s() -> float:
	return _last_pos if available else 0.0


func duration_s() -> float:
	return player.get_duration() if available else 0.0


func is_paused() -> bool:
	return player.is_paused() if available else true


# ---- the machine's commands ---------------------------------------------------------

func _on_cmd(kind: String, a: Dictionary) -> void:
	cmd_counts[kind] = int(cmd_counts.get(kind, 0)) + 1
	cmd_log.append([Time.get_unix_time_from_system(), kind, str(a)])
	if cmd_log.size() > 200:
		cmd_log.pop_front()
	match kind:
		"load":
			token = int(a.token)
			current_source = a.source
			_load_pending = true
			_errored = false
			_finished = false
			_seek_target = -1.0
			mpv_loads += 1
			_start_gated = not fault.contains("no_start_gate")
			_load_ms = Time.get_ticks_msec()
			_want_play = false
			_gate_wait_ms = 0
			_gate_pos_ms = 0
			player.set_playback_speed(1.0)
			player.load(a.source)
			if fault == "double_load":
				mpv_loads += 1 # the seeded fault: the same file opened twice for one load
				player.load(a.source)
			player.set_paused(true)
			status_text = "Loading…"
		"seek":
			if _load_pending:
				return # the machine seeks again once the report says the file is loaded
			_seek_target = float(a.t) + fault_offset
			_seek_issued_ms = Time.get_ticks_msec()
			_finished = false
			player.seek(_seek_target)
		"set_paused":
			_want_play = not bool(a.paused)
			if _want_play and _start_gated:
				_gate_wait_ms = _gate_wait_ms if _gate_wait_ms > 0 else Time.get_ticks_msec()
				_try_open_start_gate()
			else:
				player.set_paused(bool(a.paused))
		"set_speed":
			player.set_playback_speed(float(a.speed))
		"stop":
			current_source = ""
			_want_play = false
			_start_gated = false
			_load_pending = false
			_seek_target = -1.0
			player.stop()
			status_text = "Nothing loaded."
	changed.emit()


## True once mpv has its first picture: the video texture is out and the position is readable, or (a film with
## no picture) the position has been readable for a moment and no texture came.
func _first_picture_ready() -> bool:
	if not player.has_method("get_position_now"):
		return true # a runtime that cannot say: start as before
	var n: Dictionary = player.get_position_now()
	var t := float(n.get("time_pos", NAN))
	if is_nan(t):
		t = float(n.get("audio_pts", NAN))
	if is_nan(t):
		return false
	var now := Time.get_ticks_msec()
	if _gate_pos_ms == 0:
		_gate_pos_ms = now
	if player.get_video_width() > 0:
		# The picture is on the screen too: the material is bound (a world with no screen has nothing to wait for).
		return _screen == null or not is_instance_valid(_screen) or _shown
	return now - _gate_pos_ms > SOUND_ONLY_GRACE_MS


## While gated and the room wants play: start the player when its first picture is there (or the wait ran out).
func _try_open_start_gate() -> void:
	if not _start_gated or _load_pending:
		return
	if not _want_play:
		return
	var waited := Time.get_ticks_msec() - _gate_wait_ms
	if _first_picture_ready() or waited > START_WAIT_MS:
		_start_gated = false
		if waited > START_WAIT_MS:
			print("room-video: no first picture after %d ms, starting anyway" % waited)
		player.set_paused(false)


func _on_file_loaded() -> void:
	_load_pending = false
	_loaded_frame = Engine.get_process_frames()
	player.set_paused(true) # the machine unpauses when the room is playing
	_show_screen()
	status_text = "Ready"
	changed.emit()


func _on_error(message: String) -> void:
	if fault == "truncate_off":
		_finished = true # the fault: a dropped stream looks like a clean end of file
		_load_pending = false
		return
	_errored = true
	_load_pending = false
	status_text = "Playback error: " + message
	changed.emit()


func _on_notice(kind: String, text: String) -> void:
	if kind == "queue_refused" or kind == "queue_unavailable":
		queue_notice.emit(kind, text)
		return
	notice_text = text
	print("room-video: notice %s %s" % [kind, text])
	changed.emit()


# ---- the report ----------------------------------------------------------------------

func _process(dt: float) -> void:
	if not available:
		return
	var st: Dictionary = player.get_playback_state()
	var now := Time.get_ticks_msec()
	var seeking: bool = false
	if _seek_target >= 0.0:
		# mpv's time-pos is stale until the seek lands; hold the target and call it a seek
		# for at least 150 ms (the `seeking` observation can lag the command).
		if now - _seek_issued_ms < 150 or st.get("seeking", false):
			seeking = true
		else:
			_seek_target = -1.0
	var pos: float = _seek_target if seeking else float(st.get("position", 0.0))
	last_age = 0.0
	var sample_us := 0 # CLOCK_MONOTONIC stamp of the read; 0 = unknown, no projection
	var unreadable := false # mpv has no position between a seek/load and the playback restart
	if not seeking and not bool(st.get("paused", true)) and st.get("loaded", false):
		# Read the position from mpv now, with the clock stamp taken in the same call, rather
		# than from the observed-property queue (drained once per rendered frame, so as old as
		# the frame period at low frame rates). "stale_sample" brings back the queued read for
		# the oracle's red run.
		if fault != "stale_sample" and player.has_method("get_position_now"):
			last_now = player.get_position_now()
			pn_dur_max_us = maxi(pn_dur_max_us, int(last_now.get("dur_us", 0)))
			# One mpv call: the audio position (what is heard), or the video position if mpv has none.
			var v := float(last_now.get("audio_pts", NAN))
			if is_nan(v):
				v = float(last_now.get("time_pos", NAN))
			if not is_nan(v):
				pos = v
				sample_us = int(last_now.get("t_us", 0))
			else:
				unreadable = true
	_last_pos = pos
	var state := "ready"
	if _load_pending or st.get("loading", false) and not st.get("loaded", false):
		state = "loading"
	elif _errored:
		state = "error"
	elif st.get("eof", false) or _finished:
		state = "ended"
	elif seeking or unreadable:
		# No position to report yet (a seek or load is in flight): say so rather than repeat the
		# stale pre-seek value, which the machine would read as drift and seek again.
		state = "seeking"
	elif st.get("buffering", false):
		state = "buffering"
	if state == "ended" and Engine.get_process_frames() - _loaded_frame < END_SETTLE_FRAMES and fault != "stale_end":
		# mpv's observed properties are drained once per frame: for a frame or two after "file loaded"
		# eof and the position can still be the previous film's. The machine is not told it ended.
		state = "ready"
	if state == "ended" and fault == "no_ended":
		state = "ready" # the seeded fault: the machine is never told the film ended
	var paused_now: bool = bool(st.get("paused", true))
	if _start_gated and _want_play and not _load_pending:
		_try_open_start_gate()
		if _start_gated:
			# Waiting for the first picture: the room is playing, this player is not yet. Say "buffering"
			# (the machine holds its corrections and seeks to the room's moment when the picture is there).
			state = "buffering"
			paused_now = false
	var dur: float = 0.0 if state == "loading" else float(st.get("duration", 0.0))
	last_report = {"token": token, "state": state, "position": pos, "duration": dur, "paused": paused_now}
	cowatch.report(token, state, pos, dur, paused_now, sample_us)
	if state == "ended" and token != _ended_token and current_source != "" and fault != "no_ended":
		_ended_token = token
		ended.emit(token, current_source)
	_status_timer -= dt
	if _status_timer <= 0.0:
		_status_timer = 0.25
		_find_screen()
		if current_source != "" and not _shown and not _load_pending:
			_show_screen() # the screen was not there (or not ready) when the file loaded: bind it as soon as it is
		if current_source != "":
			var v: Dictionary = cowatch.view()
			status_text = "%s  %.1f / %.1f s%s%s" % [
				"Paused" if st.get("paused", true) else "Playing", pos, dur,
				"" if not v.get("clock_ready", false) else "  sync %+.0f ms" % (float(v.get("drift_s", 0.0)) * 1000.0)
				if not is_nan(float(v.get("drift_s", NAN))) else "",
				("  (" + notice_text + ")") if notice_text != "" else ""]
		changed.emit()


# ---- the screen ----------------------------------------------------------------------

## The world that holds the screen is about to be freed: forget the screen now, so nothing touches the freed mesh in the
## quarter second before the next poll. (`_screen` is also checked with is_instance_valid wherever it is used.)
func world_replacing() -> void:
	_screen = null
	_shown = false
	if movie != null:
		movie.world_replacing()


## The new world is in the tree: bind to its screen and speakers at once (no wait for the poll).
func world_changed() -> void:
	_find_screen()
	if movie != null:
		movie.rescan()

func _find_screen() -> void:
	if _screen != null and not is_instance_valid(_screen):
		_screen = null
		_shown = false
	var s := get_tree().get_first_node_in_group("prim_screen")
	if s != _screen:
		_screen = s
		_shown = false
		if _screen != null and (current_source != "" or _mat != null):
			_show_screen()


func _show_screen() -> void:
	if fault.contains("late_picture:"):
		var late := float(fault.get_slice("late_picture:", 1).get_slice(",", 0))
		if Time.get_ticks_msec() - _load_ms < int(late * 1000.0):
			return
	if _screen == null:
		_find_screen()
	if _screen == null or not (_screen is MeshInstance3D):
		return
	if _mat == null:
		_mat = StandardMaterial3D.new()
		_mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
		_mat.albedo_texture = tex
		_mat.albedo_texture_force_srgb = true
	(_screen as MeshInstance3D).material_override = _mat
	var sl := _screen.get_node_or_null("ScreenLight") as AreaLight3D # a world that asks for a screen light (PrimWorld.add_screen_light)
	if sl != null:
		sl.area_texture = tex
	_shown = true


## Where the screen is in window pixels, for the oracles: the bounding rect of its four
## corners as the camera sees them, or an empty Rect2 when it is not in view.
func screen_rect(camera: Camera3D) -> Rect2:
	if _screen == null or not is_instance_valid(_screen) or not (_screen is MeshInstance3D):
		return Rect2()
	var mesh: Mesh = (_screen as MeshInstance3D).mesh
	var aabb := mesh.get_aabb()
	var xf: Transform3D = (_screen as Node3D).global_transform
	var lo := Vector2(INF, INF)
	var hi := Vector2(-INF, -INF)
	for sx in [0.0, 1.0]:
		for sy in [0.0, 1.0]:
			var p: Vector3 = xf * (aabb.position + Vector3(aabb.size.x * sx, aabb.size.y * sy, aabb.size.z * 0.5))
			if camera.is_position_behind(p):
				return Rect2()
			var q := camera.unproject_position(p)
			lo = Vector2(minf(lo.x, q.x), minf(lo.y, q.y))
			hi = Vector2(maxf(hi.x, q.x), maxf(hi.y, q.y))
	return Rect2(lo, hi - lo)
