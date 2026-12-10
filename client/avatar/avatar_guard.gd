extends RefCounted
## Bounds and sanity checks for an avatar that comes from the owner's own disk: a folder is not trusted to be small,
## inside itself, or well formed. Nothing here names a file, folder or material in a message: callers get counts and
## fixed phrases only (what the owner picked must not end up in a log that gets exported).

## SANITY limits for accidents (a wrong folder, a 3 GB file, a broken export), generous for ordinary VRChat-style
## avatars. They are NOT a security boundary: a deliberately hostile file can still make the engine's decoders
## allocate a lot. Avatars from other people must not go through this loader.
const MAX_SIDECAR_BYTES := 4 * 1024 * 1024
const MAX_MATERIALS := 512
const MAX_TEXTURE_FILE_BYTES := 128 * 1024 * 1024
const MAX_TEXTURE_SIDE := 8192
const MAX_TEXTURE_PIXELS := 8192 * 8192
const MAX_TEXTURES := 256
const MAX_DECODED_TOTAL := 2 * 1024 * 1024 * 1024 # all textures together, decoded with mipmaps (RGBA8 x 4/3)
const MAX_COORD := 100.0 # metres: a bone rest origin or eye offset beyond this is not a body
const MIN_SEGMENT := 0.005 # metres: a limb segment shorter than this is not a limb
const MIN_EYE_HEIGHT := 0.05 # metres: head bone height plus eye offset at scale 1, the divisor of the fit scale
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


static func _material_ok(m: Variant) -> bool:
	if not m is Dictionary or not (m as Dictionary).get("key") is String or not (m as Dictionary).get("shader") is String:
		return false
	for sect in ["floats", "colors", "vectors", "textures"]:
		if not (m as Dictionary).get(sect) is Dictionary:
			return false
	for k in m["floats"]:
		if not _num(m["floats"][k]):
			return false
	for k in m["colors"]:
		if not _nums(m["colors"][k], 4):
			return false
	for k in m["vectors"]:
		if not _nums(m["vectors"][k], 4):
			return false
	for k in m["textures"]:
		var td: Variant = m["textures"][k]
		if not td is Dictionary or not (td as Dictionary).has("texture") or not _nums((td as Dictionary).get("scale"), 2) or not _nums((td as Dictionary).get("offset"), 2):
			return false
		var t: Variant = (td as Dictionary).get("texture")
		if t != null and not (t is Dictionary and ((t as Dictionary).get("file") == null or (t as Dictionary).get("file") is String)):
			return false
	return true


## Whole-file problems only ("" if usable, else a fixed phrase): not an object, no materials array, a malformed eye
## position. Individual malformed or surplus materials are not a problem: `clean_sidecar` drops them.
static func sidecar_problem(j: Variant) -> String:
	if not j is Dictionary or not (j as Dictionary).get("materials") is Array:
		return "the material sidecar is not valid"
	var av: Variant = (j as Dictionary).get("avatar")
	if av is Dictionary and (av as Dictionary).has("view_position_root_local") and (av as Dictionary).has("head_bone_world"):
		if not _nums(av["view_position_root_local"], 3) or not _nums(av["head_bone_world"], 3):
			return "the sidecar's eye position is malformed"
	return ""


## The sidecar with only its well-formed materials (at most MAX_MATERIALS); `skipped` counts what was dropped.
static func clean_sidecar(j: Dictionary) -> Dictionary:
	var keep: Array = []
	var skipped := 0
	for m in j["materials"]:
		if keep.size() < MAX_MATERIALS and _material_ok(m):
			keep.append(m)
		else:
			skipped += 1
	var out := j.duplicate()
	out["materials"] = keep
	return {"sidecar": out, "skipped": skipped}


static func _xform_problem(t: Transform3D, must_invert: bool = true) -> String:
	if not (t.origin.is_finite() and t.basis.x.is_finite() and t.basis.y.is_finite() and t.basis.z.is_finite()):
		return "the avatar's skeleton has a broken bone transform"
	if t.origin.length() > MAX_COORD or t.basis.x.length() > MAX_COORD or t.basis.y.length() > MAX_COORD or t.basis.z.length() > MAX_COORD:
		return "the avatar's skeleton has an absurd bone transform"
	if must_invert and absf(t.basis.determinant()) < 1e-12:
		return "the avatar's skeleton has a flattened bone"
	return ""


## Before anything writes a pose: every bone's local and global rest is finite and bounded, and every bone the
## normaliser or the IK inverts (humanoid bones, fingers included, and any bone with children) is invertible.
static func rest_problem(sk: Skeleton3D) -> String:
	var profile := SkeletonProfileHumanoid.new()
	var hum := {}
	for i in profile.bone_size:
		hum[String(profile.get_bone_name(i))] = true
	for b in sk.get_bone_count():
		var must_invert: bool = hum.has(String(sk.get_bone_name(b))) or sk.get_bone_children(b).size() > 0
		for t in [sk.get_bone_rest(b), sk.get_bone_global_rest(b)]:
			var why := _xform_problem(t, must_invert)
			if why != "":
				return why
	return ""


## "" if the rig can be solved, else a fixed phrase. Looks at the rest pose of the required humanoid bones, the head
## and the eye bones (all components finite and sane), the limb segment lengths, the hips height and the eye offset.
static func rig_problem(sk: Skeleton3D, required: Array, view_offset: Vector3) -> String:
	var names: Array = required.duplicate()
	for extra in ["Head", "LeftEye", "RightEye"]:
		if sk.find_bone(extra) >= 0 and not names.has(extra):
			names.append(extra)
	for nm in names:
		var why := _xform_problem(sk.get_bone_global_rest(sk.find_bone(nm)))
		if why != "":
			return why
	for seg in [["LeftUpperArm", "LeftLowerArm"], ["LeftLowerArm", "LeftHand"], ["RightUpperArm", "RightLowerArm"], ["RightLowerArm", "RightHand"],
			["LeftUpperLeg", "LeftLowerLeg"], ["LeftLowerLeg", "LeftFoot"], ["RightUpperLeg", "RightLowerLeg"], ["RightLowerLeg", "RightFoot"]]:
		var a := sk.get_bone_global_rest(sk.find_bone(seg[0])).origin
		var b := sk.get_bone_global_rest(sk.find_bone(seg[1])).origin
		if a.distance_to(b) < MIN_SEGMENT:
			return "the avatar's skeleton has a limb segment of no length"
	# the IK divides by the LOCAL offsets: an intermediate bone must not hide a zero one
	for nm in ["LeftUpperArm", "LeftLowerArm", "LeftHand", "RightUpperArm", "RightLowerArm", "RightHand",
			"LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "RightUpperLeg", "RightLowerLeg", "RightFoot"]:
		if sk.get_bone_rest(sk.find_bone(nm)).origin.length() < MIN_SEGMENT:
			return "the avatar's skeleton has a limb segment of no length"
	var hips := sk.get_bone_rest(sk.find_bone("Hips")).origin
	if not hips.is_finite() or hips.y < MIN_EYE_HEIGHT * 0.5:
		return "the avatar's hips height is not usable"
	return view_problem(view_offset, sk.get_bone_global_rest(sk.find_bone("Head")).origin.y)


## Offset of the midpoint of the eye bones from the head bone (rest, scale 1), or null when the rig has no eye
## bones. The loader and the body both decide on this one number.
static func eye_mid_offset(sk: Skeleton3D) -> Variant:
	var le := sk.find_bone("LeftEye")
	var re := sk.find_bone("RightEye")
	var hd := sk.find_bone("Head")
	if le < 0 or re < 0 or hd < 0:
		return null
	return (sk.get_bone_global_rest(le).origin + sk.get_bone_global_rest(re).origin) * 0.5 - sk.get_bone_global_rest(hd).origin


## The eye offset (any source) and the eye height it gives with the head bone height `head_y`.
static func view_problem(view_offset: Vector3, head_y: float) -> String:
	if not view_offset.is_finite() or view_offset.length() > MAX_COORD:
		return "the avatar's eye position is not usable"
	return eye_problem(head_y + view_offset.y)


## The divisor of the fit scale (head bone height plus eye offset, at scale 1).
static func eye_problem(eye_h: float) -> String:
	if not is_finite(eye_h) or eye_h < MIN_EYE_HEIGHT or eye_h > MAX_EYE_HEIGHT:
		return "the avatar's eye height is not usable"
	return ""
