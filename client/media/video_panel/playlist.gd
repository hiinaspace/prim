extends RefCounted
## The video panel's queue: an ordered list of entries, one of which may be the one playing.
##
## Pure data, no nodes and no video: the panel (video_panel.gd) asks it what to load next and tells
## it what the room is playing. Entries before `current` have played, entries after it are pending.
## Every entry has a stable `id`, so a reorder is visible to a test (and to a screen reader) as a
## move, not as a rewrite.
##
## Two lives. Local (a room whose playback host predates the shared queue): this object is the
## queue and the panel edits it. Shared (docs/VIDEO_QUEUE.md): the room holds the record, this
## object is a view of it (`apply_record`), every edit is a request to the room and the next
## `apply_record` is the answer, so nothing here can disagree with the room for longer than a round trip.

signal changed

## The room's queue holds 50 (crates/prim-cowatch/src/queue.rs MAX_ENTRIES); the panel's local list stops at the same
## number so a list that moves between the two never changes size.
const MAX_ENTRIES := 50

## [{id: int, url: String, title: String}]
var entries: Array = []
## Index of the playing entry, -1 when none is (nothing loaded, or the playing entry was removed).
var current := -1
## 0 off, 1 repeat all, 2 repeat one.
var repeat := 0
var shuffle := false

## Edits sent to the room and not yet answered: [{kind: "add", url: String}]. Shown dimmed, gone with the answer.
var pending_ops: Array = []
## The room's queue revision this view shows (0: not from a record).
var record_rev := 0

## Tests only: "keep_pending" never drops an unanswered edit, "merge" keeps rows the record no longer has.
var fault := ""

var _next_id := 1
## After the playing entry was removed: the index the next entry now sits at.
var _resume := 0
var _rng := RandomNumberGenerator.new()
var _played: Dictionary = {} # entry id -> true, for shuffle: each entry once per round


## Replace this view with the room's record (`PrimCowatch.queue_view()`; {} when the room has none).
## Returns true when anything the panel draws changed.
func apply_record(v: Dictionary) -> bool:
	var ents: Array = []
	var hi := 0
	for e in v.get("entries", []):
		ents.append({"id": int(e.id), "url": str(e.url), "title": title_for(str(e.url))})
		hi = maxi(hi, int(e.id))
	var cur := -1
	for i in ents.size():
		if ents[i].id == int(v.get("cur", 0)):
			cur = i
	var pend: Array = []
	for p in v.get("pending", []):
		if str(p.get("kind", "")) == "add":
			pend.append({"kind": "add", "url": str(p.get("url", ""))})
	var rep := int(v.get("repeat", 0))
	var shuf := bool(v.get("shuffle", false))
	var rev := int(v.get("rev", 0))
	if fault == "keep_pending":
		pend = pending_ops + pend
	if fault == "merge":
		for e in entries:
			if not ents.any(func(x): return x.id == e.id):
				ents.append(e)
	var same := ents == entries and cur == current and rep == repeat and shuf == shuffle and pend == pending_ops
	record_rev = rev
	if same:
		return false
	entries = ents
	current = cur
	repeat = rep
	shuffle = shuf
	pending_ops = pend
	_next_id = maxi(_next_id, hi + 1)
	_resume = 0
	changed.emit()
	return true


func seed_rng(s: int) -> void:
	_rng.seed = s


func size() -> int:
	return entries.size()


func pending_count() -> int:
	var from := (current + 1) if current >= 0 else _resume
	return maxi(entries.size() - from, 0)


func is_full() -> bool:
	return entries.size() >= MAX_ENTRIES


func entry(i: int) -> Dictionary:
	return entries[i] if i >= 0 and i < entries.size() else {}


func ids() -> Array:
	return entries.map(func(e): return e.id)


## Appends at the end of the queue. Returns the new entry's id, or 0 when the queue is full.
func add(url: String, title := "") -> int:
	if is_full() or url.strip_edges() == "":
		return 0
	var e := {"id": _next_id, "url": url.strip_edges(), "title": title}
	_next_id += 1
	entries.append(e)
	changed.emit()
	return e.id


## Inserts right after the playing entry (at the front when nothing is playing and nothing has played).
func add_next(url: String, title := "") -> int:
	if is_full() or url.strip_edges() == "":
		return 0
	var at := (current + 1) if current >= 0 else _resume
	var e := {"id": _next_id, "url": url.strip_edges(), "title": title}
	_next_id += 1
	entries.insert(at, e)
	changed.emit()
	return e.id


func remove(i: int) -> bool:
	if i < 0 or i >= entries.size():
		return false
	_played.erase(entries[i].id)
	entries.remove_at(i)
	if i < current:
		current -= 1
	elif i == current:
		current = -1
		_resume = i # what now sits at i is next
	elif current < 0 and i < _resume:
		_resume -= 1
	changed.emit()
	return true


## Moves entry `i` one place up (dir -1) or down (+1). The playing entry stays the playing entry.
func move(i: int, dir: int) -> bool:
	var j := i + dir
	if i < 0 or i >= entries.size() or j < 0 or j >= entries.size() or dir == 0:
		return false
	var e = entries[i]
	entries[i] = entries[j]
	entries[j] = e
	if current == i:
		current = j
	elif current == j:
		current = i
	changed.emit()
	return true


## Drops everything except the playing entry.
func clear() -> void:
	var keep: Array = []
	if current >= 0 and current < entries.size():
		keep = [entries[current]]
	entries = keep
	current = 0 if not keep.is_empty() else -1
	_resume = 0
	_played.clear()
	changed.emit()


## Marks entry `i` as the playing one and returns it ({} when out of range).
func play_at(i: int) -> Dictionary:
	if i < 0 or i >= entries.size():
		return {}
	current = i
	_resume = 0
	_played[entries[i].id] = true
	changed.emit()
	return entries[i]


## Nothing of the queue is playing now (another person loaded something, or it was stopped). Entries stay.
func detach() -> void:
	if current >= 0:
		_resume = current + 1
		current = -1
		changed.emit()


## The index that would play after the current entry ends, or -1 for none. Does not move anything.
func next_index() -> int:
	var n := entries.size()
	if n == 0:
		return -1
	if current >= 0 and repeat == 2:
		return current
	if shuffle:
		var left: Array = []
		for i in n:
			if i != current and not _played.has(entries[i].id):
				left.append(i)
		if left.is_empty():
			if repeat != 1:
				return -1
			var others: Array = []
			for i in n:
				if i != current:
					others.append(i)
			if others.is_empty():
				return current
			return others[_rng.randi_range(0, others.size() - 1)]
		return left[_rng.randi_range(0, left.size() - 1)]
	var i := (current + 1) if current >= 0 else _resume
	if i < n:
		return i
	return 0 if repeat == 1 else -1


## The playing entry ended: moves to the next and returns it, or {} when the queue is over.
func advance() -> Dictionary:
	var i := next_index()
	if i < 0:
		if current >= 0:
			_resume = current + 1
			current = -1
			_played.clear()
			changed.emit()
		return {}
	if shuffle and not _played.is_empty() and repeat == 1 and i != current and not _any_unplayed(i):
		_played.clear()
	return play_at(i)


## The user asked to skip: the same as the end of the entry, except repeat-one does not hold you on it.
func skip() -> Dictionary:
	var keep := repeat
	if repeat == 2:
		repeat = 0
	var r := advance()
	repeat = keep
	return r


## The entry before the current one, or {} at the start.
func previous() -> Dictionary:
	if current <= 0:
		return {}
	return play_at(current - 1)


func _any_unplayed(skip_i: int) -> bool:
	for i in entries.size():
		if i != skip_i and not _played.has(entries[i].id):
			return true
	return false


## The title to show: the given one, else something readable made from the address.
static func title_for(url: String, given := "") -> String:
	if given.strip_edges() != "":
		return given.strip_edges()
	var s := url.strip_edges()
	var q := s.find("?")
	var base := s if q < 0 else s.substr(0, q)
	var query := "" if q < 0 else s.substr(q + 1)
	if "youtube.com" in base or "youtu.be" in base:
		for kv in query.split("&"):
			if kv.begins_with("v="):
				return "YouTube " + kv.substr(2)
		if "youtu.be/" in base:
			return "YouTube " + base.get_slice("youtu.be/", 1)
	var f := base.get_file()
	if f != "" and "." in f:
		return f.uri_decode()
	var no_scheme := base.get_slice("://", 1) if "://" in base else base
	return no_scheme.trim_suffix("/")


const LINK_SCHEMES := ["http", "https", "file", "ftp", "rtsp", "rtsps", "rtmp", "rtmps", "mms", "mmsh", "udp", "tcp", "srt"]
const BAD_LINK := "That isn't a valid web address or file."


## "" when `u` has the shape of something the player can be asked to open: an address with a known scheme and a host or path
## after it, or a file path. Otherwise a plain sentence, so a typo (a lost first letter: "ttp://...") is named as one instead
## of surfacing later as a dropped connection. A link that is well formed but unplayable is not judged here.
static func link_problem(u: String) -> String:
	u = u.strip_edges()
	if u == "":
		return ""
	var at := u.find("://")
	if at >= 0:
		var scheme := u.substr(0, at).to_lower()
		var rest := u.substr(at + 3)
		if not LINK_SCHEMES.has(scheme) or rest == "" or (rest.begins_with("/") and scheme != "file") or u.contains(" "):
			return BAD_LINK
		return ""
	if u.contains(":") and not (u.length() > 2 and u[1] == ":" and (u[2] == "\\" or u[2] == "/")):
		return BAD_LINK # "ttp:/x", "htp:x": a scheme-looking prefix that is none of ours (a Windows drive path is fine)
	return ""


## The sources prim-cowatch calls live (it ignores seeks on them): mpv may still report a growing "duration" for them.
static func is_live_url(u: String) -> bool:
	for p in ["rtsp://", "rtsps://", "rtmp://", "rtmps://"]:
		if u.begins_with(p):
			return true
	return false
