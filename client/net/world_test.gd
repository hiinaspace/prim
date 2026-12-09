extends Node
## Oracle roles for tools/test-world-switch.py: four real room clients (each with its own daemon) and the room's world.
##   a  hosts. Picks x (everyone moves), then z (b moves, d does not have it and says so), then a and b pick at the same
##      time (they converge, d follows), then checks that the late joiner c lands in the converged world.
##   b  joins; follows the room; takes part in the simultaneous pick.
##   d  joins with a catalog that has no z: stays where it is and says "this room is in world z, which you don't have".
##   c  joins late: lands in the room's current world.
## Files in --test-dir carry the handshake between roles. Pass/fail is written to <role>.report.json.

var app
var session
var role := ""
var dir := ""
var checks: Array = []
## The worlds the switcher actually installed, with whether the client was in the room at that moment. A client sitting in its
## own local world before it joins (the default, or its saved choice) is expected and is not a failure; what must not happen is
## an install while in the room that is not the room's world.
var installs: Array = []


func run(main, r: String, d: String) -> void:
	app = main
	session = main.session
	role = r
	dir = d
	_go.call_deferred()


func _check(name: String, ok: bool, detail := {}) -> bool:
	checks.append({"name": name, "pass": ok, "detail": detail})
	print("world-test[%s]: %s %s %s" % [role, "PASS" if ok else "FAIL", name, JSON.stringify(detail)])
	return ok


func _wait(pred: Callable, secs: float) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return pred.call()


func _file(n: String) -> String:
	return dir.path_join(n)


func _drop(n: String, v: Dictionary) -> void:
	var f := FileAccess.open(_file(n + ".tmp"), FileAccess.WRITE)
	f.store_string(JSON.stringify(v))
	f.close()
	DirAccess.rename_absolute(_file(n + ".tmp"), _file(n))


func _read(n: String, secs: float) -> Dictionary:
	if not await _wait(func(): return FileAccess.file_exists(_file(n)), secs):
		return {}
	await get_tree().create_timer(0.2).timeout
	var p = JSON.parse_string(FileAccess.get_file_as_string(_file(n)))
	return p if p is Dictionary else {}


func _world() -> String:
	return str(app.view.switcher.current_id)


func _status() -> String:
	return str(app.view.worlds_report().get("status", ""))


## The same id for `secs` without change: the room has stopped moving.
func _settled(secs: float) -> String:
	var last := _world()
	var since := Time.get_ticks_msec()
	while Time.get_ticks_msec() - since < int(secs * 1000.0):
		await get_tree().process_frame
		if _world() != last or app.view.switcher.state == "loading":
			last = _world()
			since = Time.get_ticks_msec()
	return last


func _in_room_installs() -> Array:
	return installs.filter(func(i): return i.in_room).map(func(i): return i.id)


func _go() -> void:
	await get_tree().process_frame
	app.view.world_changed.connect(func(): installs.append({"id": _world(), "in_room": session.phase == "in_room"}))
	match role:
		"a": await _host()
		_: await _member()
	_finish()


func _join(h: Dictionary, token: String) -> bool:
	session.extra_args.append_array(["--peer-addr", "%s=127.0.0.1:%d" % [h["key"], h["port"]]])
	session.join_room(token)
	return await _wait(func(): return session.phase == "in_room" and session.members.size() >= 2, 40.0)


func _host() -> void:
	await _wait(func(): return session.phase == "choose", 10.0)
	_check("a: starts in the default world", _world() == "greybox", {"world": _world()})
	session.host_room("worlds")
	var ok: bool = await _wait(func(): return session.phase == "in_room" and session.me != "", 30.0)
	_check("a: founded the room", ok)
	var toks := []
	for i in 3:
		var prev: String = session.invite
		session.make_invite(0)
		await _wait(func(): return session.invite != prev and session.invite != "", 10.0)
		toks.append(session.invite)
	_drop("host.json", {"key": session.me, "tokens": toks, "port": int(OS.get_environment("ROOM_TEST_PORT"))})
	var b: Dictionary = await _read("b.json", 60.0)
	var d: Dictionary = await _read("d.json", 60.0)
	_check("a: b and d joined", not b.is_empty() and not d.is_empty() and session.members.size() >= 3)
	await get_tree().create_timer(2.0).timeout

	# 1. a picks x: the chooser, b and d all move to x
	app.choose_world("x")
	_check("a: choosing in a room sends the choice and starts no local load", _world() == "greybox" and app.view.switcher.state == "idle")
	_check("a: switches when the room state says so", await _wait(func(): return _world() == "x", 20.0), {"world": _world()})
	_check("a: b followed", (await _read("b.s1.json", 30.0)).get("world", "") == "x")
	_check("a: d followed", (await _read("d.s1.json", 30.0)).get("world", "") == "x")

	# 2. a picks z, which d does not have
	app.choose_world("z")
	_check("a: moves to z", await _wait(func(): return _world() == "z", 20.0), {"world": _world()})
	_check("a: b followed to z", (await _read("b.s2.json", 30.0)).get("world", "") == "z")
	var ds: Dictionary = await _read("d.s2.json", 30.0)
	_check("a: d stayed in x and said why", ds.get("world", "") == "x" and str(ds.get("status", "")).contains("This room is in world z, which you don't have"), ds)

	# 3. a and b pick at the same time
	_drop("go.json", {})
	await _wait(func(): return FileAccess.file_exists(_file("go.json")), 2.0)
	app.choose_world("y")
	var wa: String = await _settled(4.0)
	var wb: Dictionary = await _read("b.s3.json", 30.0)
	var wd: Dictionary = await _read("d.s3.json", 30.0)
	_check("a: a, b and d converge on one world after simultaneous picks", wa != "" and wa == wb.get("world", "?") and wa == wd.get("world", "!"),
		{"a": wa, "b": wb.get("world", ""), "d": wd.get("world", "")})
	_check("a: d's 'you don't have it' note is gone once it can follow (a 'room moved' notice may show)", not str(wd.get("status", "?")).contains("don't have"), wd)
	_check("a: the room's state holds each chooser's record", app.world_sync.records.size() >= 2, {"records": app.world_sync.records.size()})

	# 4. a late joiner
	_drop("late.json", {"world": wa})
	var c: Dictionary = await _read("c.s4.json", 60.0)
	_check("a: a late joiner landed in the room's current world", c.get("world", "") == wa and wa != "", {"c": c, "room": wa})
	_check("a: and installed no other world once in the room", c.get("installs", []) == [wa], c)
	# 5. b's daemon dies and b resumes the room while a picks a new world: b must land in it, no stale or default bounce
	_drop("rc.start.json", {})
	await _read("b.rc.down.json", 60.0)
	app.choose_world("x" if wa != "x" else "z")
	var want: String = "x" if wa != "x" else "z"
	_check("a: picks again while b is away", await _wait(func(): return _world() == want, 20.0), {"world": _world()})
	_drop("rc.pick.json", {"world": want})
	var rb: Dictionary = await _read("b.rc.json", 90.0)
	_check("a: b came back and landed in the room's current world", rb.get("world", "") == want, rb)
	_check("a: b installed exactly the room's world after it came back (no stale world, no default)", rb.get("installs", []) == [want], rb)
	_drop("done.json", {})
	await get_tree().create_timer(1.0).timeout


func _member() -> void:
	var h: Dictionary = await _read("host.json", 60.0)
	if not _check("%s: got the host's invite file" % role, not h.is_empty()):
		return
	var idx: int = {"b": 0, "d": 1, "c": 2}[role]
	if role == "c":
		await _read("late.json", 120.0)
	var ok: bool = await _join(h, h["tokens"][idx])
	_check("%s: joined the room" % role, ok, {"phase": session.phase, "err": session.error})
	_drop(role + ".json", {"key": session.me})
	if role == "c":
		var want: String = (await _read("late.json", 5.0)).get("world", "")
		await _wait(func(): return _world() == want, 30.0)
		_check("c: lands in the room's current world, not the default", _world() == want and want != "greybox", {"world": _world(), "want": want})
		await get_tree().create_timer(2.0).timeout
		_check("c: the only world installed after it was in the room is the room's", _in_room_installs() == [want], {"installs": installs})
		_drop("c.s4.json", {"world": _world(), "installs": _in_room_installs()})
		await _read("done.json", 60.0)
		return
	var ok1: bool = await _wait(func(): return _world() == "x", 30.0)
	_check("%s: follows the room into x" % role, ok1, {"world": _world()})
	_drop(role + ".s1.json", {"world": _world()})
	if role == "b":
		_check("b: follows the room into z", await _wait(func(): return _world() == "z", 30.0), {"world": _world()})
		_drop("b.s2.json", {"world": _world()})
	else:
		var said: bool = await _wait(func(): return _status().contains("which you don't have"), 30.0)
		await get_tree().create_timer(1.0).timeout
		_check("d: with no z it stays in x and says so", said and _world() == "x", {"world": _world(), "status": _status()})
		_drop("d.s2.json", {"world": _world(), "status": _status()})
	await _read("go.json", 60.0)
	if role == "b":
		app.choose_world("x")
	var w: String = await _settled(4.0)
	_drop(role + ".s3.json", {"world": w, "status": _status()})
	if role == "b":
		await _reconnect(h)
	await _read("done.json", 120.0)


## b: kill my room daemon, wait until I am out, resume the room, and report what the room showed me meanwhile.
func _reconnect(h: Dictionary) -> void:
	await _read("rc.start.json", 120.0)
	var rm := [""]
	var grab := func(_req: int, data: Dictionary):
		if data.get("kind", "") == "status" and str(data["status"].get("room", "")) != "":
			rm[0] = str(data["status"]["room"])
	app.client.reply.connect(grab)
	await _wait(func(): return rm[0] != "", 10.0)
	app.client.reply.disconnect(grab)
	var room: String = rm[0]
	_drop("kill-b.json", {})
	await _read("killed-b.json", 20.0)
	await _wait(func(): return session.phase != "in_room", 30.0)
	_drop("b.rc.down.json", {})
	var want: String = (await _read("rc.pick.json", 60.0)).get("world", "")
	await _wait(func(): return app.view.switcher.state == "idle", 20.0) # the local world it fell back to on leaving
	installs.clear()
	var ready := [false]
	session.call_session("resume", room, ["--peer-addr", "%s=127.0.0.1:%d" % [h["key"], h["port"]]], func(_r): ready[0] = true)
	await _wait(func(): return session.phase == "in_room" and session.me != "", 60.0)
	var landed: bool = await _wait(func(): return _world() == want, 40.0)
	await get_tree().create_timer(2.0).timeout
	_check("b: resumed the room and landed in the room's current world", landed and session.phase == "in_room", {"world": _world(), "want": want, "phase": session.phase})
	_check("b: the only world installed after resuming is the room's, with no intermediate one", _in_room_installs() == [want], {"installs": installs})
	_drop("b.rc.json", {"world": _world(), "installs": _in_room_installs()})


func _finish() -> void:
	var failures := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(_file(role + ".report.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify({"role": role, "checks": checks, "failures": failures, "me": session.me}, "  "))
	f.close()
	session.quit_session(func(_d): get_tree().quit(1 if failures else 0))
