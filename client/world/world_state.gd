extends RefCounted
## The room's current world, as shared room state (the pure part: encoding, validation, the conflict rule).
##
## Each member who picks a world writes `member/<me>/world` (durable, persistent): `ver u8 = 1, rev u32 LE, id_len u8,
## id`. The id is a catalog id: 1..ID_MAX characters of [a-z0-9._-], never a path or URL. The room's world is the record
## with the greatest (rev, writer key); a chooser writes rev = (greatest rev it has seen) + 1. Two picks made at the same
## time carry the same rev, so the higher writer key wins on every client and they converge. Only room members can write
## state at all (the daemon rejects others), so membership is the authority, as it is for choosing what the room watches.
## Known limit: a member whose rev reaches the u32 maximum cannot be outvoted by a later pick. Rooms are invite-only among friends,
## so removing that member un-sticks the room.

const VER := 1
const NAME := "world"
const PATTERN := "member/*/world"
const ID_MAX := 32


static func valid_id(id: String) -> bool:
	if id.length() < 1 or id.length() > ID_MAX:
		return false
	for i in id.length():
		var c := id.unicode_at(i)
		if not ((c >= 97 and c <= 122) or (c >= 48 and c <= 57) or c == 46 or c == 45 or c == 95):
			return false
	return true


## The id a catalog entry shares as, or "" when it has none (a developer's file, or an id with a bad character).
static func sanitize(raw: String) -> String:
	var s := raw.to_lower()
	var out := ""
	for i in s.length():
		var ch := s[i]
		out += ch if valid_id(ch) else "-"
	return out.left(ID_MAX)


static func encode(rev: int, id: String) -> PackedByteArray:
	var b := PackedByteArray()
	b.append(VER)
	b.append(rev & 255)
	b.append((rev >> 8) & 255)
	b.append((rev >> 16) & 255)
	b.append((rev >> 24) & 255)
	var s := id.to_ascii_buffer()
	b.append(s.size())
	b.append_array(s)
	return b


## {rev, id}, or {} for anything that is not exactly a version 1 record with a valid id.
static func decode(b: PackedByteArray) -> Dictionary:
	if b.size() < 7 or b[0] != VER:
		return {}
	var n := int(b[5])
	if b.size() != 6 + n:
		return {}
	var id := b.slice(6, 6 + n).get_string_from_ascii()
	if not valid_id(id) or id.length() != n:
		return {}
	return {"rev": int(b[1]) | (int(b[2]) << 8) | (int(b[3]) << 16) | (int(b[4]) << 24), "id": id}


## records: writer key -> {rev, id}. The winner {writer, rev, id}, or {} when there are none.
static func resolve(records: Dictionary) -> Dictionary:
	var best := {}
	for w in records:
		var r: Dictionary = records[w]
		if best.is_empty() or int(r.rev) > int(best.rev) or (int(r.rev) == int(best.rev) and str(w) > str(best.writer)):
			best = {"writer": str(w), "rev": int(r.rev), "id": str(r.id)}
	return best


static func next_rev(records: Dictionary) -> int:
	var m := 0
	for w in records:
		m = maxi(m, int(records[w].rev))
	return mini(m + 1, 0xFFFFFFFF)
