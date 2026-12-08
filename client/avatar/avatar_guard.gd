extends RefCounted
## Bounds and sanity checks for an avatar that comes from the owner's own disk: a folder is not trusted to be small,
## inside itself, or well formed. Nothing here names a file, folder or material in a message: callers get counts and
## fixed phrases only (what the owner picked must not end up in a log that gets exported).

const MAX_SIDECAR_BYTES := 1024 * 1024
const MAX_TEXTURE_FILE_BYTES := 32 * 1024 * 1024
const MAX_TEXTURE_SIDE := 4096
const MAX_TEXTURE_PIXELS := 4096 * 4096
const MAX_TEXTURES := 64
const MAX_DECODED_TOTAL := 384 * 1024 * 1024 # all textures together, decoded with mipmaps (RGBA8 x 4/3)
const MIN_SEGMENT := 0.005 # metres: a limb segment shorter than this is not a limb
const MIN_EYE_HEIGHT := 0.2 # metres: head bone height plus eye offset at scale 1, the divisor of the fit scale
const MAX_EYE_HEIGHT := 10.0


## True if `p` (absolute) is a symbolic link.
static func is_link(p: String) -> bool:
	var d := DirAccess.open(p.get_base_dir())
	return d != null and d.is_link(p.get_file())


## True if `p` (absolute) is a symlink, or any directory between `base` and `p` is. `base` itself is the owner's choice.
static func has_link_below(base: String, p: String) -> bool:
	var rel := p.substr(base.length()).trim_prefix("/")
	var cur := base
	for part in rel.split("/", false):
		cur = cur.path_join(part)
		if is_link(cur):
			return true
	return false


## The absolute path of `rel` (a path a sidecar names) if it stays inside `base`, with no `..` escape and no
## symlink on the way; "" otherwise.
static func contained(base: String, rel: String) -> String:
	if rel == "" or rel.contains("://") or rel.contains(":") or rel.contains("\u0000"):
		return ""
	var r := rel.replace("\\", "/")
	if r.begins_with("/") or r.is_absolute_path():
		return ""
	var b := base.simplify_path()
	var full := b.path_join(r).simplify_path()
	if not full.begins_with(b + "/"):
		return ""
	if has_link_below(b, full):
		return ""
	return full


## A regular file we may open: exists, is not a symlink. `size_cap` < 0: no size check. Returns "" or a fixed reason.
static func file_problem(path: String, size_cap: int) -> String:
	if not FileAccess.file_exists(path):
		return "missing"
	if is_link(path):
		return "a symbolic link"
	if size_cap >= 0:
		var f := FileAccess.open(path, FileAccess.READ)
		if f == null:
			return "unreadable"
		if f.get_length() > size_cap:
			return "too large"
	return ""


## Image width and height from the file's own header, without decoding it: PNG and JPEG only. (0, 0) when unknown.
static func image_dims(bytes: PackedByteArray) -> Vector2i:
	if bytes.size() >= 24 and bytes[0] == 0x89 and bytes[1] == 0x50 and bytes[2] == 0x4E and bytes[3] == 0x47:
		return Vector2i(_be32(bytes, 16), _be32(bytes, 20))
	if bytes.size() >= 4 and bytes[0] == 0xFF and bytes[1] == 0xD8:
		var i := 2
		while i + 9 < bytes.size():
			if bytes[i] != 0xFF:
				return Vector2i.ZERO
			var m := bytes[i + 1]
			if m == 0xFF:
				i += 1
				continue
			if m == 0xD8 or m == 0x01 or (m >= 0xD0 and m <= 0xD7):
				i += 2
				continue
			var seg := (bytes[i + 2] << 8) | bytes[i + 3]
			if (m >= 0xC0 and m <= 0xCF) and m != 0xC4 and m != 0xC8 and m != 0xCC:
				return Vector2i((bytes[i + 7] << 8) | bytes[i + 8], (bytes[i + 5] << 8) | bytes[i + 6])
			i += 2 + seg
	return Vector2i.ZERO


static func _be32(b: PackedByteArray, o: int) -> int:
	return (b[o] << 24) | (b[o + 1] << 16) | (b[o + 2] << 8) | b[o + 3]


static func _num(v: Variant) -> bool:
	return (v is float or v is int) and is_finite(float(v))


static func _nums(v: Variant, n: int) -> bool:
	if not v is Array or (v as Array).size() != n:
		return false
	for x in v:
		if not _num(x):
			return false
	return true


## "" if the sidecar has the shape sidecar_materials.gd reads, else a fixed phrase (no names from the file).
static func sidecar_problem(j: Variant) -> String:
	if not j is Dictionary or not (j as Dictionary).get("materials") is Array:
		return "the material sidecar is not valid"
	var mats: Array = j["materials"]
	if mats.size() > 128:
		return "the material sidecar has too many materials"
	for m in mats:
		if not m is Dictionary or not (m as Dictionary).get("key") is String or not (m as Dictionary).get("shader") is String:
			return "a material in the sidecar is malformed"
		for sect in ["floats", "colors", "vectors", "textures"]:
			if not (m as Dictionary).get(sect) is Dictionary:
				return "a material in the sidecar is malformed"
		for k in m["floats"]:
			if not _num(m["floats"][k]):
				return "a material in the sidecar is malformed"
		for k in m["colors"]:
			if not _nums(m["colors"][k], 4):
				return "a material in the sidecar is malformed"
		for k in m["vectors"]:
			if not _nums(m["vectors"][k], 4):
				return "a material in the sidecar is malformed"
		for k in m["textures"]:
			var td: Variant = m["textures"][k]
			if not td is Dictionary or not _nums((td as Dictionary).get("scale"), 2) or not _nums((td as Dictionary).get("offset"), 2):
				return "a material in the sidecar is malformed"
			var t: Variant = (td as Dictionary).get("texture")
			if t != null and not (t is Dictionary and ((t as Dictionary).get("file") == null or (t as Dictionary).get("file") is String)):
				return "a material in the sidecar is malformed"
	var av: Variant = (j as Dictionary).get("avatar")
	if av is Dictionary and (av as Dictionary).has("view_position_root_local") and (av as Dictionary).has("head_bone_world"):
		if not _nums(av["view_position_root_local"], 3) or not _nums(av["head_bone_world"], 3):
			return "the sidecar's eye position is malformed"
	return ""


## "" if the rig can be solved, else a fixed phrase. Looks at the required humanoid bones' rest pose only.
static func rig_problem(sk: Skeleton3D, required: Array, view_offset: Vector3) -> String:
	for nm in required:
		var bi := sk.find_bone(nm)
		var t := sk.get_bone_global_rest(bi)
		if not (t.origin.is_finite() and t.basis.x.is_finite() and t.basis.y.is_finite() and t.basis.z.is_finite()):
			return "the avatar's skeleton has a broken bone transform"
		if absf(t.basis.determinant()) < 1e-6:
			return "the avatar's skeleton has a flattened bone"
	for seg in [["LeftUpperArm", "LeftLowerArm"], ["LeftLowerArm", "LeftHand"], ["RightUpperArm", "RightLowerArm"], ["RightLowerArm", "RightHand"],
			["LeftUpperLeg", "LeftLowerLeg"], ["LeftLowerLeg", "LeftFoot"], ["RightUpperLeg", "RightLowerLeg"], ["RightLowerLeg", "RightFoot"]]:
		var a := sk.get_bone_global_rest(sk.find_bone(seg[0])).origin
		var b := sk.get_bone_global_rest(sk.find_bone(seg[1])).origin
		if a.distance_to(b) < MIN_SEGMENT:
			return "the avatar's skeleton has a limb segment of no length"
	if not view_offset.is_finite() or view_offset.length() > 2.0:
		return "the avatar's eye position is not usable"
	return eye_problem(sk.get_bone_global_rest(sk.find_bone("Head")).origin.y + view_offset.y)


## The divisor of the fit scale (head bone height plus eye offset, at scale 1).
static func eye_problem(eye_h: float) -> String:
	if not is_finite(eye_h) or eye_h < MIN_EYE_HEIGHT or eye_h > MAX_EYE_HEIGHT:
		return "the avatar's eye height is not usable"
	return ""
