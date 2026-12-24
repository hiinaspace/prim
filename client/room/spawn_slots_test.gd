extends SceneTree
## Unit test: joiners take distinct free slots beside/behind the spawn, never ahead of it, whatever the key order.
##   godot --headless --path client --script res://room/spawn_slots_test.gd
const SpawnSlots := preload("res://room/spawn_slots.gd")
var fails := 0


func _check(name: String, ok: bool) -> void:
	print(("ok   " if ok else "FAIL ") + name)
	if not ok:
		fails += 1


func _initialize() -> void:
	var xf := Transform3D(Basis(Vector3.UP, 0.7), Vector3(3, 0, -2)) # a rotated spawn: slots are in its frame
	_check("alone: no offset", SpawnSlots.pick(xf, [], ["a"], "a") == Vector3.ZERO)
	var cs := SpawnSlots.candidates()
	_check("no slot is ahead of the spawn (z <= 0 means toward the screen)", cs.all(func(c): return c.z >= 0.0))
	_check("the first slots are beside the spawn, same row", cs[0].z == 0.0 and cs[1].z == 0.0 and cs[0].x != cs[1].x)
	# H stands on the spawn (or on its own hashed spot in the row); B and C join one after another, in every key order
	for order in [["a", "b", "c"], ["c", "b", "a"], ["b", "c", "a"]]:
		for host_dx in [0.0, 0.9, -1.8]:
			var heads := [xf * Vector3(host_dx, 1.6, 0.0)]
			var slots := []
			for joiner in order.slice(1):
				var s: Vector3 = SpawnSlots.pick(xf, heads.duplicate(), [order[0], joiner], joiner) # whatever its key sorts as
				slots.append(s)
				heads.append(xf * (s + Vector3(0, 1.6, 0)))
			var ok := true
			for i in heads.size():
				for j in range(i + 1, heads.size()):
					if Vector2(heads[i].x - heads[j].x, heads[i].z - heads[j].z).length() < SpawnSlots.CLEAR:
						ok = false
			_check("H+B+C %s host at %.1f: nobody within %.1f m" % [str(order), host_dx, SpawnSlots.CLEAR], ok)
	# six joiners in a row of arrivals still never collide
	var heads2 := [xf * Vector3(0, 1.6, 0)]
	for i in 6:
		var s2: Vector3 = SpawnSlots.pick(xf, heads2.duplicate(), ["h", "k%d" % i], "k%d" % i)
		for h in heads2:
			if Vector2(h.x - (xf * s2).x, h.z - (xf * s2).z).length() < SpawnSlots.CLEAR:
				_check("six joiners: no collision", false)
		heads2.append(xf * (s2 + Vector3(0, 1.6, 0)))
	_check("six joiners placed", heads2.size() == 7)
	# poses unknown: the rank fallback is still beside/behind and distinct for the same key set
	var a: Vector3 = SpawnSlots.pick(xf, null, ["a", "b", "c"], "a")
	var b: Vector3 = SpawnSlots.pick(xf, null, ["a", "b", "c"], "b")
	_check("fallback by rank: distinct and not ahead", a != b and a.z >= 0.0 and b.z >= 0.0)
	quit(1 if fails > 0 else 0)
