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

const MAX_BYTES := 32 * 1024 * 1024
const ALICIA := "res://avatar/models/alicia.vrm"
const REQUIRED := ["Hips", "Spine", "Head", "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightUpperArm",
	"RightLowerArm", "RightHand", "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "RightUpperLeg", "RightLowerLeg", "RightFoot"]

static var skip_rotate := false # see the header; part of the cache key
static var _cache := {} # path -> template Node3D (never in the tree; instances are duplicates)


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


static func instantiate(path: String = ALICIA) -> Node3D:
	var key := "%s|%s" % [path, skip_rotate]
	if not _cache.has(key):
		var t := _load(path)
		if t == null:
			return null
		_cache[key] = t
	return (_cache[key] as Node3D).duplicate(Node.DUPLICATE_SCRIPTS) as Node3D


static func _load(path: String) -> Node3D:
	last_error = ""
	var file := FileAccess.open(path, FileAccess.READ)
	if file == null:
		last_error = "cannot open %s" % path
		return null
	var size := file.get_length()
	if size < 28 or size > MAX_BYTES:
		last_error = "avatar file size %d outside 28..%d" % [size, MAX_BYTES]
		return null
	var bytes := file.get_buffer(size)
	if bytes.size() != size or bytes.decode_u32(0) != 0x46546c67 or bytes.decode_u32(4) != 2 or bytes.decode_u32(8) != size:
		last_error = "not a binary glTF"
		return null
	var json_size := bytes.decode_u32(12)
	if bytes.decode_u32(16) != 0x4e4f534a or json_size > 4 * 1024 * 1024 or json_size + 28 > size:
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
	if document.get("nodes", []).size() > 4096 or document.get("images", []).size() > 64 or document.get("materials", []).size() > 128:
		last_error = "avatar exceeds the local complexity limits"
		return null
	preload("res://addons/vrm/vrm_utils.gd").skip_rotate = skip_rotate
	var gltf := GLTFDocument.new()
	var plugins: Array[GLTFDocumentExtension] = [
		preload("res://addons/vrm/vrm_extension.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_node_constraint.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_springBone.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_materials_mtoon.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_materials_hdr_emissiveMultiplier.gd").new(),
		preload("res://addons/vrm/1.0/VRMC_vrm.gd").new(),
	]
	for plugin in plugins:
		GLTFDocument.register_gltf_document_extension(plugin, true)
	var state := GLTFState.new()
	state.handle_binary_image = GLTFState.HANDLE_BINARY_EMBED_AS_UNCOMPRESSED
	state.set_additional_data("vrm/head_hiding_method", 3) # BothLayers
	state.set_additional_data("vrm/first_person_layers", 2)
	state.set_additional_data("vrm/third_person_layers", 4)
	var err := gltf.append_from_buffer(bytes, "", state, 16) # IMPORT_USE_NAMED_SKIN_BINDS
	var model: Node3D = gltf.generate_scene(state) if err == OK else null
	for plugin in plugins:
		GLTFDocument.unregister_gltf_document_extension(plugin)
	if model == null:
		last_error = "the VRM importer could not load %s" % path
		return null
	var sk := find_skeleton(model)
	if sk == null:
		model.free()
		last_error = "no humanoid skeleton"
		return null
	for bone in REQUIRED:
		if sk.find_bone(bone) < 0:
			model.free()
			last_error = "missing humanoid bone " + bone
			return null
	return model
