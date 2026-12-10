extends Node
## The Avatars page's engine: the list (avatar_catalog.gd), the preview on the pedestal (avatar_preview.gd), wearing, and the
## remembered choice. main.gd makes one and hands it to the menu panel (`voice_panel.avatars`); the panel asks it for
## `avatars_report()` and calls `select_avatar(id)` / `wear_avatar(id)`, and tells it whether the page is open (`page_open`).
##
## Nothing runs until the page is opened: no listing at start, no processing, no preview, no thread.
##
## Select (not wearing yet) starts one JOB. A job is an object with a unique token that owns everything its worker makes: the
## worker loads the file (parse and every loader limit and check) into a model of its own, builds a Body from a copy of it
## (`Body.adopt_model`: the same validation and IK set-up as wearing) and prepares the model itself for the pedestal (layers,
## arms down, bounds). Jobs share nothing with the loader's template cache (the worker neither reads nor writes it; the loader's
## `last_error` is only touched under the loader's lock), and no template outlives its job. A result is matched to what is wanted
## by TOKEN, never by avatar id: A, B, A while A is still loading re-wants the running job rather than starting another, and
## every result that is not adopted is freed. Closing the page abandons the running job (its result is freed when it lands);
## leaving the tree or quitting joins the worker and frees whatever it made. Wear swaps the prepared Body in for the local one
## (`LocalBody.replace_body`): no second load.
##
## What runs on the worker thread (all on nodes and resources that are in no tree; the project sets no rendering thread model,
## so the default, Single-Safe, applies: servers calls from a thread are queued to the render server, the same footing as the
## Worlds switch's loader): FileAccess and JSON, GLTFDocument parse and `generate_scene` (meshes, textures, materials), the
## loader's checks, `Body.adopt_model` (skeleton, IK, modifiers), `AvatarPreview.prepare` (layers, arms-down modifier, bounds).
## What runs on the main thread: registering and unregistering the importer's extensions (a global list that must not change
## while a thread parses), adding the finished model to the preview's SubViewport (the GPU upload happens there and in the render
## thread), and the swap. Their frame times are measured by the oracle (avatars_test.gd) and reported in the builder report.
##
## Nothing here sends anything to a peer; the wire is unchanged. No path or file name is logged: counts and fixed reasons.

const Catalog := preload("res://avatar/avatar_catalog.gd")
const Loader := preload("res://avatar/alicia_loader.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Preview := preload("res://avatar/avatar_preview.gd")
const BodyScript := preload("res://avatar/body.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const Paths := preload("res://ui/paths.gd")

signal changed
signal worn(id: String)
signal wear_failed(reason: String)


## One load: what is wanted, the worker, the importer's extensions it needs registered, and (once it has run) what it made.
class Job:
	extends RefCounted
	var token := 0
	var id := ""
	var path := ""
	var opts := {}
	var is_default := false
	var height := 1.6
	var thread: Thread
	var plugins: Array = []
	var result := {} # written by the worker as its last act, read by the main thread after the join


var local_body # LocalBody
var entries: Array = [] # Catalog entries (read when the page opens)
var hint := ""
var selected := "" # the entry on the pedestal (or loading)
var states := {} # id -> "loading" | "ready" | "failed"
var reasons := {} # id -> fixed reason of a failed load
var status := ""
var preview # AvatarPreview, only while the page is open
var page := false
var prepared # a Body built by the job for the selected entry, not in the tree (null when none)
var jobs_started := 0
var jobs_done := 0
var last_job_ms := 0.0 # the worker's own time for the last job (not main-thread time)
var last_list_ms := 0.0 # the main-thread time of the last listing
var step_ms := {} # the longest main-thread step seen: start (extensions registered), finish (join, preview), wear
var asked := "" # the configured avatar path ("" for none); tests set it

var _running: Job # the job with a worker (null when none)
var _wanted := 0 # the token whose result is wanted (0: none)
var _next_token := 0
var _queued := {} # the newest request while a job runs: {id, path, opts, is_default}


## The avatar worn on the local body, as the id of its entry in the current list ("" when it is not in the list).
var worn_id: String:
	get:
		var rel := worn_rel()
		if rel == "":
			return Catalog.DEFAULT_ID
		for e in entries:
			if str(e.rel) == rel:
				return str(e.id)
		return ""


func setup(lb) -> void:
	local_body = lb
	name = "AvatarPicker"
	if asked == "":
		asked = LocalAvatar.asked_path()
	set_process(false)


## The worn avatar's path under the avatar folder ("" for the sample): what actually loaded, not what was asked for.
func worn_rel() -> String:
	return Catalog.rel_of(asked, LocalAvatar.worn_path)


const SHUTDOWN_LINE := "avatars: shutdown joined"


func busy() -> bool:
	return _running != null


func _exit_tree() -> void:
	_shutdown()


func _notification(what: int) -> void:
	if what == NOTIFICATION_PREDELETE:
		_shutdown()


## Join the worker, put the importer's extensions back, free everything a job or the page made. Safe to call twice.
func _shutdown() -> void:
	_queued = {}
	_wanted = 0
	page = false
	if _running != null:
		var job := _running
		_running = null
		if job.thread != null:
			# the worker's resource calls wait for the main thread to flush the server's queue: keep flushing while joining
			while job.thread.is_alive():
				RenderingServer.force_sync()
				OS.delay_msec(1)
			job.thread.wait_to_finish()
		Loader.unregister_plugins(job.plugins)
		_free_result(job.result)
	_drop_prepared()
	if preview != null and is_instance_valid(preview):
		preview.free()
	preview = null
	print(SHUTDOWN_LINE) # the oracle's quit-hang classifier requires this: our worker is joined, so a hang after it is not ours


## Re-reads the folder: names and sizes only (nothing is opened, nothing loaded), bounded (see avatar_catalog.gd).
func refresh() -> void:
	var t0 := Time.get_ticks_usec()
	var l := Catalog.list(asked)
	entries = l["entries"]
	hint = l["hint"]
	last_list_ms = (Time.get_ticks_usec() - t0) / 1000.0
	if int(l["skipped"]) > 0:
		print("avatar list: %d entries, %d skipped" % [entries.size(), int(l["skipped"])])
	else:
		print("avatar list: %d entries" % entries.size())
	if TestHook.get_hook("PRIM_FAULT") == "avatar-list-loads" and _running == null: # oracle fault: listing parses every avatar (not while a worker holds the loader's lock and waits on the main thread)
		for e in entries:
			if str(e.path) != "":
				var r := Loader.load_template(str(e.path), LocalAvatar.load_options({"sidecar": e.sidecar}), [])
				if r["model"] != null:
					(r["model"] as Node).free()
	changed.emit()


## The folder the list is read from: the configured folder (the file's folder when a single .vrm is configured), else the default
## library. What the page shows as text and what "Open folder" opens.
func folder_path() -> String:
	var p := Paths.expand(asked)
	if p == "":
		return Paths.avatars_dir()
	return p.get_base_dir() if p.get_extension().to_lower() == "vrm" else p


## "Open folder": the file manager shows the avatars folder (made first when it is not there).
func open_folder() -> int:
	return Paths.open_folder(folder_path())


## The Avatars page's data, in the shape prim-view's AvatarsInfo reads.
func avatars_report() -> Dictionary:
	var out := []
	for e in entries:
		var st: String = states.get(e.id, "") if e.id == selected else ""
		out.append({"id": e.id, "name": e.name, "detail": e.detail, "state": st})
	var s := status
	if s == "" and selected != "" and states.get(selected, "") == "failed":
		s = "Could not load: %s." % str(reasons.get(selected, "the loader refused it")).trim_suffix(".")
	return {"entries": out, "selected": selected, "worn": worn_id, "status": s, "hint": hint, "folder": Paths.display(folder_path())}


# ---- the page opening and closing ------------------------------------------------------------

func page_open(on: bool) -> void:
	if on == page:
		return
	page = on
	if on:
		refresh()
		preview = Preview.new()
		add_child(preview)
		selected = "" # the preview was freed with the page; start from nothing
		changed.emit()
	else:
		_close_preview()


func _close_preview() -> void:
	if TestHook.get_hook("PRIM_FAULT") == "avatar-preview-keep": # oracle fault: the preview outlives the page
		return
	_wanted = 0 # a running job is abandoned: it ends by itself and its result is freed
	_queued = {}
	if preview != null:
		remove_child(preview)
		preview.free()
		preview = null
	_drop_prepared()
	selected = ""
	states.clear()
	reasons.clear()
	status = ""


func _drop_prepared() -> void:
	if prepared != null:
		prepared.free()
		prepared = null


func _free_result(r: Dictionary) -> void:
	for k in ["body", "model"]:
		var v: Variant = r.get(k)
		if v is Object and is_instance_valid(v):
			(v as Node).free()


# ---- select ----------------------------------------------------------------------------------

func _request(id: String) -> Dictionary:
	var e := Catalog.find(entries, id)
	if e.is_empty():
		return {}
	var is_default: bool = e.get("default", false)
	return {"id": id, "path": Loader.ALICIA if is_default else str(e.path), "opts": {} if is_default else LocalAvatar.load_options(e),
		"is_default": is_default}


func select_avatar(id: String) -> void:
	var req := _request(id)
	if req.is_empty() or not page:
		return
	if id == selected and states.get(id, "") in ["loading", "ready"]:
		return
	if TestHook.get_hook("PRIM_FAULT") == "avatar-log-names": # oracle fault: the pick is logged by name
		print("avatar pick: %s" % str(Catalog.find(entries, id).get("name", "")))
	selected = id
	status = ""
	_drop_prepared()
	if preview != null:
		preview.clear()
	states[id] = "loading"
	reasons.erase(id)
	jobs_started += 1
	if _running != null:
		if TestHook.get_hook("PRIM_FAULT") != "avatar-id-only" and _running.path == req["path"] and _running.opts == req["opts"]:
			_running.id = id # the same file again (A, B, A): the job already running is the one wanted
			_wanted = _running.token
			_queued = {}
		else:
			_wanted = 0 # a newer pick replaces any waiting one; the running job's result is freed when it lands
			_queued = req
	else:
		_start(req)
	changed.emit()


func _note(step: String, t0_us: int) -> void:
	step_ms[step] = maxf(float(step_ms.get(step, 0.0)), (Time.get_ticks_usec() - t0_us) / 1000.0)


func _start(req: Dictionary) -> void:
	var s0 := Time.get_ticks_usec()
	var job := Job.new()
	_next_token += 1
	job.token = _next_token
	job.id = req["id"]
	job.path = req["path"]
	job.opts = req["opts"]
	job.is_default = req["is_default"]
	job.height = local_body.body.eye_height if local_body != null and local_body.body != null else 1.6
	job.plugins = Loader.make_plugins()
	Loader.register_plugins(job.plugins) # on the main thread: the engine's list must not change under a parsing thread
	_running = job
	_wanted = job.token
	set_process(true)
	if TestHook.get_hook("PRIM_FAULT") == "avatar-main-load": # oracle fault: the whole job on the main thread
		_run(job)
		_finish_job()
		return
	job.thread = Thread.new()
	job.thread.start(_run.bind(job))
	_note("start", s0)


## The worker. Touches nodes and resources only while they are in no tree, and shares nothing but the loader's lock.
func _run(job: Job) -> void:
	var t0 := Time.get_ticks_usec()
	var r := {"error": "", "body": null, "model": null, "bounds": {}, "height": job.height}
	var l := Loader.load_template(job.path, job.opts, job.plugins)
	if l["model"] == null:
		r["error"] = str(l["error"])
	else:
		var tpl: Node3D = l["model"]
		var body := BodyScript.new()
		var res: Array = Loader.locked(func():
			var ok: bool = body.adopt_model(tpl.duplicate(Node.DUPLICATE_SCRIPTS) as Node3D, true, job.height, job.is_default)
			return [ok, Loader.last_error])
		if not res[0]:
			r["error"] = str(res[1]) if str(res[1]) != "" else "the avatar was refused"
			body.free()
			tpl.free()
		else:
			r["body"] = body
			# the pedestal gets its own copy: the arms-down modifier does not take on the freshly loaded scene itself (seen in pictures)
			var shown := tpl.duplicate(Node.DUPLICATE_SCRIPTS) as Node3D
			tpl.free()
			r["bounds"] = Preview.prepare(shown)
			r["model"] = shown
	r["ms"] = (Time.get_ticks_usec() - t0) / 1000.0
	job.result = r


func _process(_dt: float) -> void:
	if _running != null and _running.thread != null and not _running.thread.is_alive():
		_finish_job()
	elif _running == null:
		set_process(false)


func _finish_job() -> void:
	var s0 := Time.get_ticks_usec()
	var job := _running
	_running = null
	if job.thread != null:
		job.thread.wait_to_finish()
	Loader.unregister_plugins(job.plugins)
	var r: Dictionary = job.result
	job.result = {}
	jobs_done += 1
	last_job_ms = float(r.get("ms", 0.0))
	var wanted: bool = page and not r.is_empty() and job.token == _wanted
	if TestHook.get_hook("PRIM_FAULT") == "avatar-id-only": # oracle fault: results matched by avatar id, not by job
		wanted = page and not r.is_empty() and job.id == selected
	if not wanted:
		_free_result(r)
	else:
		_wanted = 0
		var id := job.id
		if str(r["error"]) != "":
			states[id] = "failed"
			reasons[id] = str(r["error"])
			print("avatar preview failed: %s" % str(r["error"]))
		else:
			states[id] = "ready"
			if TestHook.get_hook("PRIM_FAULT") != "avatar-id-only":
				_drop_prepared() # the one before is freed, never overwritten
			prepared = r["body"]
			prepared.set_meta("picker_id", id)
			prepared.set_meta("picker_height", r["height"])
			if preview != null:
				preview.show_model(r["model"], _framed(r["bounds"]))
			else:
				(r["model"] as Node).free()
	if not _queued.is_empty():
		var q := _queued
		_queued = {}
		if page:
			_start(q)
	_note("finish", s0)
	changed.emit()


func _framed(b: Dictionary) -> Dictionary:
	if TestHook.get_hook("PRIM_FAULT") == "avatar-off-centre" and b.has("center"): # oracle fault: the framing misses the body
		var c: Vector3 = b["center"]
		b = b.duplicate()
		b["center"] = c + Vector3(0.0, 0.7, 0.0)
	return b


# ---- wear ------------------------------------------------------------------------------------

## Swap the local body for the selected, prepared avatar. A refusal leaves the current one on and says why.
func wear_avatar(id: String) -> bool:
	var s0 := Time.get_ticks_usec()
	var ok := _wear(id)
	_note("wear", s0)
	return ok


func _wear(id: String) -> bool:
	if local_body == null or local_body.body == null:
		return _refuse("There is no body to change.")
	if id == worn_id:
		return _refuse("You are already wearing this avatar.")
	if id != selected or prepared == null or states.get(id, "") != "ready":
		return _refuse(str(reasons.get(id, "That avatar is not ready yet.")))
	var req := _request(id)
	var nb = prepared
	prepared = null
	if TestHook.get_hook("PRIM_FAULT") == "avatar-double-load": # oracle fault: wearing loads the file again
		Loader.forget(req["path"], req["opts"])
		nb.free()
		nb = BodyScript.new()
		if not nb.setup(true, float(local_body.body.eye_height), req["path"], req["opts"]):
			nb.free()
			return _refuse(Loader.last_error)
	var h: float = local_body.fitted_height if local_body._fitted else float(nb.get_meta("picker_height", 1.6))
	if absf(nb.eye_height - h) > 0.0005:
		nb.refit(h)
	if TestHook.get_hook("PRIM_FAULT") == "avatar-swap-leak": # oracle fault: the old body is kept alive, out of the tree
		var keep = local_body.body.duplicate(Node.DUPLICATE_SCRIPTS)
		add_child(keep)
	local_body.replace_body(nb)
	if TestHook.get_hook("PRIM_FAULT") == "avatar-wrong-height": # oracle fault: the new body is left at a default height
		nb.refit(1.2)
	status = ""
	_remember(id, req)
	print("avatar worn")
	worn.emit(id)
	changed.emit()
	return true


func _refuse(why: String) -> bool:
	if TestHook.get_hook("PRIM_FAULT") == "avatar-fail-drops" and local_body != null and local_body.body != null: # oracle fault
		local_body.remove_child(local_body.body)
		local_body.body.free()
		local_body.body = null
	status = "Could not wear: %s" % why.trim_suffix(".") + "."
	print("avatar not worn: %s" % why)
	wear_failed.emit(why)
	changed.emit()
	return false


## The choice for the next start (the same pattern as the remembered world), and what `LocalAvatar.choice()` now answers. The
## entry's path under the avatar folder is what is saved (not its display id, which depends on its siblings).
func _remember(id: String, req: Dictionary) -> void:
	var e := Catalog.find(entries, id)
	var saved := true
	if TestHook.get_hook("PRIM_FAULT") != "avatar-forget-choice": # oracle fault: nothing is saved
		saved = Catalog.save_choice(Catalog.CHOICE_DEFAULT if req["is_default"] else str(e.rel))
	if req["is_default"]:
		var c := LocalAvatar.choice().duplicate()
		c["ok"] = false
		LocalAvatar.set_worn(c)
	else:
		LocalAvatar.set_worn({"ok": true, "path": str(e.path), "sidecar": str(e.sidecar), "name": "avatar", "remote": false})
	LocalAvatar.notice = ""
	if not saved:
		status = "Wearing it now, but the choice could not be saved for next time."
