extends Node3D
## Visual side of the loop room, rebuilt on hot reload. Reads the shared model that
## main.gd keeps (roster, bot poses); owns no network state, so reloading this script or
## the world file never drops the daemon connection.
##
## What it draws: the world (room/greybox.glb by default, or the one picked in the menu's Worlds page; PrimWorld places
## it, world/world_switcher.gd loads it on a thread), a roster on a board above the screen (also a 2D label in desktop
## mode). Remote members' avatars are avatar/avatar_manager.gd's, not drawn here.

const PrimWorld := preload("res://world/prim_world.gd")
const ScaleMarks := preload("res://world/scale_marks.gd")
const Body := preload("res://avatar/body.gd")
const Switcher := preload("res://world/world_switcher.gd")
const Catalog := preload("res://world/world_catalog.gd")
const Paths := preload("res://ui/paths.gd")
const MOVED_NOTICE_MS := 10000
const WORLD_FILE := "res://room/greybox.glb"

signal world_replacing # the old world is about to be freed: nothing may keep its nodes
signal world_changed # a different world is on screen: its spawn point, screen and speakers replace the old ones

var world: Node3D # the loaded PRIM_world glTF
var placement := {} # PrimWorld.place() result: screen, speakers, spawn
var model # main.gd's RoomModel
var board: Label3D
var hud: Label
var switcher # WorldSwitcher: loads on a thread, swaps on completion
var catalog := [] # world_catalog.gd entries
var _badge: Label3D # "Loading ..." in front of the eyes while a world loads
var room_world := "" # the id the room is in, "" while no room is followed
var sync_ok := Callable() # () -> bool: the room's world state is synced (main.gd: world_sync.room_synced)
var moved_to := "" # the room's world this client is following to ("The room moved to X.")
var _moved_until_ms := 0
var pick_note := "" # the answer to this client's own pick ("not available yet", a refusal)
var pick_kind := "" # "unavailable" (clears when synced) or "refused" (clears at the next pick, room world change or leave)


func setup(m, desktop: bool, in_room := false) -> void:
	model = m
	var want := Catalog.load_choice() # read before anything is installed: installing must not touch the saved choice
	var loaded := PrimWorld.load_file(WORLD_FILE) # the default room is small: loaded at once, so the first frame has a room
	if loaded.root == null:
		push_error("room_view: world %s failed to load" % WORLD_FILE)
	switcher = Switcher.new()
	add_child(switcher)
	switcher.setup(self)
	board = Label3D.new()
	board.name = "RosterBoard"
	board.pixel_size = 0.004
	board.font_size = 56
	board.outline_size = 12
	board.no_depth_test = true
	board.layers = Body.NO_MIRROR # the status text is for the player, not for a mirror
	board.visible = board_wanted() # a developer's board: off in the room unless PRIM_DEBUG_BOARD=1
	add_child(board)
	switcher.install_initial(Catalog.DEFAULT, loaded)
	if switcher.world != null:
		_adopt(switcher.placement) # the initial world: no signal, no saved choice
	switcher.world_replacing.connect(func(): world_replacing.emit())
	switcher.world_changed.connect(_on_world_changed)
	catalog = Catalog.entries()
	# A world named on the command line (`--world PATH`, or $PRIM_WORLD) is a developer's: listed under an id of its own,
	# loaded now, local to this machine and not remembered.
	var dev := PrimWorld.requested_path(OS.get_cmdline_user_args(), OS.get_environment("PRIM_WORLD"))
	if dev != "":
		catalog.insert(1, Catalog.dev_entry(dev))
		want = str(catalog[1].id)
		in_room = false
	# The saved choice is for a client with no room open: a room's world comes from the room (follow_room_world).
	if not in_room and want != "" and want != Catalog.DEFAULT.id and not Catalog.find(catalog, want).is_empty():
		switcher.request(Catalog.find(catalog, want)) # loads in the background; the default room is up meanwhile
	if desktop:
		var layer := CanvasLayer.new()
		hud = Label.new()
		hud.visible = debug_text or board_wanted() # the status lines are debug text: Settings > Advanced (or F3) shows them
		hud.position = Vector2(16, 12)
		hud.add_theme_font_size_override("font_size", 22)
		hud.add_theme_color_override("font_outline_color", Color.BLACK)
		hud.add_theme_constant_override("outline_size", 6)
		layer.add_child(hud)
		add_child(layer)


## The developer's text in the room: the desktop's status lines, the metre labels and (with PRIM_DEBUG_BOARD=1 too)
## the roster board. Off by default; main.gd sets it from the menu's Settings > Advanced > Debug text (or F3).
var debug_text := false


func set_debug(on: bool) -> void:
	debug_text = on
	if hud != null:
		hud.visible = on or board_wanted()
	if board != null:
		board.visible = on or board_wanted()
	var m = world.get_node_or_null("ScaleMarks") if world != null else null
	if m != null:
		m.visible = on or board_wanted()


## The roster board over the screen is debug text (daemon state, member keys): shown only with PRIM_DEBUG_BOARD=1.
## The same lines are on the desktop's top-left label and the menu's room page.
static func board_wanted() -> bool:
	return OS.get_environment("PRIM_DEBUG_BOARD") in ["1", "true"]


func _adopt(p: Dictionary) -> void:
	world = switcher.world
	placement = p
	var marks := ScaleMarks.build(placement.scale_marks)
	marks.visible = debug_text or board_wanted() # a room without metre labels unless the debug text is on
	world.add_child(marks) # freed with the world
	# above the screen (falls back to the old fixed spot without one)
	board.position = (placement.screen.pos + Vector3(0, 1.45, 0.1)) if placement.get("screen") != null else Vector3(0, 2.6, -1.9)


func _on_world_changed(_entry: Dictionary, p: Dictionary) -> void:
	_adopt(p)
	world_changed.emit()


## What the menu's Worlds page shows (prim-view `WorldsInfo`).
func worlds_report() -> Dictionary:
	var list := []
	for e in catalog:
		list.append({"id": str(e.id), "name": str(e.name), "detail": str(e.get("detail", ""))})
	var loading: bool = switcher.state == "loading"
	var status: String = switcher.status
	if status == "":
		status = room_notice()
	return {"current": switcher.current_id, "loading": switcher.loading_id if loading else "",
		"status": status, "entries": list, "folder": Paths.display(Paths.worlds_dir())}


## The one place that owns the room's notes on the Worlds page. Each is worked out from the condition that makes it true,
## so it goes when that condition does.
func room_notice() -> String:
	if pick_note != "":
		if pick_kind != "unavailable" or (sync_ok.is_valid() and not bool(sync_ok.call())):
			return pick_note
	if room_world == "":
		return ""
	var e := Catalog.find(catalog, room_world)
	if e.is_empty() or bool(e.get("local", false)):
		var here := "your own world" if bool(switcher.current_entry.get("local", false)) else str(switcher.current_entry.get("name", switcher.current_id))
		return "This room is in world %s, which you don't have. Staying in %s." % [room_world, here]
	if moved_to != "" and moved_to == room_world and Time.get_ticks_msec() < _moved_until_ms:
		return "The room moved to %s." % str(e.get("name", moved_to))
	return ""


## The answer to this client's own pick: "" when it was sent.
func set_pick_note(text: String, kind: String) -> void:
	pick_note = text
	pick_kind = kind if text != "" else ""
	switcher.state_changed.emit()


## A person's choice with no room open: switch here and remember it for next time.
func choose_world(id: String) -> void:
	var e := Catalog.find(catalog, id)
	if e.is_empty():
		return
	pick_note = ""
	if not bool(e.get("local", false)):
		Catalog.save_choice(id) # a developer's --world file is not remembered
	if id != switcher.current_id or switcher.state == "loading":
		switcher.request(e)


## The room is in world `id` (room state, world/world_sync.gd): show it, or say plainly that this client cannot.
func follow_room_world(id: String) -> void:
	if id != room_world and pick_kind == "refused":
		pick_note = ""
		pick_kind = ""
	room_world = id
	moved_to = ""
	var e := Catalog.find(catalog, id)
	if e.is_empty() or bool(e.get("local", false)):
		push_warning("room_view: the room is in world %s, which this client does not have" % id)
		# a load for some other room world is no longer wanted: go back to what is on screen, so "Staying in" is true
		if switcher.state == "loading" and not switcher.current_entry.is_empty():
			switcher.request(switcher.current_entry)
		switcher.state_changed.emit()
		return
	if id != switcher.current_id:
		moved_to = id
		_moved_until_ms = Time.get_ticks_msec() + MOVED_NOTICE_MS
	if switcher.state == "loading" and switcher.loading_id == id:
		return
	if id != switcher.current_id or switcher.state == "loading":
		switcher.request(e)
	else:
		switcher.state_changed.emit()


## The room refused our world write: say so on the Worlds page.
func world_write_failed(message: String) -> void:
	set_pick_note(message, "refused")


## No room any more: nothing of the room's stays (notes, a failed room load), choices are local again, and the world goes back
## to the saved local choice (the default when there is none).
func leave_room() -> void:
	room_world = ""
	moved_to = ""
	pick_note = ""
	pick_kind = ""
	switcher.dismiss_failure()
	var want := Catalog.find(catalog, Catalog.load_choice())
	if want.is_empty():
		want = Catalog.DEFAULT
	if str(want.id) != switcher.current_id or switcher.state == "loading":
		switcher.request(want)
	switcher.state_changed.emit()


func _process(_dt: float) -> void:
	_update_badge()
	if model == null:
		return
	var text: String = model.roster_text()
	board.text = text
	if hud:
		hud.text = text


## A line of text low in front of the eyes while a world loads, so the headset never shows a silent wait. It rides on the
## active camera (the XR head in VR) and is gone when the load ends.
func _update_badge() -> void:
	if switcher == null or switcher.state != "loading":
		if _badge != null:
			_badge.visible = false
		return
	var cam := get_viewport().get_camera_3d() if get_viewport() != null else null
	if cam == null:
		return
	if _badge == null:
		_badge = Label3D.new()
		_badge.name = "LoadingBadge"
		_badge.pixel_size = 0.0011
		_badge.font_size = 56
		_badge.outline_size = 14
		_badge.no_depth_test = true
		_badge.render_priority = 20
		_badge.layers = Body.NO_MIRROR
		_badge.modulate = Color(1, 0.92, 0.7)
		_badge.position = Vector3(0, -0.3, -1.2)
	if _badge.get_parent() != cam:
		if _badge.get_parent() != null:
			_badge.get_parent().remove_child(_badge)
		cam.add_child(_badge)
	_badge.visible = true
	_badge.text = switcher.status


func _exit_tree() -> void:
	if _badge != null and is_instance_valid(_badge):
		_badge.queue_free()


## Where a joining member starts: the world's spawn node (identity at the origin if none).
func spawn_transform() -> Transform3D:
	var s = placement.get("spawn")
	return Transform3D(Basis(Vector3.UP, s.yaw), s.pos) if s != null else Transform3D.IDENTITY
