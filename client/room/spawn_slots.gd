extends RefCounted
## Where a member stands relative to the world's spawn point once the room has several members. Alone (or the host before
## anyone joins) you stand on the spawn point itself. After a join you take the nearest FREE slot: slots are in the spawn's
## own frame (-Z is toward the screen), in the spawn's row first, alternating right and left 0.9 m apart (x = 0, +0.9, -0.9,
## +1.8, ...), then a row 0.9 m further BACK, and so on. No slot is ever ahead of the spawn point, so nobody stands between
## the host and the film. Free means no other member's head within CLEAR metres (horizontally).
const STEP := 0.9
const CLEAR := 0.6
const COLS := 7
const ROWS := 4


## All slots, nearest first, as offsets in the spawn frame (y is 0).
static func candidates() -> Array:
	var out := []
	for row in ROWS:
		for k in COLS:
			var side := (k + 1) / 2 # 0, 1, 1, 2, 2, 3, 3
			var x := float(side) * STEP * (1.0 if k % 2 == 1 else -1.0)
			out.append(Vector3(x, 0.0, row * STEP))
	return out


## The nearest slot with nobody within CLEAR of it. `spawn` is the world's spawn transform, `others` the world positions
## of the other members' heads. With no free slot, or when `others` is unknown (null), the slot by rank of `me` among `keys`.
static func pick(spawn: Transform3D, others, keys: Array, me: String) -> Vector3:
	if keys.size() < 2:
		return Vector3.ZERO
	var cs := candidates()
	if others is Array:
		for c in cs:
			var w: Vector3 = spawn * c
			var free := true
			for o in others:
				if Vector2(o.x - w.x, o.z - w.z).length() < CLEAR:
					free = false
					break
			if free:
				return c
	var sorted := keys.duplicate()
	sorted.sort()
	return cs[maxi(sorted.find(me), 0) % cs.size()]
