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
const Switcher := preload("res://world/world_switcher.gd")
const Catalog := preload("res://world/world_catalog.gd")
const WORLD_FILE := "res://room/greybox.glb"

signal world_changed # a different world is on screen: its spawn point, screen and speakers replace the old ones

var world: Node3D # the loaded PRIM_world glTF
var placement := {} # PrimWorld.place() result: screen, speakers, spawn
var model # main.gd's RoomModel
var board: Label3D
var hud: Label
var switcher # WorldSwitcher: loads on a thread, swaps on completion
var catalog := [] # world_catalog.gd entries
var _badge: Label3D # "Loading ..." in front of the eyes while a world loads


func setup(m, desktop: bool) -> void:
	model = m
	var loaded := PrimWorld.load_file(WORLD_FILE) # the default room is small: loaded at once, so the first frame has a room
	if loaded.root == null:
		push_error("room_view: world %s failed to load" % WORLD_FILE)
	switcher = Switcher.new()
	add_child(switcher)
	switcher.setup(self)
	switcher.world_changed.connect(_on_world_changed)
	board = Label3D.new()
	board.name = "RosterBoard"
	board.pixel_size = 0.004
	board.font_size = 56
	board.outline_size = 12
	board.no_depth_test = true
	add_child(board)
	switcher.install_initial(Catalog.DEFAULT, loaded)
	catalog = Catalog.entries()
	# A world named on the command line (`--world PATH`, or $PRIM_WORLD) is a developer's: listed, loaded now, not remembered.
	var dev := PrimWorld.requested_path(OS.get_cmdline_user_args(), OS.get_environment("PRIM_WORLD"))
	var want := Catalog.load_choice()
	if dev != "":
		catalog.insert(1, {"id": "dev", "name": "--world: %s" % dev.get_file(), "path": dev, "detail": "from the command line"})
		want = "dev"
	if want != "" and want != "greybox" and not Catalog.find(catalog, want).is_empty():
		switcher.request(Catalog.find(catalog, want)) # the saved choice loads in the background; the default room is up meanwhile
	if desktop:
		var layer := CanvasLayer.new()
		hud = Label.new()
		hud.position = Vector2(16, 12)
		hud.add_theme_font_size_override("font_size", 22)
		hud.add_theme_color_override("font_outline_color", Color.BLACK)
		hud.add_theme_constant_override("outline_size", 6)
		layer.add_child(hud)
		add_child(layer)


func _on_world_changed(entry: Dictionary, p: Dictionary) -> void:
	world = switcher.world
	placement = p
	world.add_child(ScaleMarks.build(placement.scale_marks)) # freed with the world
	# above the screen (falls back to the old fixed spot without one)
	board.position = (placement.screen.pos + Vector3(0, 1.45, 0.1)) if placement.get("screen") != null else Vector3(0, 2.6, -1.9)
	if str(entry.id) != "dev" and str(entry.id) != Catalog.load_choice():
		Catalog.save_choice(str(entry.id))
	world_changed.emit()


## What the menu's Worlds page shows (prim-view `WorldsInfo`).
func worlds_report() -> Dictionary:
	var list := []
	for e in catalog:
		list.append({"id": str(e.id), "name": str(e.name), "detail": str(e.get("detail", ""))})
	var loading: bool = switcher.state == "loading"
	return {"current": switcher.current_id, "loading": switcher.loading_id if loading else "",
		"status": switcher.status, "entries": list}


func choose_world(id: String) -> void:
	var e := Catalog.find(catalog, id)
	if e.is_empty():
		return
	if id != switcher.current_id or switcher.state == "loading":
		switcher.request(e)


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
