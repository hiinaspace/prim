extends SceneTree
## Room world state (world/world_state.gd): the encoding, the id charset and the conflict rule.
##   godot --headless --xr-mode off --path client --script res://world/tests/run_world_state.gd
const WS := preload("res://world/world_state.gd")
var fails := 0


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail])
	if not ok:
		fails += 1


func _init() -> void:
	check("id charset", WS.valid_id("r3o") and WS.valid_id("a.b-c_9") and not WS.valid_id("") and not WS.valid_id("A")
		and not WS.valid_id("a/b") and not WS.valid_id("a b") and not WS.valid_id("x".repeat(33)) and WS.valid_id("x".repeat(32)))
	check("not a path or url", not WS.valid_id("../x") and not WS.valid_id("http://x") and not WS.valid_id("res://a"))
	var d := WS.decode(WS.encode(70000, "8a"))
	check("round trip", d.get("rev") == 70000 and d.get("id") == "8a", str(d))
	var bad := WS.encode(1, "ok")
	check("truncated rejected", WS.decode(bad.slice(0, bad.size() - 1)).is_empty())
	var tr := bad.duplicate()
	tr.append(0)
	check("trailing byte rejected", WS.decode(tr).is_empty())
	var v2 := bad.duplicate()
	v2[0] = 2
	check("unknown version rejected", WS.decode(v2).is_empty())
	check("invalid id rejected on decode", WS.decode(WS.encode(1, "A/b")).is_empty())
	check("empty rejected", WS.decode(PackedByteArray()).is_empty())
	check("sanitize", WS.sanitize("My World!") == "my-world-" and WS.valid_id(WS.sanitize("Ünï")))
	var recs := {"aa": {"rev": 3, "id": "x"}, "bb": {"rev": 3, "id": "y"}, "cc": {"rev": 2, "id": "z"}}
	check("conflict: equal rev, higher writer key wins", WS.resolve(recs).id == "y")
	recs["cc"] = {"rev": 4, "id": "z"}
	check("conflict: higher rev wins over key", WS.resolve(recs).id == "z")
	check("next rev is above all seen", WS.next_rev(recs) == 5 and WS.next_rev({}) == 1)
	check("no records", WS.resolve({}).is_empty())
	quit(fails)
