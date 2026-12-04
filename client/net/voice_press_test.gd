extends RefCounted
## Wiring fix 3 oracle (Godot half), role "presses" of room_test.gd, run headless by
## tools/test-voice-press.py. Through the real path: the menu's own Microphone button
## (its `toggled` handler) -> RoomSession -> the native PrimClient -> `prim session` -> the
## voice client it started (tone mic, null sink: never real devices).
##
## The assertions read voice's OWN report (PrimClient.voice_status(): what the voice process
## reported to the daemon, never the session's belief) and the encoded frames voice puts on
## the wire (`rt.sent` from the daemon's status: VoiceOut packets accepted from the voice
## holder; a muted voice encodes nothing).
##
## Cases (each ends with "the last press was X, and voice does X"):
##   control    one press on, one press off: the oracle sees a live mic and a quiet one
##   double     Unmute then Mute one frame apart, before any reply
##   reconnect  the same while voice has lost its lease (process frozen past the lease TTL)
##   many       twelve alternating presses a few frames apart (on first), the last one Mute
##   many_on    nine alternating presses, the last one Unmute (voice must go live: liveness)
##   ui         right after presses the button shows the last press, marked pending until
##              voice reports it

const MUTED_FRAMES := 3 # a fade tail and an end marker may follow a mute

var t # room_test.gd node: _check, _wait, get_tree
var session
var menu
var client: PrimClient
var _replies := {}


func run(test) -> void:
	t = test
	session = test.session
	menu = test.menu
	client = session.client
	client.reply.connect(func(id, data): _replies[id] = data)
	await t._wait(func(): return session.phase == "choose", 20.0)
	menu.name_edit.text = "Presser"
	menu.host_button.pressed.emit()
	var ok: bool = await t._wait(func(): return session.phase == "in_room" and session.me != "", 40.0)
	t._check("presses: founded a room", ok, {"phase": session.phase})
	await t._wait(func(): return session.voice.get("running", false), 30.0)
	var rep: Dictionary = await _report_until(func(v): return v.get("voice_running", false) and v.get("reported", false), 20.0)
	if not t._check("presses: voice is running and reporting", rep.get("reported", false), rep):
		return
	await _wait_s(1.5) # let a session status poll land, so the menu knows voice runs
	await _control()
	await _double()
	await _reconnect()
	await _many(12, "many")
	await _many_on()


# ---- probes ------------------------------------------------------------------------

func _reply(id: int, secs := 5.0) -> Dictionary:
	if id < 0:
		return {}
	await t._wait(func(): return _replies.has(id), secs)
	var d = _replies.get(id, {})
	_replies.erase(id)
	return d


## Voice's own report: {voice_running, reported, muted, mic, deaf, incarnation, ...}.
func _report() -> Dictionary:
	var d: Dictionary = await _reply(client.voice_status())
	return d.get("voice", {})


func _sent() -> int:
	var d: Dictionary = await _reply(client.request_status())
	var rt = d.get("status", {}).get("rt", {})
	return int(rt.get("sent", 0)) if rt is Dictionary else 0


func _live(v: Dictionary) -> bool:
	return v.get("voice_running", false) and v.get("reported", false) and not v.get("muted", true)


func _report_until(pred: Callable, secs: float) -> Dictionary:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	var v: Dictionary = await _report()
	while not pred.call(v) and Time.get_ticks_msec() < end:
		await _wait_s(0.05)
		v = await _report()
	return v


## Sample for `secs`: how often voice reported a live mic and how many frames went out.
func _watch(secs: float) -> Dictionary:
	var s0: int = await _sent()
	var live := 0
	var n := 0
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while Time.get_ticks_msec() < end:
		if _live(await _report()):
			live += 1
		n += 1
		await _wait_s(0.05)
	var s1: int = await _sent()
	return {"live_samples": live, "samples": n, "frames": s1 - s0}


func _wait_s(s: float) -> void:
	await t.get_tree().create_timer(s).timeout


func _frames(k: int) -> void:
	for i in k:
		await t.get_tree().process_frame


## A press on the menu's Microphone switch, as a click does it (the `toggled` handler runs).
func _press(on: bool) -> void:
	menu.mic_button.button_pressed = on


func _quiet(name: String, settle: float, extra := {}) -> void:
	await _wait_s(settle)
	var w: Dictionary = await _watch(2.0)
	w.merge(extra)
	w["report_now"] = await _report()
	t._check("presses %s: last press Mute -> voice muted by its own report, no frames" % name,
		w["live_samples"] == 0 and w["frames"] <= MUTED_FRAMES, w)
	t._check("presses %s: the menu shows the last press (off)" % name, not menu.mic_button.button_pressed,
		{"button": menu.mic_button.button_pressed, "voice": session.voice})


## The menu marks a press "pending" until voice reports it (the design rule's UI half).
func _pending_shown() -> bool:
	return session.has_method("voice_pending") and session.voice_pending()


## Every case starts from the same place whatever the one before did: voice muted by its
## own report, and the menu knowing it (a status poll has landed).
func _reset(name: String) -> void:
	if menu.mic_button.button_pressed or _live(await _report()):
		_press(false)
	var v: Dictionary = await _report_until(func(x): return x.get("reported", false) and not _live(x), 10.0)
	await _wait_s(1.5)
	t._check("presses %s: starts muted" % name, not _live(v) and not menu.mic_button.button_pressed,
		{"report": v, "button": menu.mic_button.button_pressed})


# ---- cases --------------------------------------------------------------------------

func _control() -> void:
	_press(true)
	var v: Dictionary = await _report_until(func(x): return _live(x), 6.0)
	var w: Dictionary = await _watch(1.0)
	t._check("presses control: one Unmute -> voice live and frames flow", _live(v) and w["frames"] >= 20, {"report": v, "watch": w})
	_press(false)
	v = await _report_until(func(x): return not _live(x), 6.0)
	await _quiet("control", 0.5)


func _double() -> void:
	await _reset("double")
	_press(true)
	await _frames(1)
	_press(false)
	var shows_off: bool = not menu.mic_button.button_pressed
	var pending: bool = _pending_shown()
	t._check("presses ui: right after Unmute+Mute the switch shows off, marked pending", shows_off and pending,
		{"button": menu.mic_button.button_pressed, "pending": pending})
	await _quiet("double", 3.0)
	await _wait_s(1.2)
	t._check("presses ui: pending clears once voice reports the press", not _pending_shown() and session.has_method("voice_pending"),
		{"voice": session.voice})


func _reconnect() -> void:
	await _reset("reconnect")
	var pid := int(session.voice.get("pid", -1))
	if not t._check("presses reconnect: know the voice pid", pid > 0, session.voice):
		return
	OS.execute("kill", ["-STOP", str(pid)])
	# The lease (TTL 2 s) must really lapse, so the presses land while voice reconnects.
	var gone: Dictionary = await _report_until(func(x): return not x.get("voice_running", true), 8.0)
	t._check("presses reconnect: voice lost its lease", not gone.get("voice_running", true), gone)
	_press(true)
	await _wait_s(0.15)
	_press(false)
	await _wait_s(0.3)
	OS.execute("kill", ["-CONT", str(pid)])
	var back: Dictionary = await _report_until(func(x): return x.get("voice_running", false) and x.get("reported", false), 15.0)
	t._check("presses reconnect: voice is back (same process)", back.get("voice_running", false) and int(session.voice.get("pid", -1)) == pid,
		{"report": back, "voice": session.voice})
	await _quiet("reconnect", 3.0)


func _many(n: int, name: String) -> void:
	await _reset(name)
	var rng := RandomNumberGenerator.new()
	rng.seed = 7
	for i in n:
		_press(i % 2 == 0)
		await _frames(rng.randi_range(0, 3))
	await _quiet(name, 3.0, {"presses": n})


func _many_on() -> void:
	await _reset("many_on")
	for i in 9:
		_press(i % 2 == 0)
		await _frames(1 + i % 3)
	await _wait_s(3.0)
	var w: Dictionary = await _watch(1.0)
	w["report_now"] = await _report()
	t._check("presses many_on: last press Unmute -> voice live and frames flow", _live(w["report_now"]) and w["frames"] >= 20, w)
	_press(false)
	await _quiet("many_on cleanup", 3.0)
