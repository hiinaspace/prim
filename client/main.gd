extends Node3D
const TestHook := preload("res://avatar/test_hook.gd")
const SpawnSlots := preload("res://room/spawn_slots.gd")
## Loop room shell: owns the daemon connection (PrimClient), the shared room model, hot
## reload of res://room/*, VR/desktop view setup, and the --verify oracles.
##
## User args (after `--`): --socket PATH  --desktop  --require-xr (exit 3 instead of falling back to the desktop when OpenXR fails)  --verify  --hold SECS
##   --name DISPLAY_NAME  (C1) --role host|guest|forged|replay|expired --test-dir DIR
##   --report FILE  --screenshot FILE  --walk SECS (desktop: strafe left/right, for tests)
## Env: PRIM_SOCKET, PRIM_EVENT_LOG (JSONL event sink), PRIM_FAULT (views1: attach the
##   eye probe to a mono viewport, which must trip "render views == scene views").

const ROOM_DIR := "res://room"
const VIEW_SCRIPT := "res://room/room_view.gd"

## What the daemon says, kept across hot reloads.
class RoomModel:
	extends RefCounted
	var me := ""
	var lifecycle := "dead"
	var coordinator := ""
	var members := {} # key -> {online, connected}
	var names := {} # key -> display name
	var poses := {} # key -> {pos: Vector3, yaw: float, n: int, recv_ms: int}
	var pose_log := {} # key -> Array of [recv_ms, Vector3]
	var connected := false
	var joining := false # a join is in flight: the room is not dead, it is not here yet
	var reloads := 0

	func short(key: String) -> String:
		return key.left(6)

	func roster_text() -> String:
		if joining and lifecycle != "open":
			return "PRIM loop  |  daemon %s  |  joining the room..." % ("up" if connected else "DOWN")
		var lines := ["PRIM loop  |  daemon %s  |  room %s" % [
			"up" if connected else "DOWN", lifecycle]]
		lines.append("members: %d" % members.size())
		for key in members:
			var label: String = names.get(key, "")
			var tag := " (you)" if key == me else ""
			var m: Dictionary = members[key]
			lines.append("  %s %s%s  %s" % [short(key), label, tag,
				"online" if m.get("online", false) else "offline"])
		return "\n".join(lines)

	func remote_keys() -> Array:
		return members.keys().filter(func(k): return k != me)


var args := {}
var want_xr := true
var client: PrimClient
var model := RoomModel.new()
var view: Node3D
var camera: Camera3D
var xr_camera: XRCamera3D
var mover: Node # desktop_move.gd, desktop only
var xr_active := false
var xrprobe: XRProbe
var probe_vp: SubViewport
var session # RoomSession (net/room_session.gd): host/join/invite/identity/profile
var menu # RoomMenu (ui/room_menu.gd)
var xr_move # XrMove (xr_move.gd): sticks walk and snap-turn, headset only
var world_sync # WorldSync (world/world_sync.gd): the room's current world
var video # RoomVideo (media/room_video.gd): the screen's video, kept in step by prim-cowatch
var video_panel # PanelHost (media/video_panel/panel_host.gd): the player panel in the room, when there is a screen
var avatars # AvatarManager (avatar/avatar_manager.gd): remote members' heads and hands
var mouth # Mouth (avatar/mouth.gd): the microphone's visemes on my avatar's face
var local_body # LocalBody (avatar/local_body.gd): my own Alicia, its IK, the solved-body sender, tracking
var publisher # PosePublisher (avatar/pose_publisher.gd): my head and hands, 20 Hz
var listener_sender # ListenerSender (avatar/listener_sender.gd): my head to voice, every frame
var avatar_picker # AvatarPicker (avatar/avatar_picker.gd): the menu's Avatars page
var fit # FitDebug (avatar/fit_debug.gd): the menu's Fit page
var hand_nodes := {} # "left"/"right" -> XRController3D when in VR
var sub_pose := -1
var sub_profile := -1
var _status_timer := 0.0
var _reload_timer := 0.0
var _mtimes := {}
var _first_frame_sent := false
var _joined_sent := false
var _peer_pose_sent := false
var _checks: Array = []
var _verify_started := false


## Every 5 s: how many frames this process ran in that time and whether its window has focus,
## so a run's event log shows whether an unfocused or covered window really slows down.
var _fps_last_frames := 0
var _fps_last_ms := 0
var _fps_max_gap_ms := 0
var _fps_prev_us := 0


func _start_fps_log() -> void:
	_fps_last_frames = Engine.get_process_frames()
	_fps_last_ms = Time.get_ticks_msec()
	var t := Timer.new()
	t.wait_time = 5.0
	t.timeout.connect(func():
		var now := Time.get_ticks_msec()
		var frames := Engine.get_process_frames()
		var dt := maxf(0.001, (now - _fps_last_ms) / 1000.0)
		PrimEvents.emit("fps", JSON.stringify({"fps": snappedf((frames - _fps_last_frames) / dt, 0.1),
			"focused": get_window().has_focus(), "seconds": snappedf(dt, 0.1),
			"max_gap_ms": _fps_max_gap_ms,
			"visible": get_window().visible and get_window().mode != Window.MODE_MINIMIZED}))
		_fps_max_gap_ms = 0
		_fps_last_frames = frames
		_fps_last_ms = now)
	add_child(t)
	t.start()


func _ready() -> void:
	_parse_args()
	_first_run_library()
	PrimEvents.emit("spawn", JSON.stringify({"what": "godot", "xr": want_xr}))
	_start_fps_log()
	_setup_camera()
	_load_view()
	_place_at_spawn()
	client = PrimClient.new()
	client.name = "PrimClient"
	add_child(client)
	client.connected.connect(_on_connected)
	client.disconnected.connect(func(): model.connected = false)
	client.reply.connect(_on_reply)
	client.state_value.connect(_on_state_value)
	client.state_removed.connect(_on_state_removed)
	var sock: String = args.get("socket", OS.get_environment("PRIM_SOCKET"))
	print("prim-loop: socket=%s xr=%s verify=%s" % [sock, xr_active, args.has("verify")])
	session = preload("res://net/room_session.gd").new()
	session.name = "RoomSession"
	add_child(session)
	session.setup(client, sock, str(args.get("name", OS.get_environment("PRIM_NAME"))))
	var who := str(args.get("name", OS.get_environment("PRIM_NAME")))
	if who != "" and DisplayServer.get_name() != "headless":
		get_window().title = "Prim — %s" % who
	video = preload("res://media/room_video.gd").new()
	video.name = "RoomVideo"
	add_child(video)
	video.setup(session)
	menu = preload("res://ui/room_menu.gd").new()
	menu.name = "RoomMenu"
	menu.rig = self # in the headset the menu is a quad in the room (ui/vr_menu.gd)
	add_child(menu)
	menu.setup(session, video if video.available else null)
	menu.voice_panel.worlds = self # the Worlds page (and the debug text: set_debug_text)
	set_debug_text(menu.voice_panel.debug_text())
	if video.available:
		video_panel = preload("res://media/video_panel/panel_host.gd").new()
		add_child(video_panel) # after the menu: its _input runs first when the mouse is on the panel
		video_panel.setup(video, null if xr_active else camera, menu.vr if xr_active else null)
		video_panel.visible = false
		_place_video_panel() # the first world may have been shown (world_changed) before this panel existed
	world_sync = preload("res://world/world_sync.gd").new()
	add_child(world_sync)
	world_sync.setup(client, func(): return session.phase == "in_room" and session.lifecycle == "open" and session.me != "")
	world_sync.seed_choice = func() -> String:
		if not session.solo or session.members.size() > 1 or view == null:
			return ""
		var Cat = preload("res://world/world_catalog.gd")
		var want: String = Cat.load_choice()
		var e: Dictionary = Cat.find(view.catalog, want)
		return "" if e.is_empty() or bool(e.get("local", false)) else want
	world_sync.room_world_changed.connect(_on_room_world)
	world_sync.write_failed.connect(func(m): if view != null: view.world_write_failed(m))
	world_sync.room_left.connect(func(): if view != null: view.leave_room())
	if xr_active:
		xr_move = preload("res://xr_move.gd").new()
		add_child(xr_move)
		xr_move.setup(self)
	avatars = preload("res://avatar/avatar_manager.gd").new()
	add_child(avatars)
	avatars.setup(client, func(): return session.me, func(k): return session.names.get(k, ""))
	avatars.sample.connect(_on_avatar_sample)
	local_body = preload("res://avatar/local_body.gd").new()
	add_child(local_body)
	local_body.setup(self, client, avatars, func(): return session.lifecycle == "open" and session.me != "")
	if not args.has("drive"): # a driven stand-in keeps the spawn it was sized at (local_body.start_drive)
		_place_at_spawn() # again: the desktop camera goes to the avatar's eye height, which is known only now
	mouth = preload("res://avatar/mouth.gd").new()
	add_child(mouth)
	mouth.setup(local_body, sock)
	avatar_picker = preload("res://avatar/avatar_picker.gd").new()
	add_child(avatar_picker)
	avatar_picker.setup(local_body)
	menu.voice_panel.avatars = avatar_picker # the Avatars page
	fit = preload("res://avatar/fit_debug.gd").new()
	add_child(fit)
	fit.setup(self, local_body)
	menu.voice_panel.fit = fit # the Fit page
	if args.has("drive"):
		local_body.start_drive(str(args["drive"]))
	if args.has("no-avatars"):
		avatars.set_drawing(false)
	if args.has("sent-log"):
		local_body.log_path = str(args["sent-log"])
	if args.has("body-log"):
		avatars.body_log_path = str(args["body-log"])
	publisher = preload("res://avatar/pose_publisher.gd").new()
	add_child(publisher)
	# --no-publish: a parked extra window of a person that must not fight the real one over the pose
	publisher.setup(client, self, func(): return session.lifecycle == "open" and session.me != "" and not args.has("no-publish"))
	listener_sender = preload("res://avatar/listener_sender.gd").new()
	add_child(listener_sender)
	listener_sender.setup(self, _rt_socket_path(sock))
	if TestHook.get_hook("PRIM_FAULT") == "stale":
		avatars.stale_s = 0.05 # the fault: avatars expire faster than poses arrive
	if args.has("pose-test"):
		var pt = preload("res://avatar/pose_test.gd").new()
		pt.name = "PoseTest"
		add_child(pt)
		pt.run(self, args["pose-test"], args.get("test-dir", ""))
	if args.has("video-test"):
		var vt = preload("res://media/video_test.gd").new()
		vt.name = "VideoTest"
		add_child(vt)
		vt.run(self, video, args["video-test"])
	if args.has("voice-test"):
		var vt = preload("res://avatar/voice_seat_test.gd").new()
		vt.name = "VoiceSeatTest"
		add_child(vt)
		vt.run(self, args["voice-test"], args.get("test-dir", ""))
	if args.has("avatar-test"):
		var at = preload("res://avatar/avatar_test.gd").new()
		at.name = "AvatarTest"
		add_child(at)
		at.run(self, args["avatar-test"], args.get("test-dir", ""))
	if args.has("menu-test"):
		var mt = preload("res://net/menu_test.gd").new()
		mt.name = "MenuTest"
		add_child(mt)
		mt.run(self, str(args["menu-test"]), args.has("menu-host"))
	if args.has("solo-test") and preload("res://avatar/test_hook.gd").native_debug():
		var st = preload("res://net/solo_test.gd").new()
		st.name = "SoloTest"
		add_child(st)
		st.run(self, str(args["solo-test"]), str(args.get("solo-media", "")))
	if args.has("world-test"):
		# The role scripts drop invite tokens into --test-dir: it must be a directory the harness made, never the current one.
		var wdir := str(args.get("test-dir", ""))
		if wdir == "" or not DirAccess.dir_exists_absolute(wdir):
			printerr("prim: --world-test needs --test-dir naming an existing directory")
			get_tree().quit(2)
			return
		var wt = preload("res://net/world_test.gd").new()
		wt.name = "WorldTest"
		add_child(wt)
		wt.run(self, str(args["world-test"]), args.get("test-dir", ""))
	if args.has("role"):
		var t = preload("res://net/room_test.gd").new()
		t.name = "RoomTest"
		add_child(t)
		t.run(self, args["role"], args.get("test-dir", ""))
	sub_profile = client.subscribe("member/*/profile")
	RenderingServer.frame_post_draw.connect(_on_first_frame, CONNECT_ONE_SHOT)
	if args.has("verify"):
		_verify.call_deferred()


## The daemon's realtime socket: `--rt-socket`, else `rt.sock` beside the room socket (the
## session supervisor's layout), else the default runtime directory's.
func _rt_socket_path(sock: String) -> String:
	if args.has("rt-socket"):
		return str(args["rt-socket"])
	if sock != "":
		return sock.get_base_dir().path_join("rt.sock")
	# The same defaults as crates/prim-client/src/paths.rs: $XDG_RUNTIME_DIR/prim/rt.sock, else
	# /tmp/prim-<uid>/rt.sock (no prim/ subdirectory there).
	var xdg := OS.get_environment("XDG_RUNTIME_DIR")
	if xdg != "":
		return xdg.path_join("prim/rt.sock")
	if OS.get_name() == "Windows":
		# Windows, as prim-sys: %LOCALAPPDATA%\prim\run, else the temp directory.
		var base := OS.get_environment("LOCALAPPDATA")
		# std::env::temp_dir order: TMP, TEMP, USERPROFILE.
		if base == "":
			base = OS.get_environment("TMP")
		if base == "":
			base = OS.get_environment("TEMP")
		if base == "":
			base = OS.get_environment("USERPROFILE")
		if base != "":
			return base.path_join("prim/run/rt.sock")
	return "/tmp/prim-%s/rt.sock" % _uid()


## The real uid, as paths.rs reads it (the owner of /proc/self); Godot has no call for it.
func _uid() -> String:
	var f := FileAccess.open("/proc/self/status", FileAccess.READ)
	if f != null:
		for line in f.get_as_text().split("\n"):
			if line.begins_with("Uid:"):
				return line.split("\t", false)[1] if "\t" in line else line.substr(4).strip_edges().split(" ")[0]
	return "0"


## First run: the avatars and worlds library folders exist (empty, with a README.txt each) so there is somewhere to drop files.
## Not in a test run (any of the test flags): a test never creates anything under the real data directory.
func _first_run_library() -> void:
	for k in ["avatar-test", "world-test", "menu-test", "solo-test", "pose-test", "voice-test", "video-test", "drive", "test-dir", "report", "screenshot", "rt-socket"]:
		if args.has(k):
			return
	preload("res://ui/paths.gd").ensure_library()


func _parse_args() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		var k: String = a[i]
		if k in ["--socket", "--hold", "--report", "--screenshot", "--name", "--walk", "--role", "--test-dir", "--pose-test", "--rt-socket", "--voice-test", "--drive", "--sent-log", "--body-log", "--avatar-test", "--video-test", "--menu-test", "--world-test", "--solo-test", "--solo-media"]:
			args[k.substr(2)] = a[i + 1]
			i += 2
		else:
			args[k.substr(2)] = true
			i += 1
	want_xr = not args.has("desktop")


var desk_dx := 0.0 # this desktop client's sideways offset from the spawn point
var xr_origin: XROrigin3D


## Where in the spawn's frame this member stands: {slot, multi}. Alone: the spawn point (multi=false). With others in the
## room: the nearest slot none of their heads is near (SpawnSlots), by rank when no head has been seen.
func _member_slot(sp: Transform3D) -> Dictionary:
	if session == null or session.members.size() < 2:
		return {"slot": Vector3.ZERO, "multi": false}
	var others := []
	var missing := false
	for k in session.members.keys():
		if k == session.me:
			continue
		if model.poses.has(k):
			others.append(model.poses[k]["pos"])
		else:
			missing = true
	return {"slot": SpawnSlots.pick(sp, null if others.is_empty() and missing else others, session.members.keys(), session.me), "multi": true}


var _seen_me := "" # the member identity last seen: a different one means I moved into another room (a join)
var _slot_pending := false
var _slot_wait := 0.0 # seconds a pending placement has waited for the other members' poses


## Stands the viewer on the world's spawn point (set once the room view has loaded the world): the
## XR origin there facing its -Z; on the desktop an eye-height camera beside it, looking at the screen.
func _place_at_spawn() -> void:
	_slot_pending = false
	var sp: Transform3D = view.spawn_transform()
	var ms := _member_slot(sp)
	var slot: Vector3 = ms["slot"]
	if xr_active:
		xr_origin.transform = sp * Transform3D(Basis.IDENTITY, slot)
	else:
		var eye: float = local_body.avatar_eye_height() if local_body != null else 1.7
		var at := Vector3(slot.x, eye, slot.z) if ms["multi"] else Vector3(desk_dx, eye, 0.0)
		camera.global_transform = sp * Transform3D(Basis.IDENTITY, at) # facing the spawn's -Z, eyes at the avatar's eyes
		mover.setup(camera) # re-read the look angles


## One line on stderr per OpenXR session change (visible = headset off the head or the overlay up, focussed = in use), so a log
## that shows a slow frame rate also shows whether the runtime had parked the session.
func _log_xr_session(xr: XRInterface) -> void:
	for sig in ["session_begun", "session_synchronized", "session_visible", "session_focussed", "session_stopping", "session_loss_pending"]:
		if xr.has_signal(sig):
			xr.connect(sig, func(): print("prim: xr %s at %.1f s" % [sig, Time.get_ticks_msec() / 1000.0]))


func _setup_camera() -> void:
	if want_xr:
		var xr := XRServer.find_interface("OpenXR")
		if xr != null and xr.is_initialized():
			get_viewport().use_xr = true
			xr_active = true
			_log_xr_session(xr)
		elif args.has("require-xr"):
			# Asked for VR (prim-try --xr, tools/run-client --xr): say so and stop, rather than
			# quietly becoming a desktop window the person in the headset cannot see.
			var why := "no OpenXR interface in this engine" if xr == null else "the OpenXR runtime failed to start"
			printerr("prim: VR was requested but %s. Check the engine log above (a runtime that cannot load, e.g. 'GLIBC_x.y not found', or no active runtime). Not falling back to the desktop; run with --desktop for that." % why)
			get_tree().quit(3)
	var origin := XROrigin3D.new()
	origin.name = "XROrigin3D"
	xr_origin = origin
	add_child(origin)
	if xr_active:
		xr_camera = XRCamera3D.new()
		xr_camera.cull_mask = 0xFFFFF & ~(1 << 18)
		xr_camera.position = Vector3(0, 1.6, 0)
		origin.add_child(xr_camera)
		camera = xr_camera
		for hand in ["left_hand", "right_hand"]:
			var c := XRController3D.new()
			c.tracker = hand
			origin.add_child(c)
			hand_nodes[hand.trim_suffix("_hand")] = c
	else:
		camera = Camera3D.new()
		camera.cull_mask = 0xFFFFF & ~(1 << 18) # not the third-person variant of my own body (see avatar/body.gd)
		# Spread desktop clients along the back row so two on one machine do not start
		# inside each other: $PRIM_SPAWN_X (prim-try --pair sets it), else a stable hash
		# of this client's room socket.
		var sock: String = args.get("socket", OS.get_environment("PRIM_SOCKET"))
		var dx := 0.0
		if OS.get_environment("PRIM_SPAWN_X").is_valid_float():
			dx = OS.get_environment("PRIM_SPAWN_X").to_float()
		elif sock != "":
			dx = (float(absi(sock.hash()) % 7) - 3.0) * 0.6
		desk_dx = dx
		add_child(camera)
		camera.current = true
		mover = preload("res://desktop_move.gd").new()
		add_child(mover)
		mover.setup(camera)
		if args.has("walk"):
			mover.walk(float(args["walk"]))


func _load_view() -> void:
	if view:
		view.queue_free()
	# CACHE_MODE_REPLACE: re-read edited scripts and scenes from disk.
	var script: GDScript = ResourceLoader.load(VIEW_SCRIPT, "", ResourceLoader.CACHE_MODE_REPLACE)
	view = Node3D.new()
	view.name = "RoomView"
	view.set_script(script)
	add_child(view)
	view.debug_text = debug_text
	view.setup(model, not xr_active, world_sync != null and world_sync.is_in_room())
	if world_sync != null:
		view.sync_ok = world_sync.room_synced
	view.world_replacing.connect(_on_world_replacing)
	view.world_changed.connect(_on_world_changed)
	if world_sync != null and world_sync.announced != "":
		view.follow_room_world(world_sync.announced) # a reloaded view lands where the room is
	_snapshot_mtimes()


## The developer's text in the room (Settings > Advanced > Debug text, or F3): off unless turned on; saved with the menu.
var debug_text := false


func set_debug_text(on: bool) -> void:
	debug_text = on
	if view != null and view.has_method("set_debug"):
		view.set_debug(on)


## The old world is about to be freed: the screen, speakers and spawn it held must not be used again.
func _on_world_replacing() -> void:
	if video != null:
		video.world_replacing()


## A world is on screen (picked here or by the room): stand at its spawn point, and bind the video to its screen now.
func _on_world_changed() -> void:
	_place_at_spawn()
	_place_video_panel()
	if video != null:
		video.world_changed()


## The video panel goes where the world's marker says, else behind the audience facing the screen; a world with neither
## (no screen) has no panel.
func _place_video_panel() -> void:
	if video_panel == null:
		return
	var pl: Dictionary = video_panel.placement_for(view.placement if view != null else {})
	video_panel.visible = not pl.is_empty()
	if not pl.is_empty():
		video_panel.place(pl.xf, pl.width)


## The menu's Worlds page asks these (ui/voice_panel.gd); the room view may be reloaded under it, so ask it fresh each time.
func worlds_report() -> Dictionary:
	return view.worlds_report() if view != null else {}


## The Worlds page's "Open folder": the worlds library, made first when it is not there.
func open_worlds_folder() -> int:
	return preload("res://ui/paths.gd").open_folder(preload("res://ui/paths.gd").worlds_dir())


## In a room the choice is room state: it is sent, and this client switches (like everyone's) when the room says so. With no
## room it is a local choice.
func choose_world(id: String) -> void:
	if view == null:
		return
	if world_sync != null and world_sync.is_in_room():
		var e: Dictionary = preload("res://world/world_catalog.gd").find(view.catalog, id)
		var why := ""
		if e.is_empty():
			return
		if bool(e.get("local", false)):
			why = "%s is only on this machine and cannot be shared with the room." % e.get("name", id)
		else:
			why = world_sync.choose(id)
		view.set_pick_note(why, "unavailable" if not world_sync.room_synced() else "refused")
		return
	view.choose_world(id)


func _on_room_world(id: String) -> void:
	if view != null:
		view.follow_room_world(id)


func _snapshot_mtimes() -> bool:
	var changed := false
	for f in DirAccess.get_files_at(ROOM_DIR):
		var t := FileAccess.get_modified_time(ROOM_DIR.path_join(f))
		if _mtimes.get(f, t) != t:
			changed = true
		_mtimes[f] = t
	return changed


func _process(dt: float) -> void:
	if session != null:
		model.joining = session.phase == "pending" and session.starting_kind == "join"
	if session != null and session.me != "":
		if _seen_me != "" and session.me != _seen_me:
			_slot_pending = true
		_seen_me = session.me
		if _slot_pending and view != null and session.members.size() > 1:
			_slot_wait += dt
			var seen := 0
			for k in session.members.keys():
				seen += 1 if k == session.me or model.poses.has(k) else 0
			if seen >= session.members.size() or _slot_wait >= 1.0: # the others' heads are known (or we gave up waiting: by rank)
				_slot_wait = 0.0
				_place_at_spawn() # I joined somebody's room: stand at my own slot, not inside the host
	var us := Time.get_ticks_usec()
	if _fps_prev_us != 0:
		_fps_max_gap_ms = maxi(_fps_max_gap_ms, int((us - _fps_prev_us) / 1000))
	_fps_prev_us = us
	_status_timer -= dt
	if _status_timer <= 0.0:
		_status_timer = 0.5
		if client.is_daemon_connected():
			client.request_status()
	_reload_timer -= dt
	if _reload_timer <= 0.0:
		_reload_timer = 0.5
		if _snapshot_mtimes():
			model.reloads += 1
			print("prim-loop: reloading room view (#%d)" % model.reloads)
			_load_view()
			PrimEvents.emit("reloaded", JSON.stringify({"n": model.reloads}))


func _on_first_frame() -> void:
	if not _first_frame_sent:
		_first_frame_sent = true
		PrimEvents.emit("first_frame", "{}")


func _on_connected() -> void:
	model.connected = true
	PrimEvents.emit("daemon_ready", "{}")


func _on_reply(_req: int, data: Dictionary) -> void:
	if data.get("kind", "") != "status":
		return
	var st: Dictionary = data["status"]
	if world_sync != null:
		world_sync.set_status(st)
	model.me = st.get("me", "")
	model.lifecycle = st.get("lifecycle", "dead")
	var coord = st.get("coordinator")
	model.coordinator = coord.get("holder", "") if coord is Dictionary else ""
	var seen := {}
	for m in st.get("members", []):
		seen[m["key"]] = {"online": m.get("online", false), "connected": m.get("connected", false)}
	model.members = seen
	if not _joined_sent and model.lifecycle == "open" and seen.size() >= 2:
		_joined_sent = true
		PrimEvents.emit("joined", JSON.stringify({"members": seen.size()}))


func _on_state_value(_sub: int, path: String, writer: String, _live: bool, value: PackedByteArray) -> void:
	var parts := path.split("/")
	if parts.size() != 3 or parts[0] != "member":
		return
	if parts[2] != "profile": # poses are the avatar manager's (binary), not JSON
		return
	var parsed = JSON.parse_string(value.get_string_from_utf8())
	if not (parsed is Dictionary):
		return
	if parts[2] == "profile":
		model.names[writer] = str(parsed.get("name", ""))


## An avatar sample arrived: keep the model's per-member head track (verify oracles).
func _on_avatar_sample(key: String, head: Vector3) -> void:
	var now := Time.get_ticks_msec()
	model.poses[key] = {"pos": head, "yaw": 0.0, "n": 0, "recv_ms": now}
	var log: Array = model.pose_log.get(key, [])
	log.append([now, head])
	if log.size() > 600:
		log = log.slice(log.size() - 600)
	model.pose_log[key] = log
	if key != model.me and not _peer_pose_sent:
		_peer_pose_sent = true
		PrimEvents.emit("peer_pose", JSON.stringify({"writer": key}))


func _on_state_removed(_sub: int, path: String) -> void:
	var parts := path.split("/")
	if parts.size() == 3 and parts[2] == "pose":
		model.poses.erase(parts[1])


# ---- verification ------------------------------------------------------------------

func _check(name: String, ok: bool, detail := {}) -> bool:
	_checks.append({"name": name, "pass": ok, "detail": detail})
	print("prim-loop: %s %s %s" % ["PASS" if ok else "FAIL", name, JSON.stringify(detail)])
	if xrprobe:
		xrprobe.check(name, ok, detail)
	return ok


func _wait(pred: Callable, secs: float) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return pred.call()


## Largest distance between any two samples of `key`'s pose in the last `window_s`.
func _travel(key: String, window_s: float) -> float:
	var now := Time.get_ticks_msec()
	var pts: Array = []
	for s in model.pose_log.get(key, []):
		if now - s[0] <= int(window_s * 1000.0):
			pts.append(s[1])
	var best := 0.0
	for i in pts.size():
		for j in range(i + 1, pts.size()):
			best = maxf(best, (pts[i] as Vector3).distance_to(pts[j]))
	return best


func _verify() -> void:
	if _verify_started:
		return
	_verify_started = true
	var fault := TestHook.get_hook("PRIM_FAULT")
	if OS.get_environment("XRPROBE_OUT") != "" or xr_active:
		xrprobe = XRProbe.new()
		add_child(xrprobe)
	if xr_active and xrprobe:
		var probe_cam: Camera3D = xr_camera
		if fault == "views1":
			# A mono viewport rendering while the XR server reports two views: the probe
			# then sees 1 render view against 2 scene views.
			probe_vp = SubViewport.new()
			probe_vp.size = Vector2i(256, 256)
			probe_vp.render_target_update_mode = SubViewport.UPDATE_ALWAYS
			var c := Camera3D.new()
			c.position = Vector3(0, 1.6, 3)
			probe_vp.add_child(c)
			c.current = true
			add_child(probe_vp)
			probe_cam = c
		xrprobe.attach(probe_cam)
		await xrprobe.boot_check()
	var hold := float(args.get("hold", "8"))
	# 1. The room: two members, and the bot's pose arriving.
	var roster_ok: bool = await _wait(func(): return model.members.size() >= 2 and model.lifecycle == "open", 40.0)
	_check("roster shows 2 members", roster_ok and model.members.size() == 2,
		{"members": model.members.keys().map(func(k): return model.short(k)), "lifecycle": model.lifecycle})
	var remote: Array = model.remote_keys()
	var pose_ok: bool = await _wait(func(): return not model.remote_keys().is_empty() and model.poses.has(model.remote_keys()[0]), 20.0)
	_check("bot pose received", pose_ok)
	var t0 := Time.get_ticks_msec()
	# 2. Per-eye captures (VR) while the bot moves.
	if xr_active and xrprobe:
		for _i in 20:
			await get_tree().process_frame
		var rec: Dictionary = await xrprobe.capture("room")
		if rec.is_empty():
			_check("per-eye capture", false, {"reason": "no capture"})
		else:
			var eyes_ok: bool = xrprobe.check_capture(rec, {"sky": true, "world": true})
			_checks.append({"name": "per-eye capture (views, non-black, sky/world)", "pass": eyes_ok,
				"detail": {"buffers": rec.get("buffers"), "scene": rec.get("scene")}})
			var bp: Variant = avatars.head_position(remote[0]) if not remote.is_empty() else null
			_check("bot in view of the camera at capture",
				bp != null and camera.is_position_in_frustum((bp as Vector3) + Vector3(0, 0.8, 0)),
				{"marker": str(bp)})
	# 3. Hold, then judge movement over the final window only (a bot that died mid-run
	#    must fail even though it moved earlier).
	var remaining := hold - (Time.get_ticks_msec() - t0) / 1000.0
	if remaining > 0.0:
		await get_tree().create_timer(remaining).timeout
	if not remote.is_empty():
		var key: String = remote[0]
		var travel := _travel(key, 3.0)
		var age_ms := Time.get_ticks_msec() - int(model.poses.get(key, {}).get("recv_ms", 0))
		_check("bot avatar moves (last 3 s)", travel > 0.3 and age_ms < 1500,
			{"travel_m": snappedf(travel, 0.01), "last_pose_age_ms": age_ms})
		var vp: Variant = avatars.head_position(key)
		var want: Vector3 = model.poses.get(key, {}).get("pos", Vector3.ZERO)
		_check("avatar head follows pose", vp != null and (vp as Vector3).distance_to(want) < 0.1,
			{"marker": str(vp), "pose": str(want)})
	else:
		_check("bot avatar moves (last 3 s)", false, {"reason": "no remote member"})
	if args.has("screenshot"):
		await RenderingServer.frame_post_draw
		get_viewport().get_texture().get_image().save_png(args["screenshot"])
	_finish()


func _finish() -> void:
	var failures := _checks.filter(func(c): return not c["pass"]).size()
	if args.has("report"):
		var f := FileAccess.open(args["report"], FileAccess.WRITE)
		f.store_string(JSON.stringify({"checks": _checks, "failures": failures,
			"xr": xr_active, "fault": TestHook.get_hook("PRIM_FAULT"),
			"members": model.members.size(), "reloads": model.reloads}, "  "))
		f.close()
	if xrprobe:
		xrprobe.event("end", {"failures": xrprobe.failures + 0})
	print("prim-loop: verify done, failures=%d" % failures)
	get_tree().quit(1 if failures else 0)
