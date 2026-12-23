extends RefCounted
## Where each member stands relative to the world's spawn point once more than one person is in the room.
## Alone (or the host before anyone joins) you stand on the spawn point itself; once the room has several members every
## member takes a distinct slot by the order of their member keys, in the spawn's own frame (-Z is forward): a row of
## five slots one step ahead of the spawn, 0.9 m apart, then further rows. No slot is the spawn point itself, so nobody stands where the host first stood.
const STEP := 0.9
const PER_ROW := 5


## Offset in the spawn's frame for `me` among `keys` (member keys, any order). Vector3.ZERO when alone or unknown.
static func offset(keys: Array, me: String) -> Vector3:
	if keys.size() < 2 or not keys.has(me):
		return Vector3.ZERO
	var sorted := keys.duplicate()
	sorted.sort()
	var i := sorted.find(me)
	var row: int = i / PER_ROW
	var col := i % PER_ROW
	return Vector3((col - PER_ROW / 2) * STEP, 0.0, -STEP * (1 + row))
