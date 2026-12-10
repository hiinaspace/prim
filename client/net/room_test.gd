extends Node
## C1 oracle roles for tools/test-room-join.py, one Godot process per role, each with its
## own daemon, started and driven through the same buttons a person uses.
##   attach   (tools/test-room-attach.py) a room that `prim ui` already started: attach, keep
##            the name `prim ui` gave this member, mint an invite, see a joiner, rename
##   reattach1 / reattach2 (tools/test-session-survive.py) round A1's property: the first
##            hosts, names itself, unmutes and is then killed with SIGKILL by the driver; the
##            second starts later against the same session and must be the same member with
##            the same name and mute state, without voice restarting
##   host     hosts, names itself, mints invites, sees the guest, then revokes it
##   guest    pastes the host's invite, must be in the room and see the host's name
##   forged   a token with one character changed: must be refused
##   forgedsig a well-formed token (checksum fixed) whose ephemeral secret is random: the
##            invite's key cannot be signed for, so the room must refuse it
##   replay   the guest's already-used token: must be refused
##   expired  a 1.5 s invite used after it expired: must be refused
## Files in --test-dir carry the handshake (invite, host key, port) between roles.
## ROOM_TEST_FAULT: "no-revoke" (host never revokes), "valid-token" (the forged role gets
## the real token) -- the negative controls that must turn the report red.

var app
var session
var menu
var dir := ""
var role := ""
var checks: Array = []
var fault := OS.get_environment("ROOM_TEST_FAULT")
# Roles that started their own session and end it; attach/reattach leave it to the driver.
const ROLES_THAT_OWN_SESSION := ["host", "guest", "forged", "forgedsig", "replay", "expired"]


func run(main, r: String, d: String) -> void:
	app = main
	session = main.session
	menu = main.menu
	menu.set_open(true) # the Room page's controls exist while the menu is open
	role = r
	dir = d
	_go.call_deferred()


func _check(name: String, ok: bool, detail := {}) -> bool:
	checks.append({"name": name, "pass": ok, "detail": detail})
	print("room-test[%s]: %s %s %s" % [role, "PASS" if ok else "FAIL", name, JSON.stringify(detail)])
	return ok


func _wait(pred: Callable, secs: float) -> bool:
	var end := Time.get_ticks_msec() + int(secs * 1000.0)
	while not pred.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return pred.call()


## Screenshots for review, only when the driver gave a display (ROOM_TEST_SHOTS=dir).
func _shot(name: String) -> void:
	var d := OS.get_environment("ROOM_TEST_SHOTS")
	if d == "" or DisplayServer.get_name() == "headless":
		return
	await get_tree().create_timer(0.4).timeout
	await RenderingServer.frame_post_draw
	get_viewport().get_texture().get_image().save_png(d.path_join(name + ".png"))


func _file(name: String) -> String:
	return dir.path_join(name)


func _drop(name: String, v: Dictionary) -> void:
	var f := FileAccess.open(_file(name + ".tmp"), FileAccess.WRITE)
	f.store_string(JSON.stringify(v))
	f.close()
	DirAccess.rename_absolute(_file(name + ".tmp"), _file(name))


func _read(name: String, secs: float) -> Dictionary:
	if not await _wait(func(): return FileAccess.file_exists(_file(name)), secs):
		return {}
	await get_tree().create_timer(0.2).timeout
	var p = JSON.parse_string(FileAccess.get_file_as_string(_file(name)))
	return p if p is Dictionary else {}


func _go() -> void:
	match role:
		"attach": await _attach()
		"reattach1": await _reattach1()
		"reattach2": await _reattach2()
		"closer": await _closer()
		"hider": await _hider()
		"host": await _host()
		"guest": await _guest()
		"forged", "forgedsig", "replay", "expired": await _intruder()
	_finish()


func _set_name_and_wait(n: String) -> void:
	menu.name_edit.text = n
	menu.name_button.pressed.emit()
	await _wait(func(): return session.display_name() == n, 10.0)


func _attach() -> void:
	var ok: bool = await _wait(func(): return session.phase == "in_room" and session.me != "", 30.0)
	_check("attach: found the running room without hosting or joining", ok and session.starting_kind == "" and session.daemon_pid < 0,
		{"phase": session.phase, "hosted_or_joined_here": session.starting_kind})
	await _wait(func(): return session.display_name() != "", 10.0)
	var want := OS.get_environment("ROOM_TEST_EXPECT_NAME")
	_check("attach: shows the name prim ui gave this member (not overwritten by --name)",
		want != "" and session.display_name() == want, {"name": session.display_name(), "want": want})
	await _shot("06-attached-to-prim-ui-room")
	menu.invite_button.pressed.emit()
	await _wait(func(): return menu.invite_edit.text.begins_with("prim1"), 10.0)
	_drop("attach.json", {"key": session.me, "token": menu.invite_edit.text})
	var two: bool = await _wait(func(): return session.members.size() >= 2, 40.0)
	_check("attach: roster shows the joiner", two, {"members": session.members.size()})
	menu.name_edit.text = "Gody"
	menu.name_button.pressed.emit()
	await _wait(func(): return session.display_name() == "Gody", 10.0)
	_check("attach: rename writes member/<id>/profile", session.display_name() == "Gody")


func _reattach1() -> void:
	await _wait(func(): return session.phase == "choose", 20.0)
	menu.name_edit.text = "Survivor"
	menu.host_button.pressed.emit()
	var ok: bool = await _wait(func(): return session.phase == "in_room" and session.me != "", 40.0)
	_check("reattach1: founded a room", ok, {"phase": session.phase})
	await _set_name_and_wait("Survivor")
	await _wait(func(): return session.voice.get("running", false), 30.0)
	session.set_mic(true)
	var mic: bool = await _wait(func(): return session.voice.get("mic", false) and session.voice.get("running", false), 30.0)
	_check("reattach1: voice running with the mic on", mic, session.voice)
	menu.invite_button.pressed.emit()
	await _wait(func(): return menu.invite_edit.text.begins_with("prim1"), 10.0)
	_drop("reattach1.json", {"key": session.me, "token": menu.invite_edit.text, "name": session.display_name(),
		"voice": session.voice})
	# The driver kills this process with SIGKILL; nothing after this line runs.
	await get_tree().create_timer(600.0).timeout


func _reattach2() -> void:
	var ok: bool = await _wait(func(): return session.phase == "in_room" and session.me != "" and session.display_name() != "", 20.0)
	_check("reattach2: back in the room without choosing anything", ok, {"phase": session.phase})
	await _wait(func(): return not session.voice.is_empty(), 10.0)
	var want_me := OS.get_environment("ROOM_TEST_EXPECT_ME")
	var want_name := OS.get_environment("ROOM_TEST_EXPECT_NAME")
	if fault == "restart-on-attach":
		# What a client that re-applied its own state on startup would do.
		session.set_deafen(true)
		await get_tree().create_timer(1.0).timeout
		session.set_deafen(false)
		await get_tree().create_timer(3.0).timeout
	await get_tree().create_timer(2.0).timeout # let a session status poll land
	_check("reattach2: same member id", session.me == want_me and want_me != "", {"me": session.me, "want": want_me})
	_check("reattach2: same display name", session.display_name() == want_name and want_name != "", {"name": session.display_name()})
	_check("reattach2: mic still on", session.voice.get("mic", false) and session.voice.get("running", false), session.voice)
	_check("reattach2: talking to the running session", session.session_ready, {})
	_drop("reattach2.json", {"key": session.me, "name": session.display_name(), "voice": session.voice,
		"members": session.members.size()})


## Window-close request, as the X button sends it (tools/test-session-survive.py).
func _closer() -> void:
	await _wait(func(): return session.phase == "in_room" and not session.voice.is_empty(), 20.0)
	await get_tree().create_timer(1.5).timeout # a session status poll with tray_live
	_drop("closer.json", {"tray_live": session.tray_live})
	session.on_close_request()
	await get_tree().create_timer(30.0).timeout


## Round T1: with a tray live, the window's close ends this engine (the session and voice stay).
## The driver's Show then starts a new engine with this same role: it finds the room already up,
## says so, and then closes on command (`close-now` once, `close-twice` twice in the same frame).
func _hider() -> void:
	await _wait(func(): return session.phase == "choose" or session.phase == "in_room", 20.0)
	if session.phase == "in_room":
		await _wait(func(): return session.me != "", 20.0)
		await get_tree().create_timer(1.5).timeout
		_drop("shown.json", {"phase": session.phase, "me": session.me, "room": session.room_name, "tray_live": session.tray_live})
		await _wait_close_commands()
		return
	menu.name_edit.text = "Hider"
	menu.host_button.pressed.emit()
	await _wait(func(): return session.phase == "in_room" and session.me != "", 40.0)
	await _wait(func(): return session.voice.get("running", false), 30.0)
	session.set_mic(true)
	await _wait(func(): return session.voice.get("mic", false) and session.tray_live, 30.0)
	_drop("hider.json", {"tray_live": session.tray_live, "me": session.me, "room": session.room_name})
	await get_tree().create_timer(3.0).timeout # the driver reads this window's pid from the session first
	session.on_close_request()
	await get_tree().create_timer(30.0).timeout


func _wait_close_commands() -> void:
	var until := Time.get_ticks_msec() + 60000
	while Time.get_ticks_msec() < until and is_inside_tree():
		if FileAccess.file_exists(_file("close-twice")):
			DirAccess.remove_absolute(_file("close-twice"))
			session.on_close_request()
			session.on_close_request()
		elif FileAccess.file_exists(_file("close-now")):
			DirAccess.remove_absolute(_file("close-now"))
			session.on_close_request()
		await get_tree().create_timer(0.1).timeout


func _host() -> void:
	await _wait(func(): return session.phase == "choose", 10.0)
	_check("no baked secret: starts at the host/join screen", session.phase == "choose" and session.me == "")
	await _shot("01-host-start-screen")
	menu.name_edit.text = "Hosty"
	menu.host_button.pressed.emit()
	var ok: bool = await _wait(func(): return session.phase == "in_room" and session.me != "", 30.0)
	_check("host: founded a room through the daemon", ok, {"me": session.short(session.me), "lifecycle": session.lifecycle})
	await _set_name_and_wait("Hosty")
	_check("host: profile round-trips as member/<id>/profile", session.display_name() == "Hosty")
	menu.invite_button.pressed.emit()
	await _wait(func(): return menu.invite_edit.text.begins_with("prim1"), 10.0)
	var tok: String = menu.invite_edit.text
	await _shot("02-host-invite-shown")
	_check("host: invite minted and shown", tok.begins_with("prim1"), {"len": tok.length()})
	# A short-lived invite: the 'expired' role uses it after it has lapsed.
	var short_tok := ""
	session.make_invite(1500)
	await _wait(func(): return session.invite != tok and session.invite != "", 10.0)
	short_tok = session.invite
	_drop("host.json", {"key": session.me, "token": tok, "short_token": short_tok,
		"port": int(OS.get_environment("ROOM_TEST_PORT"))})
	var g: Dictionary = await _read("guest.json", 60.0)
	var gk: String = g.get("key", "")
	ok = gk != "" and await _wait(func(): return session.members.has(gk), 30.0)
	_check("host: roster shows the guest", ok)
	await _wait(func(): return session.names.get(gk, "") == "Guesty", 10.0)
	_check("host: sees the guest's name", session.names.get(gk, "") == "Guesty", {"name": session.names.get(gk, "")})
	await _shot("03-host-roster-with-guest")
	for r in ["forged", "forgedsig", "replay", "expired"]:
		var d: Dictionary = await _read(r + ".done", 90.0)
		_check("host: %s intruder finished" % r, not d.is_empty())
	_check("host: nobody else ever joined", session.max_members_seen == 2 and session.members.size() == 2,
		{"max_seen": session.max_members_seen, "now": session.members.size()})
	if fault != "no-revoke" and gk != "":
		session.revoke(gk)
		var gone: bool = await _wait(func(): return not session.members.has(gk) or session.removed_members.has(gk), 20.0)
		_check("host: revoked guest leaves the roster", gone, {"removed": session.removed_members.size()})
	_drop("host.done", {})
	await get_tree().create_timer(2.0).timeout


func _guest() -> void:
	var h: Dictionary = await _read("host.json", 60.0)
	if not _check("guest: got the host's invite file", not h.is_empty()):
		return
	session.extra_args.append_array(["--peer-addr", "%s=127.0.0.1:%d" % [h["key"], h["port"]]])
	if fault == "valid-token":
		await get_tree().create_timer(8.0).timeout # let the "forged" roles spend the real token first
	menu.name_edit.text = "Guesty"
	menu.token_edit.text = h["token"]
	await _shot("04-guest-join-screen")
	menu.join_button.pressed.emit()
	var ok: bool = await _wait(func(): return session.phase == "in_room" and session.members.size() >= 2, 40.0)
	_check("guest: joined by invite code", ok, {"phase": session.phase, "members": session.members.size(), "err": session.error})
	await _set_name_and_wait("Guesty")
	_check("guest: sees the host in the roster by name", session.names.get(h["key"], "") == "Hosty",
		{"name": session.names.get(h["key"], "")})
	_check("guest: is not the host", session.me != h["key"] and session.me != "")
	await _shot("05-guest-in-room")
	_drop("guest.json", {"key": session.me})
	var removed: bool = await _wait(func(): return session.phase == "removed", 90.0 if fault != "no-revoke" else 25.0)
	_check("guest: removed once the host revokes it", removed, {"phase": session.phase})
	_drop("guest.done", {})


func _intruder() -> void:
	var h: Dictionary = await _read("host.json", 60.0)
	if not _check("%s: got the host's invite file" % role, not h.is_empty()):
		_drop(role + ".done", {})
		return
	var tok: String = h["token"]
	match role:
		"forged":
			if fault != "valid-token":
				var i := tok.length() / 2
				tok = tok.left(i) + ("a" if tok[i] != "a" else "b") + tok.substr(i + 1)
		"forgedsig":
			var out := []
			var script := ProjectSettings.globalize_path("res://../tools/forge-token.py")
			var rc := OS.execute(script, [tok], out, false)
			var forged: String = str(out[0]).strip_edges().split("\n")[-1] if out.size() > 0 else ""
			if not _check("forgedsig: forged a well-formed token", rc == 0 and forged.begins_with("prim1") and forged != tok, {"rc": rc}):
				_drop(role + ".done", {})
				return
			if fault != "valid-token":
				tok = forged
		"replay":
			await _read("guest.json", 60.0) # only after the guest has spent it
			await get_tree().create_timer(1.0).timeout
		"expired":
			tok = h["short_token"]
			await get_tree().create_timer(4.0).timeout
	session.extra_args.append_array(["--peer-addr", "%s=127.0.0.1:%d" % [h["key"], h["port"]]])
	menu.token_edit.text = tok
	menu.join_button.pressed.emit()
	var got_in: bool = await _wait(func(): return session.phase == "in_room", 70.0)
	_check("%s: refused (never in the room)" % role, not got_in,
		{"phase": session.phase, "members": session.members.size(), "error": session.error})
	_check("%s: says why" % role, session.error != "", {"error": session.error})
	_drop(role + ".done", {"error": session.error})


func _finish() -> void:
	var failures := checks.filter(func(c): return not c["pass"]).size()
	var f := FileAccess.open(_file(role + ".report.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify({"role": role, "checks": checks, "failures": failures,
		"me": session.me, "phase": session.phase}, "  "))
	f.close()
	if role in ROLES_THAT_OWN_SESSION:
		session.quit_session(func(_d): get_tree().quit(1 if failures else 0))
	else:
		get_tree().quit(1 if failures else 0)
