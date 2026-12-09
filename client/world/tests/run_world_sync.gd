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
	var seen := []
	s.room_world_changed.connect(func(id): seen.append(id))
	return [s, f, seen]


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

	# leaving
	var left := [0]
	a[0].room_left.connect(func(): left[0] += 1)
	in_a[0] = false
	await frames()
	check("leaving the room is announced and forgets the room's state", left[0] == 1 and a[0].current() == "")
	quit(fails)
