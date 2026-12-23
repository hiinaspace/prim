extends SceneTree
## The video panel's list as a view of the room's queue record (docs/VIDEO_QUEUE.md), headless: a fake room that holds a
## record, takes the panel's requests and answers them the way the machine would (applied, or refused with a message).
## What it proves is reconciliation: whatever the panel showed before the answer, the rows after it are the record's.
##   godot --headless --xr-mode off --path client --script ../tools/test-video-queue-view.gd
## PRIM_QVIEW_FAULT=keep_pending|merge seeds a fault in the playlist (an unanswered edit that never goes away; rows the
## record dropped that stay), to prove the checks can fail.

const Host := preload("res://media/video_panel/panel_host.gd")
const PanelS := preload("res://media/video_panel/video_panel.gd")

class FakeRoom extends Node:
	signal changed
	signal ended(token: int, source: String)
	signal queue_notice(kind: String, text: String)
	var available := true
	var capable := true
	var current_source := ""
	var token := 0
	var status_text := ""
	var last_report := {}
	var rev := 1
	var entries: Array = [] # [{id, url}]
	var cur := 0
	var repeat := 0
	var shuffle := false
	var pending: Array = [] # [{kind, url, next, play}]
	var next_id := 1
	var log: Array = []
	func queue_capable() -> bool: return capable
	func queue_stamp() -> int: return rev * 64 + pending.size() + 1
	func queue_view() -> Dictionary:
		return {"rev": rev, "cur": cur, "repeat": repeat, "shuffle": shuffle, "entries": entries.duplicate(true), "pending": pending.map(func(p): return {"kind": p.kind, "url": p.get("url", "")})}
	func queue_add(url: String, nxt: bool, play: bool) -> void:
		log.append(["add", url, nxt, play])
		pending.append({"kind": "add", "url": url, "next": nxt, "play": play})
	func queue_remove(id: int) -> void: log.append(["remove", id])
	func queue_move(id: int, after: int) -> void: log.append(["move", id, after])
	func queue_clear() -> void: log.append(["clear"])
	func queue_play_at(id: int) -> void: log.append(["play_at", id])
	func queue_next() -> void: log.append(["next"])
	func queue_previous() -> void: log.append(["previous"])
	func queue_set_mode(r: int, s: int) -> void: log.append(["mode", r, s])
	func load_source(u: String) -> void: log.append(["load", u])
	func position_s() -> float: return 0.0
	func duration_s() -> float: return 0.0
	func is_paused() -> bool: return false
	func toggle() -> void: pass
	func play() -> void: pass
	func seek_to(_s: float) -> void: pass
	func set_media_volume(_p: float) -> void: pass
	# the room's answers
	func answer_applied() -> void:
		var p: Dictionary = pending.pop_front()
		var e := {"id": next_id, "url": p.url}
		next_id += 1
		if p.next and cur != 0:
			var at := 0
			for i in entries.size():
				if entries[i].id == cur:
					at = i + 1
			entries.insert(at, e)
		else:
			entries.append(e)
		if p.play:
			cur = e.id
		rev += 1
	func answer_refused(text: String) -> void:
		pending.pop_front()
		queue_notice.emit("queue_refused", text)

var fails := 0


func ok(name: String, cond: bool, detail := "") -> void:
	if cond:
		print("ok   ", name)
	else:
		fails += 1
		print("FAIL ", name, "  ", detail)


func _initialize() -> void:
	call_deferred("_run")


func frames(n := 3) -> void:
	for i in n:
		await process_frame


func rows(panel) -> Array:
	var out: Array = []
	for c in panel._rows.get_children():
		if c.name.begins_with("Row") and c.has_node("RowMain"):
			out.append(c.get_node("RowMain").text)
	return out


func pending_rows(panel) -> int:
	var n := 0
	for c in panel._rows.get_children():
		if c.name.begins_with("Pending"):
			n += 1
	return n


func _run() -> void:
	var fault := OS.get_environment("PRIM_QVIEW_FAULT")
	var room := FakeRoom.new()
	var host = Host.new()
	root.add_child(host)
	root.add_child(room)
	var cam := Camera3D.new()
	root.add_child(cam)
	host.setup(room, cam, null)
	var panel = host.panel
	panel.playlist.fault = fault
	await frames()
	ok("a room whose playback host understands the queue puts the panel in shared mode", panel.shared)

	# --- an add shows as pending, then as the room's row
	panel._url.text = "https://example.test/a.mp4"
	panel._commit(2)
	await frames()
	ok("an add is sent to the room, not kept here", room.log.size() == 1 and room.log[0][0] == "add" and panel.playlist.size() == 0, str(room.log))
	ok("until the room answers it shows as one dimmed pending row", pending_rows(panel) == 1 and rows(panel).is_empty())
	room.answer_applied()
	await frames()
	ok("the answer replaces it with the room's row (and no pending one)", rows(panel).size() == 1 and pending_rows(panel) == 0, str(rows(panel)))

	# --- a refused add leaves nothing behind
	panel._url.text = "https://example.test/b.mp4"
	panel._commit(2)
	await frames()
	ok("a second add is pending", pending_rows(panel) == 1)
	room.answer_refused("The queue is full (50 links).")
	await frames()
	ok("a refusal leaves no ghost row", rows(panel).size() == 1 and pending_rows(panel) == 0, "rows=%s pending=%d" % [str(rows(panel)), pending_rows(panel)])
	ok("and the panel says why", panel._msg.begins_with("The queue is full"), panel._msg)

	# --- the room reorders and removes behind our back (other clients)
	for u in ["b", "c", "d"]:
		panel._url.text = "https://example.test/%s.mp4" % u
		panel._commit(2)
		room.answer_applied()
		await frames()
	ok("four entries from the room", rows(panel).size() == 4, str(rows(panel)))
	room.entries = [room.entries[3], room.entries[0], room.entries[2]] # d, a, c: b is gone, d moved up
	room.rev += 1
	await frames()
	var r := rows(panel)
	ok("a reorder and a removal by others show exactly as the record has them", r.size() == 3 and r[0].ends_with("d.mp4") and r[1].ends_with("a.mp4") and r[2].ends_with("c.mp4"), str(r))

	# --- edits are requests by id
	panel._move(room.entries[2].id, -1)
	panel._remove(room.entries[0].id)
	panel._on_next()
	panel._on_clear()
	panel._play_index(1)
	var ops := room.log.map(func(l): return l[0])
	ok("move, remove, next, clear and play are requests to the room", ops.slice(-5) == ["move", "remove", "next", "clear", "play_at"], str(ops))
	var mv: Array = room.log[room.log.size() - 5]
	ok("a move up means 'after the entry two places up' (here: first)", mv[1] == room.entries[2].id and mv[2] == room.entries[0].id, str(mv))
	ok("and nothing changed here until the room says so", panel.playlist.size() == 3)

	# --- a room whose host is older: the panel's own list takes over
	room.capable = false
	await frames()
	ok("an older playback host puts the panel back on its own queue", not panel.shared)
	panel._url.text = "https://example.test/local.mp4"
	panel._commit(2)
	ok("and an add is then local", panel.playlist.entries.any(func(e): return e.url.ends_with("local.mp4")))

	host.free()
	print("test-video-queue-view: ", "all passed" if fails == 0 else "FAILED (%d)" % fails)
	quit(1 if fails > 0 else 0)
