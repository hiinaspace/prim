extends RefCounted
## Who dropped and who left, in one plain line (S, 2026-12-23: a dropped connection should look
## different from someone leaving, so the room notices "did they disconnect? let's pause until
## they come back"). Nothing here pauses anything: people pause by hand.
##
## The daemon already tells the two apart: a clean leave (quit, Leave room) signs the member's
## presence offline; a crash, a killed process or a network cut lets it go stale. prim-client's
## roster says "offline" and "not_responding" for those. The wording here is a placeholder: how it
## looks is S's call.

## How long "X left" stays up after a clean leave.
const LEFT_SHOW_MS := 10000


## prim-client's roster presence ("online", "not_responding", "offline") in the menu's words.
static func presence_of(p: String) -> String:
	match p:
		"online":
			return "online"
		"not_responding":
			return "dropped"
	return "offline"


## `members`: key -> {"presence": "online" | "dropped" | "offline"}; `names`: key -> display name
## ("" for none); `left`: key -> the ms (same clock as `now_ms`) its clean leave was heard.
## A dropped member is named for as long as it stays dropped; one who left, for LEFT_SHOW_MS.
static func text(members: Dictionary, names: Dictionary, left: Dictionary, now_ms: int, me := "") -> String:
	var dropped := []
	var gone := []
	for k in members.keys():
		if k == me:
			continue
		var p := str((members[k] as Dictionary).get("presence", ""))
		if p == "dropped":
			dropped.append(_name(k, names))
		elif p == "offline" and left.has(k) and now_ms - int(left[k]) < LEFT_SHOW_MS:
			gone.append(_name(k, names))
	dropped.sort()
	gone.sort()
	var parts := []
	if not dropped.is_empty():
		parts.append("%s dropped — connection lost" % _join(dropped))
	if not gone.is_empty():
		parts.append("%s left" % _join(gone))
	return "; ".join(parts)


static func _name(k: String, names: Dictionary) -> String:
	var n := str(names.get(k, ""))
	return n if n != "" else k.left(8)


static func _join(list: Array) -> String:
	if list.size() <= 1:
		return "".join(list)
	return ", ".join(list.slice(0, list.size() - 1)) + " and " + str(list[-1])
