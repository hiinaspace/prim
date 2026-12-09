extends Node
## The Avatars page's engine: the list (avatar_catalog.gd), the preview on the pedestal (avatar_preview.gd), wearing, and the
## remembered choice. main.gd makes one and hands it to the menu panel (`voice_panel.avatars`); the panel asks it for
## `avatars_report()` and calls `select_avatar(id)` / `wear_avatar(id)`, and tells it whether the page is open (`page_open`).
##
## Select (not wearing yet): a worker thread loads the file (parse and every loader limit and check), builds a Body from a
## copy of the loaded template (`Body.adopt_model`: the same validation and IK set-up as wearing) and a second copy for the
## pedestal (layers, arms down, bounds). The main thread then takes the template into the loader's cache, puts the copy in the
## preview and keeps the Body. Wear swaps that Body in for the local one (`LocalBody.replace_body`): no second load.
##
## What truly runs off the main thread: the file read, the glTF parse and scene build, the loader's checks, the Body's model
## set-up (IK build, mesh preparation) and the preview copy with its bounds. What runs on the main thread: registering and
## unregistering the importer's extensions (a global list that must not change while a thread parses), taking the template into
## the cache, adding the preview model to its SubViewport (GPU uploads happen there and in the render thread), and the swap.
## Their frame times are measured by the oracle (avatars_test.gd) and reported in the builder report.
##
## The preview and its SubViewport exist only while the Avatars page is open. Closing the page (or another page, or the menu)
## frees them and the prepared Body; a job still running is joined when it ends and its result dropped.
##
## Nothing here sends anything to a peer; the wire is unchanged. No path or file name is logged: counts and fixed reasons.

const Catalog := preload("res://avatar/avatar_catalog.gd")
const Loader := preload("res://avatar/alicia_loader.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Preview := preload("res://avatar/avatar_preview.gd")
const BodyScript := preload("res://avatar/body.gd")
const TestHook := preload("res://avatar/test_hook.gd")

signal changed
signal worn(id: String)
signal wear_failed(reason: String)

var local_body # LocalBody
var entries: Array = [] # Catalog entries
var hint := ""
var selected := "" # the entry on the pedestal (or loading)
var worn_id := Catalog.DEFAULT_ID
var states := {} # id -> "loading" | "ready" | "failed"
var reasons := {} # id -> fixed reason of a failed load
var status := ""
var preview # AvatarPreview, only while the page is open
var page := false
var prepared # a Body built by the job for the selected entry, not in the tree (null when none)
var jobs_started := 0
var jobs_done := 0
var last_job_ms := 0.0 # the worker's own time for the last job (not main-thread time)
var step_ms := {} # the longest main-thread step seen: start (extensions registered), finish (join, cache, preview), wear
var asked := "" # the configured avatar path ("" for none); tests set it

var _thread: Thread
var _job := {}
var _plugins: Array = []
var _queued := {} # the newest request while a job runs: {id, path, opts, is_default}
var _result := {}
var _sync_mode := false # fault: do the job on the main thread


func setup(lb) -> void:
	local_body = lb
	name = "AvatarPicker"
	if asked == "":
		asked = LocalAvatar.asked_path()
	refresh()
	worn_id = _worn_from_choice()
	set_process(true)


## Re-reads the folder: names and sizes only (nothing is opened, nothing loaded).
func refresh() -> void:
	var l := Catalog.list(asked)
	entries = l["entries"]
	hint = l["hint"]
	if int(l["skipped"]) > 0:
		print("avatar list: %d entries, %d skipped" % [entries.size(), int(l["skipped"])])
	else:
		print("avatar list: %d entries" % entries.size())
	if TestHook.get_hook("PRIM_FAULT") == "avatar-list-loads": # oracle fault: listing parses every avatar
		for e in entries:
			if str(e.path) != "":
				var r := Loader.load_template(str(e.path), LocalAvatar.load_options({"sidecar": e.sidecar}), [])
				if r["model"] != null:
					(r["model"] as Node).free()
	changed.emit()


func _worn_from_choice() -> String:
	var c := LocalAvatar.choice()
	if not c.get("ok", false):
		return Catalog.DEFAULT_ID
	for e in entries:
		if str(e.path) == str(c["path"]):
			return str(e.id)
	return Catalog.DEFAULT_ID


## The Avatars page's data, in the shape prim-view's AvatarsInfo reads.
func avatars_report() -> Dictionary:
	var out := []
	for e in entries:
		var st: String = states.get(e.id, "") if e.id == selected else ""
		out.append({"id": e.id, "name": e.name, "detail": e.detail, "state": st})
	var s := status
	if s == "" and selected != "" and states.get(selected, "") == "failed":
		s = "Could not load: %s." % str(reasons.get(selected, "the loader refused it")).trim_suffix(".")
	return {"entries": out, "selected": selected, "worn": worn_id, "status": s, "hint": hint}


# ---- the page opening and closing ------------------------------------------------------------

func page_open(on: bool) -> void:
	if on == page:
		return
	page = on
	if on:
		refresh()
		preview = Preview.new()
		add_child(preview)
		if selected != "" and states.get(selected, "") == "ready":
			selected = "" # the preview was freed with the page; start from nothing
		changed.emit()
	else:
		_close_preview()


func _close_preview() -> void:
	if TestHook.get_hook("PRIM_FAULT") == "avatar-preview-keep": # oracle fault: the preview outlives the page
		return
	if preview != null:
		remove_child(preview)
		preview.free()
		preview = null
	_drop_prepared()
	_queued = {}
	selected = ""
	states.clear()
	reasons.clear()
	status = ""
	Loader.trim(_keep())


func _drop_prepared() -> void:
	if prepared != null:
		prepared.free()
		prepared = null


## The templates worth keeping loaded: Alicia, the worn one, the selected one.
func _keep() -> Array:
	var keep := [[Loader.ALICIA, {}]]
	for id in [worn_id, selected]:
		var e := Catalog.find(entries, str(id))
		if not e.is_empty() and str(e.path) != "":
			keep.append([str(e.path), LocalAvatar.load_options(e)])
	return keep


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
	selected = id
	status = ""
	_drop_prepared()
	if preview != null:
		preview.clear()
	states[id] = "loading"
	reasons.erase(id)
	jobs_started += 1
	if _thread != null:
		_queued = req # a newer pick replaces any waiting one; the running job's result is dropped when it lands
	else:
		_start(req)
	changed.emit()


func _note(step: String, t0_us: int) -> void:
	step_ms[step] = maxf(float(step_ms.get(step, 0.0)), (Time.get_ticks_usec() - t0_us) / 1000.0)


func _start(req: Dictionary) -> void:
	var s0 := Time.get_ticks_usec()
	_job = req
	var t0 := Time.get_ticks_usec()
	var need_plugins := not Loader.has_template(req["path"], req["opts"])
	if need_plugins:
		_plugins = Loader.make_plugins()
		Loader.register_plugins(_plugins) # on the main thread: the engine's list must not change under a parsing thread
	_result = {}
	var height: float = local_body.body.eye_height if local_body != null and local_body.body != null else 1.6
	req["height"] = height
	if TestHook.get_hook("PRIM_FAULT") == "avatar-main-load": # oracle fault: the whole job on the main thread
		_run(req, need_plugins)
		_finish()
		return
	_thread = Thread.new()
	_thread.start(_run.bind(req, need_plugins))
	_job["t0"] = t0
	_note("start", s0)


## The worker. Touches nodes only while they are in no tree.
func _run(req: Dictionary, loaded_here: bool) -> void:
	var t0 := Time.get_ticks_usec()
	var r := {"id": req["id"], "path": req["path"], "opts": req["opts"], "error": "", "template": null, "body": null, "model": null,
		"bounds": {}, "height": req["height"]}
	var tpl: Node3D = null
	if loaded_here:
		var l := Loader.load_template(req["path"], req["opts"], _plugins)
		if l["model"] == null:
			r["error"] = str(l["error"])
		else:
			tpl = l["model"]
			r["template"] = tpl
	else:
		tpl = Loader.instantiate_cached(req["path"], req["opts"]) # a copy: freed below, the cache keeps its template
		r["copy_of_cached"] = true
	if tpl != null:
		var src: Node3D = tpl if loaded_here else tpl
		var body := BodyScript.new()
		var ok: bool = body.adopt_model(src.duplicate(Node.DUPLICATE_SCRIPTS) as Node3D, true, req["height"], req["is_default"])
		if not ok:
			r["error"] = Loader.last_error if Loader.last_error != "" else "the avatar was refused"
			body.free()
		else:
			r["body"] = body
			var m := src.duplicate(Node.DUPLICATE_SCRIPTS) as Node3D
			r["bounds"] = Preview.prepare(m)
			r["model"] = m
		if not loaded_here:
			src.free()
	r["ms"] = (Time.get_ticks_usec() - t0) / 1000.0
	_result = r


func _process(_dt: float) -> void:
	if _thread != null and not _thread.is_alive():
		_finish()


func _finish() -> void:
	var s0 := Time.get_ticks_usec()
	if _thread != null:
		_thread.wait_to_finish()
		_thread = null
	if not _plugins.is_empty():
		Loader.unregister_plugins(_plugins)
		_plugins = []
	var r := _result
	_result = {}
	jobs_done += 1
	last_job_ms = float(r.get("ms", 0.0))
	var id := str(r.get("id", ""))
	var stale := id != selected or not page or r.is_empty()
	if r.get("template") != null:
		if str(r.get("error", "")) == "" and not stale:
			Loader.adopt(r["path"], r["opts"], r["template"])
		else:
			(r["template"] as Node).free() # refused or no longer wanted: fully released
	if stale:
		if r.get("body") != null:
			r["body"].free()
		if r.get("model") != null:
			(r["model"] as Node).free()
	elif str(r["error"]) != "":
		states[id] = "failed"
		reasons[id] = str(r["error"])
		print("avatar preview failed: %s" % str(r["error"]))
	else:
		states[id] = "ready"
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
	elif page:
		Loader.trim(_keep())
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
	worn_id = id
	status = ""
	_remember(id, req)
	Loader.trim(_keep())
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


## The choice for the next start (the same pattern as the remembered world), and what `LocalAvatar.choice()` now answers.
func _remember(id: String, req: Dictionary) -> void:
	if TestHook.get_hook("PRIM_FAULT") != "avatar-forget-choice": # oracle fault: nothing is saved
		Catalog.save_choice(id)
	if req["is_default"]:
		var c := LocalAvatar.choice().duplicate()
		c["ok"] = false
		LocalAvatar.set_worn(c)
	else:
		var e := Catalog.find(entries, id)
		LocalAvatar.set_worn({"ok": true, "path": str(e.path), "sidecar": str(e.sidecar), "name": "avatar", "remote": false})
	LocalAvatar.notice = ""
