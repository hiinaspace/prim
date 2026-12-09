extends SceneTree
## The room's world as shared state (world/world_sync.gd), against a fake daemon client. Two syncs on one fake bus stand
## for two members; the bus delivers writes only when told to, so a test can make two choices "at the same time".
##   godot --headless --xr-mode off --path client --script res://world/tests/run_world_sync.gd
const WorldSync := preload("res://world/world_sync.gd")
const WS := preload("res://world/world_state.gd")
var fails := 0


class Bus extends RefCounted:
	var clients: Array = []
	var pending: Array = [] # [writer, name, bytes]
	var durable := {} # writer -> bytes


class Fake extends Node:
	signal state_value(sub: int, path: String, writer: String, live: bool, value: PackedByteArray)
	signal state_removed(sub: int, path: String)
	signal state_reset(sub: int)
	signal snapshot_done(sub: int)
	signal reply(req: int, data: Dictionary)
	var bus: Bus
	var key := ""
	var sub := 0
	var writes: Array = []
	var persistent_seen := true

	func subscribe(_pattern: String) -> int:
		return 7

	func write_state(scope: String, name: String, live: bool, persistent: bool, value: PackedByteArray) -> int:
		writes.append([scope, name, live, persistent, value])
		persistent_seen = persistent_seen and persistent and scope == "member" and not live
		bus.pending.append([key, value])
		return writes.size()

	func snapshot() -> void: # what the daemon sends a subscriber that has just connected
		state_reset.emit(7)
		for w in bus.durable:
			state_value.emit(7, "member/%s/world" % w, w, false, bus.durable[w])
		snapshot_done.emit(7)


func check(name: String, ok: bool, detail := "") -> void:
	print("%s  %s %s" % ["PASS" if ok else "FAIL", name, detail])
	if not ok:
		fails += 1


func deliver(bus: Bus) -> void:
	for p in bus.pending:
		bus.durable[p[0]] = p[1]
		for c in bus.clients:
			c.state_value.emit(7, "member/%s/world" % p[0], p[0], false, p[1])
	bus.pending = []


func member(bus: Bus, key: String, in_room: Array) -> Array:
	var f := Fake.new()
	f.bus = bus
	f.key = key
	bus.clients.append(f)
	get_root().add_child(f)
	var s := WorldSync.new()
	s.settle_s = 0.0
	get_root().add_child(s)
	s.setup(f, func(): return in_room[0])
	s.set_status(status(key, true, true))
	var seen := []
	s.room_world_changed.connect(func(id): seen.append(id))
	return [s, f, seen]


## A daemon status as the client sees it: me, one other member (connected or not), and `synced`.
func status(me: String, synced, peer_up: bool) -> Dictionary:
	var st := {"me": me, "members": [{"key": me, "connected": false, "online": true, "fresh": true},
		{"key": "peer", "connected": peer_up, "online": peer_up, "fresh": peer_up}]}
	if synced != null:
		st["synced"] = synced
	return st


func frames(n := 3) -> void:
	for i in n:
		await process_frame


func _init() -> void:
	_run.call_deferred()


func _run() -> void:
	var bus := Bus.new()
	var in_a := [false]
	var a := member(bus, "aa11", in_a)
	check("no room: choose is refused", a[0].choose("x") != "")
	in_a[0] = true
	await frames()
	check("in a room, state not read yet: choose is refused (a stale rev must not win)", a[0].choose("x") != "")
	a[1].snapshot()
	await frames()
	check("empty room is in the default world", a[2] == ["greybox"], str(a[2]))
	check("choose asks, does not switch", a[0].choose("x") == "" and a[2] == ["greybox"])
	var w: Array = a[1].writes[0]
	var d := WS.decode(w[4])
	check("the write is a persistent durable member/<me>/world record with rev 1", w[0] == "member" and w[1] == "world" and w[2] == false and w[3] == true and d.rev == 1 and d.id == "x", str(d))
	deliver(bus)
	await frames()
	check("the chooser switches when the room state says so", a[2] == ["greybox", "x"], str(a[2]))
	check("invalid id is not sent", a[0].choose("../etc") != "" and a[1].writes.size() == 1)

	# a second member joins late: lands in the current world
	var in_c := [true]
	var c := member(bus, "cc33", in_c)
	await frames()
	c[1].snapshot()
	await frames()
	check("late joiner lands in the room's current world", c[2] == ["x"], str(c[2]))

	# simultaneous choices: both at rev 2, both clients converge on the higher writer key
	var in_b := [true]
	var b := member(bus, "bb22", in_b)
	await frames()
	b[1].snapshot()
	await frames()
	check("third member also lands in x", b[2] == ["x"])
	a[0].choose("p")
	b[0].choose("q")
	deliver(bus)
	await frames()
	var ra: Array = a[2]
	var rb: Array = b[2]
	var rc: Array = c[2]
	check("conflicting choices converge on one world on every client", ra[-1] == rb[-1] and rb[-1] == rc[-1], "%s %s %s" % [ra, rb, rc])
	check("the rule: equal rev, greater writer key (bb22) wins", ra[-1] == "q", str(ra))
	# a later choice (higher rev) beats the earlier pair
	c[0].choose("z")
	deliver(bus)
	await frames()
	check("a later choice made after seeing both wins", a[2][-1] == "z" and b[2][-1] == "z" and c[2][-1] == "z")

	# reconnect: reset then a snapshot; records that changed meanwhile apply, unchanged ones announce nothing
	var before: int = a[2].size()
	a[1].snapshot()
	await frames()
	check("reconnect with the same state announces nothing new", a[2].size() == before)
	bus.durable["bb22"] = WS.encode(50, "r")
	a[1].snapshot()
	await frames()
	check("reconnect applies the room's current world", a[2][-1] == "r", str(a[2]))

	# bad data
	a[1].state_value.emit(7, "member/aa11/world", "aa11", false, PackedByteArray([1, 2, 3]))
	a[1].state_value.emit(7, "member/zz/world", "aa11", false, WS.encode(99, "evil"))
	await frames()
	check("garbage and writer/path mismatches are ignored", a[2][-1] == "r", str(a[2]))

	# a refused write is reported, and no longer pending
	var failed := []
	a[0].write_failed.connect(func(m): failed.append(m))
	var wcount: int = a[1].writes.size()
	check("a pick is asked for", a[0].choose("k") == "" and a[1].writes.size() == wcount + 1)
	a[1].reply.emit(a[1].writes.size(), {"kind": "error", "code": "denied"})
	check("a refused write is reported with its reason", failed.size() == 1 and "denied" in str(failed[0]), str(failed))
	check("and the pick is no longer pending", not a[0]._pending.has(a[1].writes.size()))
	a[1].reply.emit(a[1].writes.size(), {"kind": "error", "code": "denied"})
	check("a repeat reply is not reported twice", failed.size() == 1)

	await _sync_gate()

	# two picks in flight: the refusal of the earlier one is still reported
	failed.clear()
	var base_n: int = a[1].writes.size()
	a[0].choose("k1")
	a[0].choose("k2")
	a[1].reply.emit(base_n + 1, {"kind": "error", "code": "first"})
	check("a refusal of an earlier pick is reported even after a later pick", failed.size() == 1 and "first" in str(failed[0]), str(failed))
	a[1].reply.emit(base_n + 2, {"kind": "ok"})
	check("an accepted pick is not reported", failed.size() == 1)

	# leaving
	var left := [0]
	a[0].room_left.connect(func(): left[0] += 1)
	in_a[0] = false
	await frames()
	check("leaving the room is announced and forgets the room's state", left[0] == 1 and a[0].current() == "")
	# a pick still unanswered when we leave: its late reply is ignored
	in_a[0] = true
	await frames()
	a[0].set_status(status("aa11", true, true))
	a[1].snapshot()
	await frames()
	failed.clear()
	var n2: int = a[1].writes.size()
	a[0].choose("k3")
	in_a[0] = false
	await frames()
	a[1].reply.emit(n2 + 1, {"kind": "error", "code": "late"})
	check("a late reply for a pick from a room we left is ignored", failed.is_empty(), str(failed))
	quit(fails)


## Item 1: "synced" means synced with the room, from the daemon's own `synced` status.
func _sync_gate() -> void:
	# a stale local record, then the peer's snapshot: the stale world is never shown
	var bus := Bus.new()
	var inr := [true]
	bus.durable["peer"] = WS.encode(3, "stale")
	var m := member(bus, "mm01", inr)
	m[0].set_status(status("mm01", false, true))
	await frames()
	m[1].snapshot() # the daemon's local view, before any peer answered
	await frames()
	check("a stale local record is not applied before the peer snapshot", m[2] == [], str(m[2]))
	check("picking is refused as not available yet", "not available yet" in m[0].choose("x"), m[0].choose("x"))
	check("and nothing was written", m[1].writes.size() == 0)
	bus.durable["peer"] = WS.encode(9, "fresh")
	m[1].snapshot() # the peer's snapshot ends: the daemon resets and replays, then reports synced
	m[0].set_status(status("mm01", true, true))
	await frames()
	check("the peer snapshot applies once, with no intermediate switch", m[2] == ["fresh"], str(m[2]))
	check("picking works once synced", m[0].choose("x") == "")

	# a slow snapshot: an empty local store must not bounce the room to the default world
	var bus2 := Bus.new()
	var m2 := member(bus2, "mm02", inr)
	m2[0].set_status(status("mm02", false, true))
	m2[1].snapshot()
	await frames(20)
	check("a slow peer snapshot: no default-world bounce", m2[2] == [], str(m2[2]))
	bus2.durable["peer"] = WS.encode(4, "x")
	m2[1].snapshot()
	m2[0].set_status(status("mm02", true, true))
	await frames()
	check("the room's world arrives and is the first and only switch", m2[2] == ["x"], str(m2[2]))

	# reconnect: the daemon drops to unsynced again; choosing is refused until the peer's snapshot ends
	m2[0].set_status(status("mm02", false, true))
	check("after a reconnect picking is refused until synced", "not available yet" in m2[0].choose("y"))
	bus2.durable["peer"] = WS.encode(6, "y")
	m2[1].snapshot()
	m2[0].set_status(status("mm02", true, true))
	await frames()
	check("the reconnect snapshot applies", m2[2] == ["x", "y"], str(m2[2]))

	# a lone member who resumed a room: the daemon stays unsynced, nobody could answer: not stuck
	var bus3 := Bus.new()
	var m3 := member(bus3, "mm03", inr)
	await frames() # the in-room transition is seen first
	m3[0].set_status(status("mm03", false, false))
	m3[1].snapshot()
	await frames()
	check("a lone member is not held back by an unsynced daemon", m3[2] == ["greybox"] and m3[0].choose("x") == "", str(m3[2]))

	# a solo room (a lone founder) starts in the world this client had already chosen, and picking works at once
	var bus_solo := Bus.new()
	var ms := member(bus_solo, "mm95", inr)
	ms[0].seed_choice = func(): return "x"
	ms[0].set_status(status("mm95", false, false))
	ms[1].snapshot()
	await frames()
	deliver(bus_solo)
	await frames()
	var sd := WS.decode(ms[1].writes[0][4]) if ms[1].writes.size() > 0 else {}
	check("a solo room is seeded with the saved world, once", ms[1].writes.size() == 1 and sd.get("id", "") == "x", str(ms[1].writes.size()) + str(sd))
	check("and the solo client lands in it with no detour through the default", ms[2] == ["x"], str(ms[2]))
	check("picking in the solo room works at once", ms[0].choose("y") == "")
	var ms2 := member(Bus.new(), "mm96", inr)
	ms2[0].seed_choice = func(): return "greybox"
	await frames()
	ms2[0].set_status(status("mm96", false, false))
	ms2[1].snapshot()
	await frames()
	check("a saved choice equal to the default writes nothing", ms2[1].writes.size() == 0 and ms2[2] == ["greybox"], str(ms2[2]))

	# an old daemon with no `synced` field: today's behaviour, not blocked forever
	var bus4 := Bus.new()
	var m4 := member(bus4, "mm04", inr)
	await frames() # the in-room transition is seen first
	m4[0].set_status(status("mm04", null, true))
	m4[1].snapshot()
	await frames()
	check("a daemon without the field: falls back to the local snapshot", m4[2] == ["greybox"] and m4[0].choose("x") == "", str(m4[2]))

	# no status yet: not synced
	var bus5 := Bus.new()
	var m5 := member(bus5, "mm05", inr)
	m5[0].peer_synced = null
	m5[1].snapshot()
	await frames()
	check("before the first status nothing is announced", m5[2] == [] and m5[0].choose("x") != "")

	# the winner's writer is removed from the room: the room moves to the next record, and the view is told so
	var bus6 := Bus.new()
	var m6 := member(bus6, "mm06", inr)
	await frames() # the in-room transition is seen first
	m6[0].set_status(status("mm06", true, true))
	bus6.durable["pe01"] = WS.encode(5, "p1")
	bus6.durable["pe02"] = WS.encode(7, "p2")
	m6[1].snapshot()
	await frames()
	check("the highest record wins", m6[2] == ["p2"], str(m6[2]))
	m6[1].state_removed.emit(7, "member/pe02/world")
	await frames()
	check("removing the winner's record moves the room to the next one and announces it", m6[2] == ["p2", "p1"], str(m6[2]))
