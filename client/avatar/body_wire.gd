extends RefCounted
## The solved-body datagram (AV1, version 1): what the sender's IK produced, as an app datagram on
## CHANNEL at pose rate. The 64-byte head-and-hands live record (prim_client::pose) stays as it is;
## this is the extra, droppable, newest-wins stream.
##
## Layout, all little-endian, exactly SIZE bytes (the decoder rejects any other length):
##    0  u8   version = 1 (always first)
##    1  u8   bone count = 55
##    2  u16  seq (wraps; receivers compare wrap-safe)
##    4  u16  model scale in thousandths
##    6  i32 x3  root position, millimetres, room frame (x, y, z)
##   18  u32  root rotation, smallest-three
##   22  i16 x3  hips bone local position, 0.1 mm, in the skeleton's own units (before the model scale)
##   28  u32 x55 the humanoid bones' local rotations, smallest-three, in BONES order
## Smallest-three: bits 31..30 = index of the largest component (dropped, made positive by negating
## the quaternion), then three 10-bit values for the others, each (c / 0.70710678 * 0.5 + 0.5) * 1023,
## in component order x y z w skipping the dropped one.
##
## The same node is the sender's encoder and the receiver's validator: bounds are checked before
## anything reaches the skeleton (see decode).

const VERSION := 1
const CHANNEL := 0xA701 # app datagram channel for the solved body
const MAX_PAYLOAD := 1100 # the app datagram payload limit
const BONES := [
	"Hips", "Spine", "Chest", "UpperChest", "Neck", "Head", "LeftEye", "RightEye", "Jaw",
	"LeftShoulder", "LeftUpperArm", "LeftLowerArm", "LeftHand",
	"LeftThumbMetacarpal", "LeftThumbProximal", "LeftThumbDistal",
	"LeftIndexProximal", "LeftIndexIntermediate", "LeftIndexDistal",
	"LeftMiddleProximal", "LeftMiddleIntermediate", "LeftMiddleDistal",
	"LeftRingProximal", "LeftRingIntermediate", "LeftRingDistal",
	"LeftLittleProximal", "LeftLittleIntermediate", "LeftLittleDistal",
	"RightShoulder", "RightUpperArm", "RightLowerArm", "RightHand",
	"RightThumbMetacarpal", "RightThumbProximal", "RightThumbDistal",
	"RightIndexProximal", "RightIndexIntermediate", "RightIndexDistal",
	"RightMiddleProximal", "RightMiddleIntermediate", "RightMiddleDistal",
	"RightRingProximal", "RightRingIntermediate", "RightRingDistal",
	"RightLittleProximal", "RightLittleIntermediate", "RightLittleDistal",
	"LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "LeftToes",
	"RightUpperLeg", "RightLowerLeg", "RightFoot", "RightToes",
]
const N := 55
const SIZE := 28 + 4 * N # 248
const OFF_BONES := 28
const POS_LIMIT_MM := 2_000_000 # +-2 km: anything beyond is garbage
const HIPS_LIMIT := 32000 # +-3.2 km in 0.1 mm... (i16 range); a sane hips offset is under 3 m
const SCALE_MIN := 0.2
const SCALE_MAX := 5.0
const _R := 0.70710678


static func _q10(c: float) -> int:
	return clampi(int(roundf((c / _R * 0.5 + 0.5) * 1023.0)), 0, 1023)


static func _u10(v: int) -> float:
	return ((float(v) / 1023.0) - 0.5) * 2.0 * _R


## Smallest-three pack of a quaternion (any length; normalised here).
static func pack_quat(q: Quaternion) -> int:
	var qq := q.normalized() if q.length_squared() > 1e-12 else Quaternion.IDENTITY
	var c := [qq.x, qq.y, qq.z, qq.w]
	var big := 0
	for i in range(1, 4):
		if absf(c[i]) > absf(c[big]):
			big = i
	var sign := -1.0 if c[big] < 0.0 else 1.0
	var out := big << 30
	var shift := 20
	for i in 4:
		if i == big:
			continue
		out |= _q10(c[i] * sign) << shift
		shift -= 10
	return out


## Returns Quaternion, or null when the three kept components cannot belong to a unit quaternion.
static func unpack_quat(v: int) -> Variant:
	var big := (v >> 30) & 3
	var a := _u10((v >> 20) & 1023)
	var b := _u10((v >> 10) & 1023)
	var c := _u10(v & 1023)
	var s := a * a + b * b + c * c
	if s > 1.02:
		return null
	var w := sqrt(maxf(0.0, 1.0 - s))
	var comp := [0.0, 0.0, 0.0, 0.0]
	var kept := [a, b, c]
	var k := 0
	for i in 4:
		if i == big:
			comp[i] = w
		else:
			comp[i] = kept[k]
			k += 1
	return Quaternion(comp[0], comp[1], comp[2], comp[3]).normalized()


## snap: {seq, scale, root_pos: Vector3, root_rot: Quaternion, hips_pos: Vector3, rots: Array[Quaternion] (N)}
static func encode(snap: Dictionary) -> PackedByteArray:
	var b := PackedByteArray()
	b.resize(SIZE)
	b.fill(0)
	b.encode_u8(0, VERSION)
	b.encode_u8(1, N)
	b.encode_u16(2, int(snap["seq"]) & 0xffff)
	b.encode_u16(4, clampi(int(roundf(float(snap["scale"]) * 1000.0)), 0, 0xffff))
	var p: Vector3 = snap["root_pos"]
	b.encode_s32(6, clampi(int(roundf(p.x * 1000.0)), -POS_LIMIT_MM, POS_LIMIT_MM))
	b.encode_s32(10, clampi(int(roundf(p.y * 1000.0)), -POS_LIMIT_MM, POS_LIMIT_MM))
	b.encode_s32(14, clampi(int(roundf(p.z * 1000.0)), -POS_LIMIT_MM, POS_LIMIT_MM))
	b.encode_u32(18, pack_quat(snap["root_rot"]))
	var h: Vector3 = snap["hips_pos"]
	b.encode_s16(22, clampi(int(roundf(h.x * 10000.0)), -HIPS_LIMIT, HIPS_LIMIT))
	b.encode_s16(24, clampi(int(roundf(h.y * 10000.0)), -HIPS_LIMIT, HIPS_LIMIT))
	b.encode_s16(26, clampi(int(roundf(h.z * 10000.0)), -HIPS_LIMIT, HIPS_LIMIT))
	var rots: Array = snap["rots"]
	for i in N:
		b.encode_u32(OFF_BONES + 4 * i, pack_quat(rots[i]))
	return b


## The snapshot, or {} for anything that is not exactly a version-1 body datagram with sane values.
static func decode(b: PackedByteArray) -> Dictionary:
	if b.size() != SIZE or b[0] != VERSION or b[1] != N:
		return {}
	var scale := b.decode_u16(4) / 1000.0
	if scale < SCALE_MIN or scale > SCALE_MAX:
		return {}
	var rp := Vector3(b.decode_s32(6), b.decode_s32(10), b.decode_s32(14)) / 1000.0
	if absi(b.decode_s32(6)) > POS_LIMIT_MM or absi(b.decode_s32(10)) > POS_LIMIT_MM or absi(b.decode_s32(14)) > POS_LIMIT_MM:
		return {}
	var rq: Variant = unpack_quat(b.decode_u32(18))
	if rq == null:
		return {}
	var hp := Vector3(b.decode_s16(22), b.decode_s16(24), b.decode_s16(26)) / 10000.0
	var rots: Array = []
	rots.resize(N)
	for i in N:
		var q: Variant = unpack_quat(b.decode_u32(OFF_BONES + 4 * i))
		if q == null:
			return {}
		rots[i] = q
	return {"seq": b.decode_u16(2), "scale": scale, "root_pos": rp, "root_rot": rq, "hips_pos": hp, "rots": rots}


## a is newer than b in 16-bit wrap-safe sequence order.
static func seq_newer(a: int, b: int) -> bool:
	return a != b and ((a - b) & 0xffff) < 0x8000
