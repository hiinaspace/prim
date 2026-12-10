extends Node
## Loads a world on a thread and swaps it in when it is ready, while the current world stays on screen.
##
## States: "idle" or "loading". `request(entry)` starts a load (entry: {id, name, path, hide?, shader_params?}, see
## world_catalog.gd); a request while one is loading replaces it (the running load finishes and is thrown away). The
## thread does everything that costs time (reading the file, building meshes and textures, mipmaps, the markup); the main
## thread only adds the finished scene and frees the old one, so no frame waits for the file. A file that is missing or is
## not a loadable glTF leaves the current world where it is: `load_failed(entry, reason)` and `status` say why in
## one plain sentence. `world_changed(entry, placement)` follows a successful swap.
##
## The world scene is a child of `host`. The previous one is removed from the tree before the new one is added, so the
## groups (prim_screen, prim_speaker, prim_spawn) never hold two worlds.

signal world_replacing # the old world is about to leave the tree and be freed: let go of its screen, speakers and spawn
signal world_changed(entry: Dictionary, placement: Dictionary)
signal load_failed(entry: Dictionary, reason: String)
signal state_changed

const PrimWorld := preload("res://world/prim_world.gd")

var host: Node3D
var state := "idle"
var loading_id := ""
var current_id := ""
var current_entry := {}
var world: Node3D
var placement := {}
## What the menu shows: "Loading X... 12 s", the failure of the last request, or "".
var status := ""

var _thread: Thread
var _job := {} # the entry the thread is loading
var _done := false # set by the thread, under _mutex
var _result := {}
var _mutex := Mutex.new()
var _queued := {} # a request that came in while loading
var _started_ms := 0


func setup(h: Node3D) -> void:
	host = h
	name = "WorldSwitcher"
	PrimWorld.ensure_extension() # registered on this thread, once, before any thread parses a file


## The first world, loaded synchronously by the caller (the built-in default).
func install_initial(entry: Dictionary, loaded: Dictionary) -> void:
	if loaded.root == null:
		return
	_install(entry, loaded)


func request(entry: Dictionary) -> void:
	if state == "loading":
		_queued = entry
		loading_id = str(entry.id) # the newest wish is what the menu shows; the running load is discarded
		status = "Loading %s..." % entry.get("name", entry.id)
		state_changed.emit()
		return
	_start(entry)


## Forget a failed load's message (the world on screen is unchanged).
func dismiss_failure() -> void:
	if state == "idle" and status != "":
		status = ""
		state_changed.emit()


func _start(entry: Dictionary) -> void:
	_job = entry
	loading_id = str(entry.id)
	state = "loading"
	_started_ms = Time.get_ticks_msec()
	status = "Loading %s..." % entry.get("name", entry.id)
	_done = false
	_result = {}
	_thread = Thread.new()
	_thread.start(_load.bind(entry))
	state_changed.emit()


func _load(entry: Dictionary) -> void:
	var r := {"entry": entry, "root": null, "placement": {}, "reason": ""}
	var path := str(entry.get("path", ""))
	if not FileAccess.file_exists(path):
		r.reason = "the world file was not found (%s)" % path.get_file()
	else:
		var loaded := PrimWorld.load_file(path)
		if loaded.root == null:
			r.reason = "%s is not a loadable glTF world" % path.get_file()
		else:
			r.root = loaded.root
			r.placement = loaded.placement
			PrimWorld.apply_options(loaded.root, entry)
	_mutex.lock()
	_result = r
	_done = true
	_mutex.unlock()


func _process(_dt: float) -> void:
	if state != "loading":
		return
	_mutex.lock()
	var done := _done
	var r := _result
	_mutex.unlock()
	if not done:
		var shown: Dictionary = _queued if not _queued.is_empty() else _job
		var s := "Loading %s... %d s" % [shown.get("name", shown.id), (Time.get_ticks_msec() - _started_ms) / 1000]
		if s != status:
			status = s
			state_changed.emit()
		return
	_thread.wait_to_finish()
	_thread = null
	state = "idle"
	if not _queued.is_empty():
		# superseded: throw the finished scene away and load what was asked last
		if r.root != null:
			(r.root as Node).free()
		var q := _queued
		_queued = {}
		_start(q)
		return
	var entry: Dictionary = r.entry
	if r.root == null:
		loading_id = ""
		var stay: String = str(current_entry.get("name", current_id))
		status = "Could not load %s: %s. Still in %s." % [entry.get("name", entry.id), r.reason, stay]
		push_warning("WorldSwitcher: %s" % status)
		load_failed.emit(entry, r.reason)
		state_changed.emit()
		return
	_install(entry, {"root": r.root, "placement": r.placement})


func _install(entry: Dictionary, loaded: Dictionary) -> void:
	if world != null:
		world_replacing.emit()
		host.remove_child(world) # out of the groups before the new world joins them
		world.queue_free()
	world = loaded.root
	placement = loaded.placement
	host.add_child(world)
	current_id = str(entry.id)
	current_entry = entry
	loading_id = ""
	status = ""
	for w in placement.warnings:
		push_warning("PRIM_world (%s): %s" % [entry.get("name", entry.id), w])
	world_changed.emit(entry, placement)
	state_changed.emit()


func _exit_tree() -> void:
	if _thread != null:
		_thread.wait_to_finish()
		_thread = null
