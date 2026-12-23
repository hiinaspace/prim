extends SceneTree
## Unit test: members in one room get distinct spawn slots, and nobody's slot is the spawn point itself.
##   godot --headless --path client --script res://room/spawn_slots_test.gd
const SpawnSlots := preload("res://room/spawn_slots.gd")
var fails := 0


func _check(name: String, ok: bool) -> void:
	print(("ok   " if ok else "FAIL ") + name)
	if not ok:
		fails += 1


func _initialize() -> void:
	_check("alone: no offset", SpawnSlots.offset(["a"], "a") == Vector3.ZERO)
	_check("unknown member: no offset", SpawnSlots.offset(["a", "b"], "zz") == Vector3.ZERO)
	var keys := []
	for i in 12:
		keys.append("k%02d" % i)
	for n in [2, 3, 6, 12]:
		var ks := keys.slice(0, n)
		var seen := {}
		var on_spawn := false
		for k in ks:
			var o := SpawnSlots.offset(ks, k)
			seen[o] = true
			on_spawn = on_spawn or o.length() < 0.5
		_check("%d members: all slots distinct" % n, seen.size() == n)
		_check("%d members: nobody on the spawn point" % n, not on_spawn)
	var shuffled := ["k03", "k01", "k02"]
	_check("order of the list does not matter", SpawnSlots.offset(shuffled, "k01") == SpawnSlots.offset(["k01", "k02", "k03"], "k01"))
	quit(1 if fails > 0 else 0)
