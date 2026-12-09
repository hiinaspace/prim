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


## Format and size of an image from its own header, without decoding it: {"fmt", "w", "h"}, or {} when the format is
## not one whose header can be bounded cheaply (EXR, HDR, SVG and anything unknown). `ext` is the file extension, used
## only for TGA, which has no magic number. The formats are the ones Image.load_from_file takes, less those.
static func image_info(bytes: PackedByteArray, ext: String) -> Dictionary:
	var n := bytes.size()
	if n >= 24 and bytes[0] == 0x89 and bytes[1] == 0x50 and bytes[2] == 0x4E and bytes[3] == 0x47:
		return {"fmt": "png", "w": _be32(bytes, 16), "h": _be32(bytes, 20)}
	if n >= 4 and bytes[0] == 0xFF and bytes[1] == 0xD8:
		var d := _jpeg_dims(bytes)
		return {"fmt": "jpg", "w": d.x, "h": d.y} if d.x > 0 else {}
	if n >= 30 and bytes.slice(0, 4).get_string_from_ascii() == "RIFF" and bytes.slice(8, 12).get_string_from_ascii() == "WEBP":
		var tag := bytes.slice(12, 16).get_string_from_ascii()
		if tag == "VP8X":
			return {"fmt": "webp", "w": 1 + (bytes[24] | (bytes[25] << 8) | (bytes[26] << 16)), "h": 1 + (bytes[27] | (bytes[28] << 8) | (bytes[29] << 16))}
		if tag == "VP8L" and bytes[20] == 0x2F:
			var bits := bytes[21] | (bytes[22] << 8) | (bytes[23] << 16) | (bytes[24] << 24)
			return {"fmt": "webp", "w": 1 + (bits & 0x3FFF), "h": 1 + ((bits >> 14) & 0x3FFF)}
		if tag == "VP8 " and bytes[23] == 0x9D and bytes[24] == 0x01 and bytes[25] == 0x2A:
			return {"fmt": "webp", "w": (bytes[26] | (bytes[27] << 8)) & 0x3FFF, "h": (bytes[28] | (bytes[29] << 8)) & 0x3FFF}
		return {}
	if n >= 26 and bytes[0] == 0x42 and bytes[1] == 0x4D:
		var dib := _le32(bytes, 14)
		if dib == 12:
			return {"fmt": "bmp", "w": bytes[18] | (bytes[19] << 8), "h": bytes[20] | (bytes[21] << 8)}
		if dib >= 40:
			var w := _le32(bytes, 18)
			var h := _le32(bytes, 22)
			if w >= 0x80000000:
				w = 0x100000000 - w
			if h >= 0x80000000:
				h = 0x100000000 - h # a negative height means top-down
			return {"fmt": "bmp", "w": w, "h": h}
		return {}
	if n >= 128 and bytes.slice(0, 4).get_string_from_ascii() == "DDS ":
		return {"fmt": "dds", "w": _le32(bytes, 16), "h": _le32(bytes, 12)}
	if ext == "tga" and n >= 18 and bytes[2] in [1, 2, 3, 9, 10, 11] and bytes[16] in [8, 15, 16, 24, 32]:
		return {"fmt": "tga", "w": bytes[12] | (bytes[13] << 8), "h": bytes[14] | (bytes[15] << 8)}
	return {}


static func _jpeg_dims(bytes: PackedByteArray) -> Vector2i:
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


## Decode `bytes` of a format image_info named; null on failure.
static func decode(bytes: PackedByteArray, fmt: String) -> Image:
	var img := Image.new()
	var err := ERR_FILE_UNRECOGNIZED
	match fmt:
		"png": err = img.load_png_from_buffer(bytes)
		"jpg": err = img.load_jpg_from_buffer(bytes)
		"webp": err = img.load_webp_from_buffer(bytes)
		"tga": err = img.load_tga_from_buffer(bytes)
		"bmp": err = img.load_bmp_from_buffer(bytes)
		"dds": err = img.load_dds_from_buffer(bytes)
	return img if err == OK else null


static func _le32(b: PackedByteArray, o: int) -> int:
	return b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)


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
