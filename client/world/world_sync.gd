extends Node
## Keeps the room's current world (room state, see world_state.gd) and tells the owner when it changes.
##
## While the client is in a room, `member/*/world` is watched. The room's world is the winner of the records (greatest
## rev, then writer key); with no record it is the default world. `choose(id)` writes a record and does nothing else:
## the chooser switches when the state comes back, like everyone else, so a client's view never gets ahead of the room.
## A client that joins or reconnects reads the whole state first (`synced`) and applies what is current.
##
## `room_world_changed(id)` fires when the room's world differs from the last one announced. An id the room has but this
## client does not is the owner's problem (room_view.gd shows the message and stays where it is).

const WorldState := preload("res://world/world_state.gd")

signal room_world_changed(id: String)
signal write_failed(message: String) # the daemon refused a world write: say so, the pick is not pending any more
signal room_left # was in a room, is not now: the world on screen stays and choices are local again

## How long a room with no world record must stay quiet before it counts as "the default": a joiner's first snapshot can be
## empty a moment before the peers' state arrives, and it must not bounce through the default world meanwhile.
var settle_s := 2.0
var default_id := "greybox"

var client
var in_room := Callable() # () -> bool
var records := {} # writer -> {rev, id}
var synced := false # the local view of the state is complete (the subscription's SnapshotDone)
var peer_synced = null # the daemon's word, as of the last status: true / false, or null (no status yet)
var peers_expected := false # some other member looks reachable (connected, or online with a fresh presence)
var legacy_daemon := false # the daemon's status has no `synced` field: fall back to the local snapshot alone
var seed_choice := Callable() # () -> world id: what a lone founder of its own (solo) room starts the room in; "" for none
var seeded := false
var _seeded_at := 0
var announced := ""
var last_error := ""
var _sub := -1
var _was_in_room := false
var _quiet := 0.0
var _pending := {} # request id -> world id, for every pick the daemon has not answered yet


func setup(c, in_room_fn: Callable) -> void:
	client = c
	in_room = in_room_fn
	name = "WorldSync"
	client.state_value.connect(_on_value)
	client.state_removed.connect(_on_removed)
	client.state_reset.connect(_on_reset)
	client.snapshot_done.connect(_on_snapshot_done)
	client.reply.connect(_on_reply)
	_sub = client.subscribe(WorldState.PATTERN)


## Feed each status reply (the dictionary under "status"). The room is synced when the daemon says it holds a peer's
## snapshot (`synced`), when the daemon predates that field, or when no other member could answer (a lone member who
## resumed a room has nobody to sync from, and must still be able to pick).
func set_status(st: Dictionary) -> void:
	var me := str(st.get("me", ""))
	var expected := false
	for m in st.get("members", []):
		if str(m.get("key", "")) == me:
			continue
		if bool(m.get("connected", false)) or (bool(m.get("online", false)) and bool(m.get("fresh", false))):
			expected = true
	peers_expected = expected
	legacy_daemon = not st.has("synced")
	peer_synced = null if legacy_daemon else bool(st["synced"])


## True when what this client holds is the room's state, not just its own store's.
func room_synced() -> bool:
	if not synced:
		return false
	if legacy_daemon:
		return true
	if peer_synced == null:
		return false # no status yet
	return bool(peer_synced) or not peers_expected


func is_in_room() -> bool:
	return in_room.is_valid() and bool(in_room.call())


## The id the room is in right now ("" before its state has arrived).
func current() -> String:
	if not room_synced():
		return ""
	var w := WorldState.resolve(records)
	return str(w.id) if not w.is_empty() else default_id


## Ask the room to move to `id`. "" when asked; otherwise why not, in words for the menu.
func choose(id: String) -> String:
	if not is_in_room():
		return "You are not in a room."
	if not WorldState.valid_id(id):
		return "That world cannot be shared with a room."
	if not room_synced():
		return "Picking a world is not available yet: still syncing with the room."
	var rev := WorldState.next_rev(records)
	var req: int = client.write_state("member", WorldState.NAME, false, true, WorldState.encode(rev, id))
	if req < 0:
		return "Could not reach the room."
	_pending[req] = id
	last_error = ""
	return ""


func _on_value(sub: int, path: String, writer: String, _live: bool, value: PackedByteArray) -> void:
	if sub != _sub:
		return
	var parts := path.split("/")
	if parts.size() != 3 or parts[0] != "member" or parts[2] != WorldState.NAME or parts[1] != writer:
		return
	var d := WorldState.decode(value)
	if d.is_empty():
		records.erase(writer) # not a record this version knows: as if absent
	else:
		records[writer] = d
	_quiet = 0.0
	_evaluate()


func _on_removed(sub: int, path: String) -> void:
	if sub != _sub:
		return
	var parts := path.split("/")
	if parts.size() == 3 and records.erase(parts[1]):
		_quiet = 0.0
		_evaluate()


func _on_reset(sub: int) -> void:
	if sub != _sub:
		return
	records.clear()
	synced = false


func _on_snapshot_done(sub: int) -> void:
	if sub != _sub:
		return
	synced = true
	_quiet = 0.0
	_evaluate()


func _on_reply(req: int, data: Dictionary) -> void:
	if not _pending.has(req):
		return # not a pick of ours, or one from a room we have left
	_pending.erase(req)
	if data.get("kind", "") == "error":
		last_error = "The room did not accept the change (%s)." % str(data.get("code", "error"))
		write_failed.emit(last_error)


func _process(dt: float) -> void:
	var now_in := is_in_room()
	if now_in != _was_in_room:
		_was_in_room = now_in
		announced = ""
		last_error = ""
		if not now_in:
			room_left.emit()
			records.clear() # the next room has its own world
			_pending.clear() # a late reply for a pick in the room we left is not ours to show
			synced = false
			peer_synced = null
			seeded = false
		_quiet = 0.0
	if now_in and room_synced():
		_quiet += dt
		_evaluate()


func _evaluate() -> void:
	if not is_in_room() or not room_synced():
		return
	var w := WorldState.resolve(records)
	var id := str(w.id) if not w.is_empty() else default_id
	if id == announced:
		return
	if w.is_empty() and _quiet < settle_s:
		return # maybe the peers' state has not arrived yet
	if w.is_empty() and seeded and Time.get_ticks_msec() - _seeded_at < 3000:
		return # our own seed is on its way back
	if w.is_empty() and not peers_expected and not seeded and seed_choice.is_valid():
		# A solo room starts in the world this client already chose, not the default.
		var want := str(seed_choice.call())
		if want != "" and want != default_id and WorldState.valid_id(want) and choose(want) == "":
			seeded = true
			_seeded_at = Time.get_ticks_msec()
			return
	announced = id
	room_world_changed.emit(id)
