extends RefCounted
## Loads a VRM at runtime (GLTFDocument + the godot-vrm extensions in res://addons/vrm), no editor
## import step: ported from the old client's project/avatars/runtime_vrm.gd. AV1 loads exactly one
## file, Alicia Solid (res://avatar/models/alicia.vrm, DWANGO sample terms, see ATTRIBUTION.md there);
## the same entry point takes a path so later rounds can load others.
##
## Two fixes carried over from the avatar probe (a local prim-avatar-probe checkout, f79c679 and ed4e05c):
##  * retarget: godot-vrm rotates every bone into a normalised T-pose and collapses the skirt and twist
##    bones of avatars exported by ndmf-vrm-exporter. The probe flipped the addon's "short circuit
##    the rotations" switch. It is a static flag here (patched in addons/vrm/vrm_utils.gd,
##    `VRMUtils.skip_rotate`; set from `AliciaLoader.skip_rotate` before a load); Alicia keeps the addon's normal path (she is already normalised and
##    the RenIK driver assumes it); `skip_rotate = true` is for exported avatars such as Sana (AV2).
##  * colliders: the probe's SpringBoneSimulator3D candidate needed its SpringBoneCollision3D nodes
##    parented under the simulator, not the skeleton. godot-vrm's own spring code (VRMSecondary)
##    keeps colliders as data on the secondary node, not as scene nodes, so there is nothing to
##    reparent here; this note is where AV2 should look if it moves to SpringBoneSimulator3D.

const MAX_BYTES := 512 * 1024 * 1024 # sanity limit on the .vrm of the owner's own avatar (see docs/LOCAL_AVATAR.md)
const MAX_JSON_CHUNK := 16 * 1024 * 1024
const MAX_NODES := 16384
const MAX_IMAGES := 256
const MAX_VRM_MATERIALS := 512
const Guard := preload("res://avatar/avatar_guard.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const ALICIA := "res://avatar/models/alicia.vrm"
const REQUIRED := ["Hips", "Spine", "Head", "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightUpperArm",
	"RightLowerArm", "RightHand", "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "RightUpperLeg", "RightLowerLeg", "RightFoot"]

static var skip_rotate := false # see the header; part of the cache key
static var max_bytes := MAX_BYTES # the file size limit; a test lowers it to make a "too big" avatar from a small file
static var loads := 0 # how many files were actually parsed (a cached template is not a load)
static var _cache := {} # path -> template Node3D (never in the tree; instances are duplicates)
static var _lock := Mutex.new() # one parse at a time: the VRM importer's flags (VRMUtils.skip_rotate) are global


static func find_skeleton(node: Node) -> Skeleton3D:
	if node is Skeleton3D and (node as Skeleton3D).find_bone("Hips") >= 0:
		return node
	for child in node.get_children():
		var found := find_skeleton(child)
		if found:
			return found
	return null


## A fresh instance of the avatar at `path` (default Alicia), or null (error in `last_error`).
static var last_error := ""


## `opts` (AV2, see local_avatar.gd): skip_rotate (bool), sidecar (path of the lilToon sidecar, "" for none).
static func _key(path: String, opts: Dictionary) -> String:
	return "%s|%s|%s" % [path, opts.get("skip_rotate", skip_rotate), opts.get("sidecar", "")]


## Drops the cached template for this avatar (a rejected avatar is fully released).
static func forget(path: String, opts: Dictionary = {}) -> void:
	var key := _key(path, opts)
	if _cache.has(key):
		var t: Variant = _cache[key]
		_cache.erase(key)
		if t is Node and is_instance_valid(t):
			(t as Node).free()


## Drops every cached template except those of `keep`, a list of [path, opts] pairs (the cache stays bounded).
static func trim(keep: Array) -> int:
	var keys := {}
	for k in keep:
		keys[_key(k[0], k[1])] = true
	var dropped := 0
	for key in _cache.keys():
		if not keys.has(key):
			var t: Variant = _cache[key]
			_cache.erase(key)
			if t is Node and is_instance_valid(t):
				(t as Node).free()
			dropped += 1
	return dropped


static func cache_size() -> int:
	return _cache.size()


static func instantiate(path: String = ALICIA, opts: Dictionary = {}) -> Node3D:
	var key := _key(path, opts)
	if not _cache.has(key):
		var t := _load(path, opts)
		if t == null:
			return null
		_cache[key] = t
	return (_cache[key] as Node3D).duplicate(Node.DUPLICATE_SCRIPTS) as Node3D


static func _load(path: String, opts: Dictionary = {}, preset: Array = []) -> Node3D:
	_lock.lock()
	var m := _load_locked(path, opts, preset)
	_lock.unlock()
	return m


## The VRM importer's extensions, a fresh set. `register_plugins` adds them to the engine's list and must run on the main
## thread (that list is not safe to change while another thread parses a file); `unregister_plugins` takes them out again.
static func make_plugins() -> Array:
	var plugins: Array[GLTFDocumentExtension] = [
		preload("res://addons/vrm/vrm_extension.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_node_constraint.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_springBone.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_materials_mtoon.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_materials_hdr_emissiveMultiplier.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_vrm.gd").new(),
	]
	return plugins


static func register_plugins(plugins: Array) -> void:
	for plugin in plugins:
		GLTFDocument.register_gltf_document_extension(plugin, true)


static func unregister_plugins(plugins: Array) -> void:
	for plugin in plugins:
		GLTFDocument.unregister_gltf_document_extension(plugin)


## A template for the file, parsed here and now (any thread), the importer's extensions `plugins` having been registered by
## the caller on the main thread (`register_plugins`). Returns {model, error}: nothing is cached; the main thread hands the
## model to `adopt` (the cache) or frees it.
static func load_template(path: String, opts: Dictionary, plugins: Array) -> Dictionary:
	_lock.lock()
	var m := _load_locked(path, opts, plugins)
	var err := last_error
	_lock.unlock()
	return {"model": m, "error": err}


## Keep a template `load_template` made (the main thread). An existing one for the key stays and the new one is freed.
static func adopt(path: String, opts: Dictionary, model: Node3D) -> void:
	var key := _key(path, opts)
	if _cache.has(key):
		model.free()
	else:
		_cache[key] = model


static func has_template(path: String, opts: Dictionary = {}) -> bool:
	return _cache.has(_key(path, opts))


## A fresh instance from the cached template; null when there is none (nothing is loaded).
static func instantiate_cached(path: String, opts: Dictionary = {}) -> Node3D:
	var key := _key(path, opts)
	return (_cache[key] as Node3D).duplicate(Node.DUPLICATE_SCRIPTS) as Node3D if _cache.has(key) else null


static func _load_locked(path: String, opts: Dictionary, preset: Array) -> Node3D:
	last_error = ""
	loads += 1
	var rotate_off: bool = opts.get("skip_rotate", skip_rotate)
	var file := FileAccess.open(path, FileAccess.READ)
	if file == null:
		last_error = "the avatar file cannot be opened"
		return null
	var size := file.get_length()
	if size < 28 or size > max_bytes:
		last_error = "the avatar file size is outside the allowed range (28 bytes to %d MiB)" % maxi(1, max_bytes >> 20)
		return null
	var bytes := file.get_buffer(size)
	if bytes.size() != size or bytes.decode_u32(0) != 0x46546c67 or bytes.decode_u32(4) != 2 or bytes.decode_u32(8) != size:
		last_error = "not a binary glTF"
		return null
	var json_size := bytes.decode_u32(12)
	if bytes.decode_u32(16) != 0x4e4f534a or json_size > MAX_JSON_CHUNK or json_size + 28 > size:
		last_error = "bad JSON chunk"
		return null
	var document: Variant = JSON.parse_string(bytes.slice(20, 20 + json_size).get_string_from_utf8())
	if not document is Dictionary or not document.get("extensions") is Dictionary:
		last_error = "VRM metadata is missing"
		return null
	var ext: Dictionary = document.extensions
	if not ext.has("VRM") and not ext.has("VRMC_vrm"):
		last_error = "not a VRM"
		return null
	if document.get("nodes", []).size() > MAX_NODES or document.get("images", []).size() > MAX_IMAGES or document.get("materials", []).size() > MAX_VRM_MATERIALS:
		last_error = "avatar exceeds the local complexity limits"
		return null
	preload("res://addons/vrm/vrm_utils.gd").skip_rotate = rotate_off
	var gltf := GLTFDocument.new()
	var own := preset.is_empty() # a caller that registered its own set (on the main thread) leaves that to the caller
	var plugins: Array = make_plugins() if own else preset
	if own:
		register_plugins(plugins)
	var state := GLTFState.new()
	state.handle_binary_image = GLTFState.HANDLE_BINARY_EMBED_AS_UNCOMPRESSED
	state.set_additional_data("vrm/head_hiding_method", 3) # BothLayers
	state.set_additional_data("vrm/first_person_layers", 2)
	state.set_additional_data("vrm/third_person_layers", 4)
	var err := gltf.append_from_buffer(bytes, "", state, 16) # IMPORT_USE_NAMED_SKIN_BINDS
	var model: Node3D = gltf.generate_scene(state) if err == OK else null
	if own:
		unregister_plugins(plugins)
	if model == null:
		last_error = "the VRM importer could not load the avatar"
		return null
	var sk := find_skeleton(model)
	if sk == null:
		model.free()
		last_error = "the avatar has no humanoid skeleton (it needs the VRM humanoid bones)"
		return null
	for bone in REQUIRED:
		if sk.find_bone(bone) < 0:
			model.free()
			last_error = "the avatar is missing the humanoid bone %s" % bone
			return null
	var rest_why := Guard.rest_problem(sk) # nothing may write a pose from a broken rest
	if rest_why != "":
		model.free()
		last_error = rest_why
		return null
	if opts.has("scramble"): # test only: give the humanoid bones foreign orientations (rig_normalize.scramble)
		preload("res://avatar/rig_normalize.gd").scramble(model, sk, int(opts["scramble"]), 60.0)
	if (rotate_off or opts.get("normalize", false)) and TestHook.get_hook("PRIM_FAULT") != "no-normalize":
		# An exporter-made rig keeps its own bone orientations; bring the humanoid ones to what the IK expects.
		var rep: Dictionary = preload("res://avatar/rig_normalize.gd").normalize(model, sk)
		model.set_meta("prim_normalize", rep)
	var sidecar_path: String = opts.get("sidecar", "")
	if sidecar_path != "":
		var why := Guard.file_problem(sidecar_path, Guard.MAX_SIDECAR_BYTES)
		var j: Variant = null
		if why == "":
			var sf := FileAccess.open(sidecar_path, FileAccess.READ)
			var sbytes := sf.get_buffer(Guard.MAX_SIDECAR_BYTES + 1) if sf != null else PackedByteArray()
			if sbytes.size() <= Guard.MAX_SIDECAR_BYTES:
				j = JSON.parse_string(sbytes.get_string_from_utf8())
		var bad := Guard.sidecar_problem(j)
		if why != "" or bad != "":
			model.free()
			last_error = "the avatar's material sidecar is unusable (%s)" % (("it is " + why) if why != "" else bad)
			return null
		var cleaned := Guard.clean_sidecar(j)
		j = cleaned["sidecar"]
		var sm = preload("res://avatar/sidecar_materials.gd").new(j, sidecar_path.get_base_dir())
		sm.report["skipped_materials"] = cleaned["skipped"]
		var n: int = sm.apply(model)
		model.set_meta("prim_materials", {"replaced": n, "report": sm.report})
		var av: Variant = (j as Dictionary).get("avatar")
		if av is Dictionary and (av as Dictionary).has("view_position_root_local") and (av as Dictionary).has("head_bone_world"):
			var v: Array = av["view_position_root_local"]
			var h: Array = av["head_bone_world"]
			model.set_meta("prim_view_offset", Vector3(v[0] - h[0], v[1] - h[1], v[2] - h[2]))
			model.set_meta("prim_view_source", "sidecar")
	if TestHook.get_hook("PRIM_FAULT") == "bad-eye": # oracle fault: the eye point is 12 cm off
		model.set_meta("prim_view_offset", (model.get_meta("prim_view_offset", Vector3(0, 0.023, -0.015)) as Vector3) + Vector3(0, 0.12, 0))
	# Validate once, before any IK runs. Eye offset: the sidecar's, the fault's, or (no sidecar, VRM's own eye bones) 0 here;
	# Body.setup checks the eye-bone case again once it has computed it.
	var vo: Variant = model.get_meta("prim_view_offset", Guard.eye_mid_offset(sk) if path != ALICIA else null)
	var rig_why := Guard.rig_problem(sk, REQUIRED, vo if vo != null else Vector3.ZERO)
	if rig_why != "":
		model.free()
		last_error = rig_why
		return null
	return model
