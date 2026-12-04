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
## Wiring round 4 (the voice process is the authority; quiet is checked with no settling:
## zero frames from the instant the Mute is acknowledged):
##   deafen_after_cli_mute  live from the menu, `prim ctl session mic off`, then the menu
##              (not yet refreshed) presses Deafen: the mic stays muted (astra 7)
##   stale_refused  `prim ctl session mic on` then `off`, then the menu (still showing the
##              older state) presses Unmute: refused, the switch shows off again
##   session_down   live, the session is killed, Mute pressed while it is down: the menu
##              brings a session back and the Mute still lands (astra 3)
##   same voice     every case runs on one voice process and one stream incarnation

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
	# Round 4: the menu has voice's report (its versions) before the first press.
	await t._wait(func(): return int(session.voice.get("mic_ver", 0)) != 0, 10.0)
	await _control()
	await _double()
	await _reconnect()
	var pid0 := int(session.voice.get("pid", -1))
	var inc0 := int(rep.get("incarnation", 0))
	await _many(12, "many")
	await _many_on()
	await _deafen_after_cli_mute()
	await _stale_refused()
	await _session_down()
	var rep1: Dictionary = await _report()
	t._check("presses: mute and deafen never restarted voice (same pid, same incarnation)",
		int(session.voice.get("pid", -2)) == pid0 and int(rep1.get("incarnation", -1)) == inc0,
		{"pid0": pid0, "inc0": inc0, "voice": session.voice, "report": rep1})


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
	# Wait only for the acknowledgement (the menu no longer pending, voice reporting muted),
	# then no frame at all may follow: no settling allowance.
	var end := Time.get_ticks_msec() + int((settle + 3.0) * 1000.0)
	var v: Dictionary = await _report()
	while (_pending_shown() or _live(v)) and Time.get_ticks_msec() < end:
		await _frames(1)
		v = await _report()
	var s0: int = await _sent()
	var w: Dictionary = await _watch_from(2.0, s0)
	w.merge(extra)
	w["report_now"] = await _report()
	t._check("presses %s: last press Mute -> from its acknowledgement voice reports muted and sends no frame" % name,
		w["live_samples"] == 0 and w["frames"] == 0, w)
	t._check("presses %s: the menu shows the last press (off)" % name, not menu.mic_button.button_pressed,
		{"button": menu.mic_button.button_pressed, "voice": session.voice})


## From a frame count taken at the instant that matters: live reports and frames since.
func _watch_from(secs: float, s0: int) -> Dictionary:
	var live := 0
	var n := 0
	var most := 0
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while Time.get_ticks_msec() < end:
		if _live(await _report()):
			live += 1
		most = maxi(most, (await _sent()) - s0)
		n += 1
		await _wait_s(0.02)
	return {"live_samples": live, "samples": n, "frames": most}


func _prim(args: Array) -> Dictionary:
	var out := []
	var all := ["ctl", "--socket", OS.get_environment("PRIM_SOCKET")]
	all.append_array(args)
	var code := OS.execute(OS.get_environment("PRIM_BIN"), PackedStringArray(all), out, true)
	var d = JSON.parse_string(out[0] if out.size() > 0 else "")
	return {"code": code, "json": d if d is Dictionary else {}, "out": out}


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
	# Round 4: an Unmute made while the menu still showed an older version is refused, so a
	# burst ending on Unmute may end muted. Either way the switch shows voice's state, and
	# what voice reports is what goes on the wire.
	var w: Dictionary = await _watch(1.0)
	var v: Dictionary = await _report()
	w["report_now"] = v
	w["button"] = menu.mic_button.button_pressed
	var consistent: bool = not _pending_shown() and menu.mic_button.button_pressed == _live(v) \
		and ((_live(v) and w["frames"] >= 20) or (not _live(v) and w["frames"] == 0))
	t._check("presses many_on: after a burst ending on Unmute the switch shows voice's state, and the wire matches it", consistent, w)
	# Liveness: one more Unmute from what is on screen now opens the mic.
	if not _live(v):
		_press(true)
	v = await _report_until(func(x): return _live(x), 6.0)
	var w2: Dictionary = await _watch(1.0)
	t._check("presses many_on: an Unmute from the refreshed switch goes live and frames flow", _live(v) and w2["frames"] >= 20, {"report": v, "watch": w2})
	_press(false)
	await _quiet("many_on cleanup", 3.0)


func _go_live(name: String) -> bool:
	_press(true)
	var v: Dictionary = await _report_until(func(x): return _live(x), 6.0)
	return t._check("presses %s: live from the menu" % name, _live(v), v)


## astra 7: the CLI mutes; the menu, which has not refreshed, presses Deafen right after.
func _deafen_after_cli_mute() -> void:
	await _reset("deafen_after_cli_mute")
	if not await _go_live("deafen_after_cli_mute"):
		return
	await _wait_s(1.5) # the menu shows live
	# OS.execute blocks this frame: no reply or poll can reach the menu before the press.
	var r := _prim(["session", "mic", "off"])
	menu.deafen_button.button_pressed = true
	var s0: int = await _sent()
	var w: Dictionary = await _watch_from(2.0, s0)
	var v: Dictionary = await _report_until(func(x): return x.get("deaf", false), 5.0)
	w["cli"] = r
	w["report_now"] = v
	t._check("presses deafen_after_cli_mute: Deafen after a CLI mute keeps the mic muted, no frame (astra 7)",
		w["live_samples"] == 0 and w["frames"] == 0 and v.get("deaf", false) and not _live(v), w)
	menu.deafen_button.button_pressed = false
	await _report_until(func(x): return not x.get("deaf", true), 5.0)


## A press made from a state that is no longer current is refused, and the switch shows the
## current state again.
func _stale_refused() -> void:
	await _reset("stale_refused")
	var r1 := _prim(["session", "mic", "on"])
	var r2 := _prim(["session", "mic", "off"])
	_press(true) # the menu still shows off from before the CLI changes
	var s0: int = await _sent()
	var w: Dictionary = await _watch_from(2.0, s0)
	await _wait_s(0.5)
	w["cli"] = [r1["code"], r2["code"]]
	w["button"] = menu.mic_button.button_pressed
	w["pending"] = _pending_shown()
	w["voice"] = session.voice
	t._check("presses stale_refused: an Unmute from a stale view is refused, no frame",
		w["live_samples"] == 0 and w["frames"] == 0, w)
	t._check("presses stale_refused: the switch is refreshed to voice's state (off, not pending)",
		not menu.mic_button.button_pressed and not _pending_shown(), w)


## astra 3: Mute pressed while the session is down still lands on the running voice.
func _session_down() -> void:
	await _reset("session_down")
	if not await _go_live("session_down"):
		return
	await _wait_s(1.5)
	var st := _prim(["session", "status"])
	var spid := int(st["json"].get("pid", -1))
	if not t._check("presses session_down: know the session pid", spid > 0, st):
		return
	OS.execute("kill", ["-KILL", str(spid)])
	_press(false)
	var v: Dictionary = await _report_until(func(x): return x.get("reported", false) and not _live(x), 10.0)
	t._check("presses session_down: the Mute pressed while the session was down landed", not _live(v),
		{"report": v, "voice": session.voice})
	await _quiet("session_down", 3.0)
