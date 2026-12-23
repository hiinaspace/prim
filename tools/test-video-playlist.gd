# Checks for the video panel's queue model (client/media/video_panel/playlist.gd): order, the playing
# entry through every edit, auto-advance, repeat, shuffle, limits.
#   godot --headless --path client --script ../tools/test-video-playlist.gd
extends SceneTree

const Playlist := preload("res://media/video_panel/playlist.gd")
var bad := 0


func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok:
		bad += 1


func urls(p) -> Array:
	return p.entries.map(func(e): return e.url)


func make(n := 4):
	var p = Playlist.new()
	for i in n:
		p.add("http://x/%d.mp4" % i)
	return p


func _initialize() -> void:
	var p = make()
	check(urls(p) == ["http://x/0.mp4", "http://x/1.mp4", "http://x/2.mp4", "http://x/3.mp4"], "add appends in order")
	check(p.add("  ") == 0 and p.size() == 4, "a blank address is not added")
	var ids0: Array = p.ids()
	check(ids0.size() == 4 and ids0[0] != ids0[1], "entries have distinct ids")

	# play and advance
	p.play_at(0)
	check(p.current == 0 and p.pending_count() == 3, "play_at marks the playing entry; 3 pending")
	var e: Dictionary = p.advance()
	check(e.get("url", "") == "http://x/1.mp4" and p.current == 1, "advance moves to the next entry once")
	p.advance(); p.advance()
	check(p.current == 3, "advance walks to the last entry")
	check(p.advance().is_empty() and p.current == -1, "advance past the end returns nothing and nothing is playing")
	check(p.size() == 4, "the entries stay after the queue is over")

	# play next
	p = make()
	p.play_at(1)
	var nid: int = p.add_next("http://x/new.mp4")
	check(p.entries[2].id == nid and p.current == 1, "play next lands right after the playing entry")
	p.detach()
	p = make()
	p.add_next("http://x/first.mp4")
	check(p.entries[0].url == "http://x/first.mp4", "play next with nothing playing goes to the front")

	# remove
	p = make()
	p.play_at(2)
	var playing_id: int = p.entries[2].id
	p.remove(0)
	check(p.current == 1 and p.entries[p.current].id == playing_id, "removing an earlier entry keeps the playing entry")
	p.remove(2)
	check(p.current == 1 and p.entries[1].id == playing_id, "removing a later entry keeps the playing entry")
	p.remove(1)
	check(p.current == -1, "removing the playing entry leaves nothing playing")
	p = make()
	p.play_at(1)
	p.remove(1)
	check(p.advance().get("url", "") == "http://x/2.mp4", "after removing the playing entry, the entry that took its place plays next")
	check(not p.remove(9) and not p.remove(-1), "removing out of range does nothing")

	# move
	p = make()
	p.play_at(1)
	playing_id = p.entries[1].id
	check(p.move(1, 1) and p.current == 2 and p.entries[2].id == playing_id, "moving the playing entry down: it is still the playing one")
	check(p.move(0, 1) and p.current == 2 and p.entries[2].id == playing_id, "moving another entry past it (down) leaves the playing index")
	check(p.move(3, -1) and p.current == 3 and p.entries[3].id == playing_id, "an entry moved up over the playing one pushes it down")
	check(not p.move(0, -1) and not p.move(3, 1), "moving past either end does nothing")
	p = make()
	var order: Array = p.ids()
	p.move(0, 1)
	p.move(1, 1)
	check(p.ids() == [order[1], order[2], order[0], order[3]], "reorder is a move: ids follow their entries")

	# repeat
	p = make(3)
	p.play_at(2)
	p.repeat = 1
	check(p.advance().get("url", "") == "http://x/0.mp4" and p.current == 0, "repeat all wraps to the first entry")
	p.repeat = 2
	check(p.advance().get("url", "") == "http://x/0.mp4" and p.current == 0, "repeat one plays the same entry again")
	check(p.skip().get("url", "") == "http://x/1.mp4" and p.repeat == 2, "skip leaves repeat one (and keeps the setting)")
	p.repeat = 0
	p.play_at(2)
	check(p.skip().is_empty(), "skip at the last entry, repeat off: the queue is over")

	# previous
	p = make(3)
	p.play_at(2)
	check(p.previous().get("url", "") == "http://x/1.mp4" and p.current == 1, "previous goes one back")
	p.play_at(0)
	check(p.previous().is_empty() and p.current == 0, "previous at the start does nothing")

	# clear
	p = make()
	p.play_at(2)
	p.clear()
	check(p.size() == 1 and p.current == 0 and p.entries[0].url == "http://x/2.mp4", "clear keeps only the playing entry")
	p.detach()
	p.clear()
	check(p.size() == 0, "clear with nothing playing empties the queue")

	# shuffle: each entry once per round, never the playing one twice in a row
	p = make(6)
	p.seed_rng(7)
	p.shuffle = true
	p.play_at(0)
	var seen := {0: true}
	var ok := true
	for i in 5:
		var s: Dictionary = p.advance()
		if s.is_empty() or seen.has(p.current):
			ok = false
		seen[p.current] = true
	check(ok and seen.size() == 6, "shuffle plays every entry once per round")
	check(p.advance().is_empty(), "after the shuffled round (repeat off) the queue is over")
	p = make(6)
	p.seed_rng(3)
	p.shuffle = true
	p.repeat = 1
	p.play_at(0)
	var many := true
	for i in 30:
		var before: int = p.current
		p.advance()
		if p.current == before or p.current < 0:
			many = false
	check(many, "shuffle with repeat all never gets stuck or repeats the playing entry")

	# limit
	p = Playlist.new()
	for i in Playlist.MAX_ENTRIES:
		p.add("http://x/%d" % i)
	check(p.add("http://x/over") == 0 and p.size() == Playlist.MAX_ENTRIES, "the queue stops at its limit")

	# titles
	check(Playlist.title_for("https://example.org/a/My%20Movie.mkv?x=1") == "My Movie.mkv", "title: file name, decoded, query dropped")
	check(Playlist.title_for("https://www.youtube.com/watch?v=abc123&t=5") == "YouTube abc123", "title: YouTube id")
	check(Playlist.title_for("https://example.org/live/") == "example.org/live", "title: no file name falls back to the address")
	check(Playlist.title_for("x", "Given") == "Given", "title: a given title wins")

	# link shape: a typo is named, a well-formed link is left to the player
	for good in ["https://example.org/a.mp4", "http://10.0.0.5:8080/f", "rtmp://live.example/x", "/home/me/My Film.mp4", "~/film.mkv", "film.mp4", "C:\\films\\a.mp4", "file:///tmp/a.mp4"]:
		check(Playlist.link_problem(good) == "", "link ok: " + good)
	for typo in ["ttp://example.org/a.mp4", "htps://example.org/a", "http://", "ttp:/example.org/a", "http:///x", "http://exa mple.org/x"]:
		check(Playlist.link_problem(typo) == Playlist.BAD_LINK, "link refused: " + typo)

	print("test-video-playlist: %d failure(s)" % bad)
	quit(1 if bad > 0 else 0)
