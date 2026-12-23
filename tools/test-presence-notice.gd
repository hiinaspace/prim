# Headless check of the dropped-vs-left line (client/net/presence_notice.gd, 2026-12-23).
#   godot --headless --path client --script ../tools/test-presence-notice.gd
extends SceneTree

const PN := preload("res://net/presence_notice.gd")
var bad := 0


func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok:
		bad += 1


func _initialize() -> void:
	check(PN.presence_of("online") == "online", "online stays online")
	check(PN.presence_of("not_responding") == "dropped", "a stale presence is a dropped connection")
	check(PN.presence_of("offline") == "offline", "a signed offline is a clean leave")
	check(PN.presence_of("") == "offline", "unknown reads as offline")
	var names := {"aaaa1111bbbb": "Alex", "cccc2222dddd": "Sam", "eeee3333ffff": ""}
	var all_on := {"me": {"presence": "online"}, "aaaa1111bbbb": {"presence": "online"}, "cccc2222dddd": {"presence": "online"}}
	check(PN.text(all_on, names, {}, 1000, "me") == "", "everyone here: no line")
	var dropped := {"me": {"presence": "online"}, "aaaa1111bbbb": {"presence": "dropped"}, "cccc2222dddd": {"presence": "online"}}
	var t := PN.text(dropped, names, {}, 1000, "me")
	check(t == "Alex dropped — connection lost", "a drop names who: '%s'" % t)
	t = PN.text(dropped, names, {}, 10_000_000, "me")
	check(t == "Alex dropped — connection lost", "and stays while they are dropped: '%s'" % t)
	var left := {"me": {"presence": "online"}, "aaaa1111bbbb": {"presence": "offline"}, "cccc2222dddd": {"presence": "online"}}
	t = PN.text(left, names, {"aaaa1111bbbb": 1000}, 2000, "me")
	check(t == "Alex left", "a clean leave reads 'left', not 'dropped': '%s'" % t)
	t = PN.text(left, names, {"aaaa1111bbbb": 1000}, 1000 + PN.LEFT_SHOW_MS + 1, "me")
	check(t == "", "'left' goes after a while: '%s'" % t)
	t = PN.text(left, names, {}, 2000, "me")
	check(t == "", "offline without a leave heard (someone long gone): no line: '%s'" % t)
	var both := {"me": {"presence": "online"}, "aaaa1111bbbb": {"presence": "dropped"}, "cccc2222dddd": {"presence": "dropped"},
		"eeee3333ffff": {"presence": "offline"}}
	t = PN.text(both, names, {"eeee3333ffff": 1500}, 2000, "me")
	check(t == "Alex and Sam dropped — connection lost; eeee3333 left", "several, and an unnamed one by its short id: '%s'" % t)
	var self_drop := {"me": {"presence": "dropped"}}
	check(PN.text(self_drop, names, {}, 0, "me") == "", "never about yourself")
	print("presence-notice: %s" % ("all passed" if bad == 0 else "%d FAILED" % bad))
	quit(0 if bad == 0 else 1)
