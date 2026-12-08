extends Node
## Godot's face of "be in a room" (round A1: a thin client, no supervision).
##
## Everything stateful lives in Rust: `prim session` (the supervisor process) starts and
## keeps the room daemon and voice and survives Godot; `PrimClient` (prim-client's room
## model) holds status, names, chat, the default-name rule and the pending-request
## table. This node (1) makes sure a session is running, (2) turns button presses into
## session requests and PrimClient calls, and (3) maps `PrimClient.room_view()` plus the
## session status onto the phases the menu draws. It never spawns or kills a process.
##
## phase: connecting -> choose (no room; see `error`) | pending (starting, or joining
##        and nobody has answered yet) | in_room | removed (the room removed me)
## Closing the window with a tray live (`tray_live`) hides it (no rendering; voice and cowatch
## audio go on) and the session's tray Show brings it back; with no tray it leaves the room and
## quits. PRIM_CLOSE_KEEPS_SESSION=1 / --keep-session close Godot alone instead. Killing Godot
## never touches the session. `quit_prim()` ends everything. The session owns the window's
## wanted state (`window.want_visible`); this node follows it and reports its own.

signal changed

const POLL_S := 0.15
const SESSION_POLL_S := 0.5
const HIDDEN_FPS := 10 # a hidden window still answers events, but does not spin a core
const CONNECT_WAIT_S := 3.0
const INTENT_WAIT_MS := 3000
## A session snapshot older than this is not shown as current (the session may be stalled).
const VOICE_STALE_MS := 2000

var client: PrimClient
var socket := ""
var extra_args: PackedStringArray = [] # daemon args for the next create/join: --relay, --bind, --peer-addr ...
var phase := "connecting"
var error := ""
var attached := false # always false now: a session never adopts a daemon it did not start
var me := ""
var lifecycle := "dead"
var room_name := ""
var members := {} # key -> {online, connected}
var names := {} # key -> display name
var invite := ""
var daemon_pid := -1 # always -1: Godot does not own the daemon (kept for older tests)
var max_members_seen := 0
var removed_members: Array = [] # keys the daemon told us were removed
var starting_kind := ""
var voice := {} # last session voice state: running, wanted, mic, deaf, state, detail, pid, starts, audio_open, audio_error
var session_ready := false
var tray_live := false # the session has a tray icon (round T1); false until then
var hidden := false # the window is hidden to the tray (not rendering)
var _raise_seen := -1
var _prev_mode := Window.MODE_WINDOWED
var _report_t := 0.0
var _t := 0.0
var _poll := 0.0
var _session_poll := 0.0
var _pending_name := ""
var _last := ""
var _cancelling := false
var _starting := false
## Started by a session (`prim open`): that session is this window's parent and the only one it talks to.
var session_owned := OS.get_environment("PRIM_SESSION_CLIENT") == "1"
var _lost_n := 0 # consecutive failed replies from the session
var _hiding := false # a hide request is in flight: a close that arrives now is the second one
var _quitting := false # this window is ending (asked to, or the session said it is quitting): never start another session
var _prev_fps := 0
var _session_room := "none"
var _session_error := ""
var _calls := {} # session request id -> [Callable(data), request number]
var _intents := {} # "mic" / "deafen" -> {want, dirty, sent_at}
var _req_n := 0
var _cur_n := 0 # request number of the reply being handled
var _applied_n := 0 # newest request number whose reply was applied
var _voice_at := 0 # when the current `voice` snapshot arrived (ms)


func setup(c: PrimClient, sock: String, default_name: String) -> void:
	client = c
	# Close is ours to answer: hide to the tray, or leave and quit (see on_close_request).
	get_tree().set_auto_accept_quit(false)
	socket = sock if sock != "" else c.default_socket_path()
	var env_args := OS.get_environment("PRIM_DAEMON_ARGS").strip_edges()
	if env_args != "":
		extra_args = PackedStringArray(env_args.split(" ", false))
	# The session spawns `prim` itself; point it at a dev build when there is one.
	if OS.get_environment("PRIM_BIN") == "":
		var dev := ProjectSettings.globalize_path("res://../target/debug/prim" + (".exe" if OS.get_name() == "Windows" else ""))
		if FileAccess.file_exists(dev):
			OS.set_environment("PRIM_BIN", dev)
	# The name a member gets when it has none is written by PrimClient (prim-client).
	client.set_default_name(default_name)
	client.session_reply.connect(_on_session_reply)
	client.member_event.connect(_on_member_event)
	client.removed.connect(_on_removed)
	client.connect_to(socket)
	# The window never starts a session: `prim open` starts the product and then this window.
	# Only a dev run (see `_may_start_session`) may start one, and only here at startup.
	_request("ensure" if _may_start_session() else "attach", "", [], func(d):
		session_ready = d.get("ok", false)
		if not session_ready:
			_session_error = "No Prim session to attach to: %s" % d.get("error", "unknown error")
			_gone(_session_error + "\nStart Prim with `prim open` (or tools/prim-try); this window does not start a session itself.")
			return
		_apply_session(d))


## A directly started engine (`godot --path client`, no session behind it) may start a session
## only when asked to, explicitly: PRIM_DEV_ENSURE_SESSION=1, `--ensure-session`, or a test role.
func _may_start_session() -> bool:
	if session_owned:
		return false
	var a := OS.get_cmdline_user_args()
	return OS.get_environment("PRIM_DEV_ENSURE_SESSION") == "1" or "--ensure-session" in a or "--role" in a or "--verify" in a


## The session is gone and there is nothing to bring it back: say so and end this window.
func _gone(msg: String) -> void:
	if _quitting:
		return
	_quitting = true
	# Printed (the launcher's terminal and client.log carry it) and then out: no dialog, which
	# blocks until answered and would keep a hidden or unattended window alive.
	printerr("prim: ", msg)
	get_tree().quit(2)


func short(key: String) -> String:
	return key.left(8)


func display_name() -> String:
	return names.get(me, "")


# ---- actions the menu calls. Each is one session request or one PrimClient call; the
# ---- same list is `prim ctl session ...` / `prim ctl ...` from a shell. -------------

func host_room(room_label := "") -> void:
	_start("create", room_label, "found")


func join_room(token: String) -> void:
	token = token.strip_edges()
	if not token.begins_with("prim1"):
		_fail("That is not an invite (it should start with prim1).")
		return
	_start("join", token, "join")


func make_invite(expiry_ms := 0) -> void:
	invite = ""
	client.make_invite(expiry_ms)


func set_display_name(n: String) -> void:
	_pending_name = n.strip_edges()
	_send_name()


func revoke(key: String) -> void:
	client.revoke(key)


func leave_room() -> void:
	_request("leave", "", [], _apply_session)


func cancel_start() -> void:
	_request("cancel", "", [], _apply_session)


## A click always sends what the person last chose (never compared with a cached value), one
## request at a time per toggle so they cannot reach the session out of order: while one is
## waiting for its reply the newest choice waits behind it, and the last click wins.
func set_mic(on: bool) -> void:
	_intent("mic", on)


func set_deafen(on: bool) -> void:
	_intent("deafen", on)


func _intent(which: String, on: bool) -> void:
	var it: Dictionary = _intents.get(which, {"want": on, "dirty": false, "sent_at": -100000})
	it["want"] = on
	it["dirty"] = true
	_intents[which] = it
	_pump(which)


func _pump(which: String) -> void:
	var it: Dictionary = _intents[which]
	if not it["dirty"]:
		return
	# A reply that never comes (the session died) frees the toggle after a while.
	if Time.get_ticks_msec() - int(it["sent_at"]) < INTENT_WAIT_MS:
		return
	it["dirty"] = false
	it["sent_at"] = Time.get_ticks_msec()
	var on: bool = it["want"]
	var op := ("mic_" if which == "mic" else "deafen_") + ("on" if on else "off")
	_request(op, "", [], func(d):
		it["sent_at"] = -100000
		_apply_session(d)
		_pump(which))


func set_voice(on: bool) -> void:
	_request("voice_on" if on else "voice_off", "", [], _apply_session)


func send_chat(text: String) -> void:
	client.chat_send(text)


## Close Godot, leaving the session, room and voice running (what the window's X does
## when a tray is live, or when PRIM_CLOSE_KEEPS_SESSION=1 / --keep-session is given).
func close_window() -> void:
	get_tree().quit()


## The window's close request. With no tray there would be a live microphone and nothing
## visible, so close means leave the room and stop everything; with a tray (or the
## override) it only closes Godot.
func on_close_request() -> void:
	if OS.get_environment("PRIM_CLOSE_KEEPS_SESSION") == "1" or "--keep-session" in OS.get_cmdline_user_args():
		close_window()
	elif not session_owned:
		# A directly started engine (dev): no session of ours stands behind the window, so close
		# means quit and nothing is ever hidden.
		leave_and_quit()
	elif hidden or _hiding:
		# Closed again while "hidden" (or before the hide was answered): the window is evidently
		# still on screen (a compositor that ignores minimize, or a fast second click), so a
		# second close is the way out.
		leave_and_quit()
	elif get_viewport().use_xr:
		if tray_live:
			close_window()
		else:
			leave_and_quit()
	else:
		hide_window()


## Hide the window to the tray: nothing renders; the session, voice and cowatch audio go on.
## The session decides (it knows whether an icon is live right now; the cached `tray_live` can be
## stale): it accepts the hide only with a live icon, and otherwise this is a close with no tray.
func hide_window() -> void:
	if hidden or _hiding:
		return
	_hiding = true
	_request("hide_window", "", [], func(d):
		_hiding = false
		var w: Dictionary = d.get("window", {})
		if _quitting:
			return
		# Only an ok reply (the session answers anyone else with an error) that says the hide is
		# in effect counts; anything else is a close with no tray.
		if d.get("ok", false) == true and d.get("tray_live", false) == true and w.get("want_visible", true) == false:
			_minimize()
			_apply_session(d)
		else:
			leave_and_quit())


func _minimize() -> void:
	if hidden:
		return
	hidden = true
	# Godot cannot unmap its main window ("can't change visibility of main window"), so
	# "hidden" is minimized and not rendering.
	_prev_mode = get_window().mode
	get_window().mode = Window.MODE_MINIMIZED
	_report_t = 0.2
	_settle_hidden()


## Rendering stops and the loop slows down only once the window is really gone. A compositor
## that ignores minimize (tiling ones) leaves the window up and focused; freezing it then would
## leave a window that looks hung, so there closing quits, as it does with no tray.
func _settle_hidden() -> void:
	if DisplayServer.get_name() != "headless":
		await get_tree().create_timer(0.7).timeout
		if not hidden:
			return
		if DisplayServer.window_is_focused():
			printerr("prim: compositor ignored minimize (the window is still focused); close quits")
			leave_and_quit()
			return
	_prev_fps = Engine.max_fps
	Engine.max_fps = HIDDEN_FPS
	RenderingServer.render_loop_enabled = false


## Bring the window back (the tray's Show): no reload, rendering resumes.
func show_window() -> void:
	if not hidden:
		return
	hidden = false
	RenderingServer.render_loop_enabled = true
	Engine.max_fps = _prev_fps
	get_window().mode = _prev_mode if _prev_mode != Window.MODE_MINIMIZED else Window.MODE_WINDOWED
	get_window().grab_focus()
	_request("window_visible", "", [], _apply_session)


## Leave the room (so friends see it), then stop the session, room daemon and voice.
func leave_and_quit() -> void:
	_quitting = true
	# A session that does not answer must not leave a window nobody can close.
	get_tree().create_timer(4.0).timeout.connect(func(): get_tree().quit())
	# One request: the session leaves and quits on its own time, so a slow leave cannot be
	# outlasted by this process's exit.
	_request("leave_quit", "", [], func(_d): get_tree().quit())


## Stop everything (voice, the room daemon, the session), then close Godot.
func quit_prim() -> void:
	_quitting = true
	_request("quit", "", [], func(_d): get_tree().quit())


## Stop the session without closing Godot (tests clean up with this).
func quit_session(done := Callable()) -> void:
	_request("quit", "", [], func(d):
		if done.is_valid():
			done.call(d))


func _notification(what: int) -> void:
	if what == NOTIFICATION_WM_CLOSE_REQUEST:
		on_close_request()


# ---- internals -------------------------------------------------------------------

func _start(op: String, arg: String, kind: String) -> void:
	error = ""
	_cancelling = false
	_starting = true
	starting_kind = kind
	phase = "pending"
	_emit()
	_request(op, arg, extra_args, func(d):
		_starting = false
		if not d.get("ok", false):
			_fail(str(d.get("error", "Could not start the room.")))
		_apply_session(d))


## The session says whether the window should be shown (its tray's Show, `prim open`, a tray
## host that went away); follow it. A new `raise_seq` raises a window that is already open.
func _follow_window(w: Dictionary) -> void:
	if w.is_empty():
		return
	var want: bool = w.get("want_visible", true)
	var seq := int(w.get("raise_seq", 0))
	if hidden and want:
		show_window()
	elif not hidden and not want and tray_live and session_owned and not get_viewport().use_xr:
		_minimize()
	elif not hidden and _raise_seen >= 0 and seq != _raise_seen:
		get_window().grab_focus()
	_raise_seen = seq


## A request to the session (see PrimClient.session_request for the ops); `cb` gets its answer.
func call_session(op: String, arg: String, extra, cb: Callable) -> void:
	if client == null:
		cb.call({"ok": false, "error": "not connected"})
		return
	_request(op, arg, extra, cb)


## How long ago the current `voice` snapshot arrived (ms); the panel's staleness rule needs it.
func voice_age_ms() -> int:
	return maxi(0, Time.get_ticks_msec() - _voice_at)


func _request(op: String, arg: String, extra, cb: Callable) -> void:
	var id := client.session_request(op, arg, PackedStringArray(extra))
	_req_n += 1
	_calls[id] = [cb, _req_n]


func _on_session_reply(id: int, data: Dictionary) -> void:
	var entry = _calls.get(id, [Callable(), 0])
	_calls.erase(id)
	var cb: Callable = entry[0]
	_cur_n = int(entry[1])
	if cb.is_valid():
		cb.call(data)
	_cur_n = 0


## True only while the voice process says its audio devices are open right now. The mic and
## deafen toggles are live only then: a process that is starting, restarting, or lost its
## device is not a reason to show controls that do nothing.
func voice_ready() -> bool:
	return voice.get("running", false) and voice.get("audio_open", false)


## Why audio is not open, or "" while it is (see `voice_ready`). The room menu shows it as
## "Voice off: ...", so a missing audio device reads as that and not as mute buttons that do
## nothing.
func voice_off_reason() -> String:
	if voice_ready():
		return ""
	if voice.is_empty():
		return "waiting for the session"
	var detail: String = str(voice.get("detail", ""))
	var err: String = str(voice.get("audio_error", ""))
	if voice.get("running", false):
		return err if err != "" else "opening the audio devices"
	match str(voice.get("state", "off")):
		"failed":
			return detail if detail != "" else "the voice process stopped"
		"busy":
			return "another program holds the voice lease"
		"restarting":
			return detail if detail != "" else "restarting"
		_:
			if detail != "":
				return detail
			return "starting" if voice.get("wanted", false) else "not running"


func _apply_session(d: Dictionary) -> void:
	if not d.get("ok", false):
		if _quitting:
			return
		# The session went away (quit, killed, crashed). Its room daemon and voice died with it,
		# so the call is over. A window never starts another session: it ends, saying why. A few
		# failures in a row, not one slow reply.
		voice = {}
		_emit()
		_lost_n += 1
		if session_ready and _lost_n >= 4:
			_gone("the Prim session ended (%s); closing this window." % str(d.get("error", "no answer")))
		return
	_lost_n = 0
	if d.get("window", {}).get("quitting", false):
		# Prim is quitting (the tray's Quit, `prim ctl session quit`): this window is part of it,
		# whoever started it, and must not bring a session back.
		_quitting = true
		get_tree().quit()
		return
	# A reply older than one already applied (two requests in flight) is dropped.
	if _cur_n != 0:
		if _cur_n < _applied_n:
			return
		_applied_n = _cur_n
	voice = d.get("voice", {})
	_voice_at = Time.get_ticks_msec()
	tray_live = d.get("tray_live", false)
	_follow_window(d.get("window", {}))
	_session_room = d.get("room", "none")
	attached = false
	if _session_room == "failed" and error == "":
		error = str(d.get("error", ""))
	_emit()


func _fail(msg: String) -> void:
	error = msg
	if phase == "pending":
		phase = "choose"
	_emit()


func _emit() -> void:
	changed.emit()


func _send_name() -> void:
	if _pending_name != "" and me != "" and lifecycle == "open":
		client.set_display_name(_pending_name)
		_pending_name = ""


## No answer from the session for a while: what it last said is not current. Say so (keeping a
## live microphone's mute available) instead of leaving live-looking toggles.
func _expire_voice(now_ms: int) -> void:
	if voice.is_empty() or voice.get("stale", false) or now_ms - _voice_at < VOICE_STALE_MS:
		return
	voice = voice.duplicate()
	voice["audio_open"] = false
	voice["audio_error"] = "the session is not answering"
	voice["stale"] = true
	_emit()


func _process(dt: float) -> void:
	_expire_voice(Time.get_ticks_msec())
	_t += dt
	if client == null:
		return
	# The session counts these reports as "the window is alive and this is its state".
	_report_t -= dt
	if _report_t <= 0.0 and session_ready:
		_report_t = 0.2 if hidden else 1.0
		_request("window_hidden" if hidden else "window_visible", "", [], _apply_session)
	_poll -= dt
	if _poll <= 0.0:
		_poll = POLL_S
		_refresh()
	_session_poll -= dt
	if _session_poll <= 0.0:
		_session_poll = SESSION_POLL_S
		if session_ready:
			_request("status", "", [], _apply_session)


func _s(v: Dictionary, key: String, fallback := ""):
	var x = v.get(key, null)
	return fallback if x == null else x


func _refresh() -> void:
	var v: Dictionary = client.room_view()
	me = _s(v, "me")
	lifecycle = _s(v, "lifecycle", "dead")
	room_name = _s(v, "room_name")
	var seen := {}
	var nm := {}
	for m in v.get("members", []):
		seen[m["key"]] = {"online": m.get("presence", "") == "online", "connected": true}
		var n: String = m.get("name", "")
		nm[m["key"]] = "" if n == m["key"].left(8) else n
	members = seen
	names = nm
	max_members_seen = maxi(max_members_seen, seen.size())
	var inv: String = _s(v, "invite")
	if inv != "":
		invite = inv
	var daemon_up: bool = v.get("attached", false)
	if v.get("removed", false):
		phase = "removed"
		error = "You were removed from the room."
	elif v.get("in_room", false) and daemon_up:
		phase = "in_room"
		_send_name()
	elif _s(v, "join", "none") == "refused":
		if error == "":
			error = _refusal_text(str(_s(v, "join_refused")))
		phase = "choose"
		if not _cancelling:
			_cancelling = true
			cancel_start() # stop the daemon so the person can try another invite
	elif daemon_up or _starting or _session_room == "starting":
		phase = "pending"
	elif not session_ready and _t < CONNECT_WAIT_S and phase == "connecting":
		pass
	else:
		phase = "choose"
		if _session_error != "" and error == "":
			error = _session_error
	var sig := JSON.stringify([phase, error, me, lifecycle, room_name, members, names, invite, voice])
	if sig != _last:
		_last = sig
		_emit()


func _refusal_text(why: String) -> String:
	match why:
		"invite_invalid", "not_member":
			return "Not admitted: that invite was already used, expired or revoked."
		"closed":
			return "That room is closed."
		"revoked":
			return "You were removed from that room."
		"wrong_room", "version", "unsupported":
			return "Could not join: that room runs an incompatible version."
	return "Not admitted (%s)." % why


func _on_member_event(key: String, what: String) -> void:
	if what == "removed":
		removed_members.append(key)
	_emit()


func _on_removed() -> void:
	phase = "removed"
	error = "You were removed from the room."
	_emit()
