extends Control
## The voice and audio panel: dumb Controls bound to prim-view's tree.
##
## Every decision (what is enabled, what is pending, which tab and page, what the meter shows,
## when a request is withdrawn) is made by `PrimMenu` in the native extension, which runs the
## same prim-view crate the mockup runs as WebAssembly. This script does three things only:
##   1. map each tree node (by role) to a Control, once per tree shape, and copy the node's
##      rectangle, text, enabled and value onto it every frame;
##   2. forward what a person does (press, set a value, pick an option) as an event, by node id;
##   3. carry out the intents the extension returns (session requests, volume changes) and
##      report the session's answers back.
## It owns no state of its own, so the same scene can sit in a SubViewport (VR) unchanged: it
## draws only inside its own rectangle and reads nothing from the window.
##
## The panel has one size, set from the tree, and every slot keeps its rectangle in every
## state, so nothing moves when the state changes.
##
## Headless: `dump()` writes the real Control tree as text in the format of prim-view's dump
## (id|role|enabled|value|text|x,y,w,h), `activate(id)` / `set_slider(id, v)` / `choose(id,
## option)` do what a click does, and `inject(reports_json)` shows one fixed state.

signal volume_changed(kind: String, id: String, percent: float)
## The tree switched between the Quick Menu and the Main Menu ("quick" or "main").
signal mode_changed(mode: String)

const SETTINGS_PATH := "user://prim-menu.json"  # where there is no profile directory to use


## The menu's own settings (volumes, the mute hint) live beside this profile's audio.json, so a
## named profile has its own; the Godot user dir is shared by every profile of one account.
static func default_settings_path() -> String:
	var p := OS.get_environment("PRIM_AUDIO_SETTINGS")
	if p != "":
		return p.get_base_dir().path_join("prim-menu.json")
	var base := OS.get_environment("XDG_CONFIG_HOME")
	if base == "" and OS.get_name() == "Windows":
		# Windows, as prim-sys config_home: %APPDATA%, then %LOCALAPPDATA%.
		base = OS.get_environment("APPDATA")
		if base == "":
			base = OS.get_environment("LOCALAPPDATA")
	if base == "" and OS.get_name() != "Windows" and OS.get_environment("HOME") != "":
		base = OS.get_environment("HOME").path_join(".config")
	return base.path_join("prim").path_join("prim-menu.json") if base != "" else SETTINGS_PATH


var settings_path := default_settings_path()  # (tests point it elsewhere)
const LEASE_S := 1.0
const TestHook := preload("res://avatar/test_hook.gd")

## A text field was pressed in the headset: its node id, its name (placeholder) and its text.
signal field_edit_requested(id: String, label: String, text: String)

var session # RoomSession, or null (headless: reports come from inject())
var video # RoomVideo or null; media volume is only wired when it can play
var menu # PrimMenu (native)
var _fit_stub := false # the one-time empty report that makes the Fit tab appear
var _avatars_stub := false # the same, for the Avatars tab
var fit # FitDebug (avatar/fit_debug.gd) or null: the Fit page is absent without it
var avatars # AvatarPicker (avatar/avatar_picker.gd) or null: the Avatars page is absent without it
var worlds # main.gd (worlds_report(), choose_world(id)) or null: the Worlds page is absent without it

## Everything the tree lays out is in logical units (the Main Menu is 830 x 580, the Quick Menu 600 x 328); the Controls are drawn `ui_scale`
## times bigger, so text stays sharp at any size (a Control's own `scale` would blur it). The dump
## reports logical units whatever the scale. Desktop: the window's height decides it
## (room_menu.gd); headset: the texture's size does (vr_menu.gd).
var ui_scale := 1.0
## The panel's size in logical units, from the tree.
var logical_size := Vector2.ZERO
## The Main Menu's size in logical units, in both modes: the desktop works its scale out from this, so the Quick
## Menu's tiles are drawn at the Main Menu's size per unit.
var ref_size := Vector2(830, 580)
## "main" or "quick", from the tree.
var mode := ""
var _pages := 1 # how many pages the tab has: the pager is drawn only when there is more than one
## One press of "Invite a friend": a new invite is asked for, and copied the moment the session has it.
var _invite_wait := 0.0
## In the headset the fields are read-only Controls: pressing one asks the headset menu for its
## keyboard (`field_edit_requested`), and the text it commits comes back through `commit_field`.
var vr_mode := false
const BODY_FONT := 13 # logical font sizes: labels, notices; and everything else
const CONTROL_FONT := 16
const TILE_FONT := 24 # the Quick Menu's tiles
const MIC_FONT := 20 # the microphone button in the tab bar
const TITLE_FONT := 20 # a page's title over its rows

var _controls := {} # node id -> Control
var _roles := {} # node id -> role
var _shape := ""
var _tick := 0.0
var _lease := 0.0
var _monitor_sent := false
var _sock := ""
# This panel's own requester id: two clients (or two panels) never share a meter lease.
var _who := ""
# The mute hint (ui/mute_hud.gd), owned here and placed by whoever shows it (room_menu puts it on
# screen with the menu closed). It holds its own capture lease, apart from the meter's.
var hud := preload("res://ui/mute_hud.gd").new()
var _hud_sent := false
var _hud_lease := 0.0


func setup(s, v = null, sock := "", first_tab := "") -> void:
	_who = "menu-%d-%d" % [OS.get_process_id(), get_instance_id()]
	session = s
	video = v
	_sock = sock
	if menu == null:
		menu = ClassDB.instantiate("PrimMenu")
	menu.set_socket(_sock if _sock != "" else (s.socket if s != null and "socket" in s else ""))
	menu.load_settings(_read_settings())
	_apply_volumes_to_host()
	if first_tab != "":
		menu.set_ui(JSON.stringify({"tab": first_tab}))
	_sync()
	_apply()


func _init() -> void:
	name = "VoicePanel"
	clip_contents = true
	mouse_filter = Control.MOUSE_FILTER_STOP
	_set_theme()
	if menu == null and ClassDB.class_exists("PrimMenu"):
		menu = ClassDB.instantiate("PrimMenu")


## Draw everything `k` times its logical size.
func set_ui_scale(k: float) -> void:
	k = maxf(k, 0.05) # (a floor only so a zero-size window cannot make a zero scale)
	if is_equal_approx(k, ui_scale):
		return
	ui_scale = k
	_set_theme()
	for id in _controls:
		if _roles.get(id, "") in ["label", "notice"]:
			_controls[id].add_theme_font_size_override("font_size", roundi(BODY_FONT * k))
	if menu != null and not _controls.is_empty():
		_apply()


func _set_theme() -> void:
	var th := Theme.new()
	th.default_font_size = roundi(CONTROL_FONT * ui_scale)
	theme = th


## A logical length in the panel's pixels.
func _k(v: float) -> float:
	return v * ui_scale


# ---- the frame loop ---------------------------------------------------------------------

func _process(dt: float) -> void:
	if menu == null:
		return
	menu.set_open(is_visible_in_tree())
	_avatars_page()
	if session != null:
		_sync()
	_tick -= dt
	if _tick <= 0.0:
		_tick = 0.1
		_do(menu.tick())
	if session != null:
		_lease -= dt
		var want: bool = menu.monitor()
		if want != _monitor_sent or _lease <= 0.0:
			_lease = LEASE_S
			_leases(want)
	if _invite_wait > 0.0:
		_invite_wait -= dt
		if session != null and str(session.invite) != "":
			_invite_wait = 0.0
			DisplayServer.clipboard_set(str(session.invite))
			menu.note("Invite copied. Send it to your friend.")
		elif _invite_wait <= 0.0:
			menu.note("Could not make an invite. Try again.")
	if session != null:
		_hud_lease -= dt
		var hw: bool = menu.hud_monitor()
		if hw != _hud_sent or _hud_lease <= 0.0:
			_hud_lease = LEASE_S
			_hud_leases(hw)
	if is_visible_in_tree():
		_apply()
	else:
		_apply_hud()


## The Avatars page's preview exists only while that page is the one showing; this runs hidden too, so a closed menu frees it.
func _avatars_page() -> void:
	if avatars == null:
		return
	var tab = _controls.get("tab.avatars")
	avatars.page_open(is_visible_in_tree() and tab is Button and tab.button_pressed)


func _apply_hud() -> void:
	var h = JSON.parse_string(menu.hud_json())
	if typeof(h) == TYPE_DICTIONARY:
		hud.apply(h)


## The hint's lease: while muted with devices open the capture stream stays open (nothing is
## sent), under a requester id of its own so the meter's release never ends it.
func _hud_leases(want: bool) -> void:
	if want:
		session.call_session("monitor_on", _who + "-hud", [], _take_status)
	elif _hud_sent:
		session.call_session("monitor_off", _who + "-hud", [], _take_status)
	_hud_sent = want


func _sync() -> void:
	if session == null:
		return
	var v: Dictionary = session.voice
	var people := []
	for k in session.members.keys():
		if k == session.me:
			continue
		var nm: String = session.names.get(k, "")
		people.append({"id": k, "name": nm if nm != "" else session.short(k), "speaking": false})
	var unwired := []
	if video == null or not video.available:
		unwired.append("media_volume")
	var age: int = session.voice_age_ms() if session.has_method("voice_age_ms") else 0
	menu.sync("" if v.is_empty() else JSON.stringify(v), age, JSON.stringify(people), JSON.stringify(unwired))
	if fit != null and menu.has_method("sync_fit") and is_visible_in_tree():
		# Fit's numbers are sampled and sent only while its own tab is the one shown; the tab itself needs only a stub to appear.
		var tab = _controls.get("tab.fit")
		if tab is Button and tab.button_pressed:
			menu.sync_fit(JSON.stringify(fit.info()))
			_fit_stub = false
		elif not _fit_stub:
			menu.sync_fit("{}")
			_fit_stub = true
	if avatars != null and menu.has_method("sync_avatars") and is_visible_in_tree():
		# The list is serialised and sent only while the Avatars tab is the one shown; the tab itself needs only a stub.
		var atab = _controls.get("tab.avatars")
		if atab is Button and atab.button_pressed:
			menu.sync_avatars(JSON.stringify(avatars.avatars_report()))
			_avatars_stub = false
		elif not _avatars_stub:
			menu.sync_avatars("{}")
			_avatars_stub = true
	if worlds != null and menu.has_method("sync_worlds"):
		menu.sync_worlds(JSON.stringify(worlds.worlds_report()))
	if session.get("phase") != null:
		menu.sync_room(JSON.stringify(_room_report()), "" if video == null or not video.available else JSON.stringify({"status": video.status_text, "spatial": video.is_spatial()}))


## What the room session says, in the shape prim-view's `RoomInfo` reads.
func _room_report() -> Dictionary:
	var s = session
	var members := []
	var keys: Array = s.members.keys()
	keys.sort_custom(func(a, b): return (a == s.me) and (b != s.me))
	for k in keys:
		members.append({"id": s.short(k), "name": s.names.get(k, ""), "me": k == s.me, "online": bool(s.members[k].get("online", false)),
			"presence": str(s.members[k].get("presence", ""))})
	return {"phase": str(s.phase), "joining": str(s.starting_kind) == "join", "implicit": bool(s.solo), "lifecycle": str(s.lifecycle),
		"attached": bool(s.attached), "error": str(s.error), "name": s.display_name(),
		"my_id": s.short(s.me) if s.me != "" else "", "invite": str(s.invite), "members": members}


## One lease per requester (this panel's `_who`): the meter's, renewed about once a second while the meter
## is showing, released the moment it is not; and the test's, renewed while a test runs.
func _leases(want: bool) -> void:
	if want:
		session.call_session("monitor_on", _who, [], _take_status)
	elif _monitor_sent:
		session.call_session("monitor_off", _who, [], _take_status)
	_monitor_sent = want
	if menu.test_running():
		session.call_session("test_renew", "", [], _take_status)


## Freed or quitting: give the lease up now, not three seconds from now. A request sent from
## here would die with the process, so this one waits until the session has heard it.
func _exit_tree() -> void:
	if _monitor_sent and menu != null and session != null:
		menu.release_monitor(_who)
		_monitor_sent = false
	if _hud_sent and menu != null and session != null:
		menu.release_monitor(_who + "-hud")
		_hud_sent = false


func _take_status(d: Dictionary) -> void:
	if d.get("ok", false):
		session._apply_session(d)


# ---- intents ----------------------------------------------------------------------------

func _do(intents_json: String) -> void:
	var list = JSON.parse_string(intents_json) if intents_json != "" else []
	if typeof(list) == TYPE_ARRAY:
		for i in list:
			_exec(i)
	if is_visible_in_tree() or session == null:
		_apply()


func _exec(i: Dictionary) -> void:
	match str(i.get("t", "")):
		"set_mic":
			_toggle_call("mic", int(i["seq"]), "mic_on" if i["on"] else "mic_off")
		"set_deaf":
			_toggle_call("deaf", int(i["seq"]), "deafen_on" if i["on"] else "deafen_off")
		"mic_test":
			var op := "test_cancel" if str(i.get("action", "")) == "cancel" else "test_start"
			if session != null:
				session.call_session(op, "", [], func(d):
					if d.get("ok", false):
						session._apply_session(d)
					else:
						if op == "test_start":
							menu.test_refused()  # someone else's test is running: not ours to renew
						menu.note("Test not started: %s" % str(d.get("error", "the session did not answer"))))
		"room_set_name":
			session.set_display_name(str(i["name"]))
		"room_host":
			if str(i["name"]) != "":
				session.set_display_name(str(i["name"]))
			session.host_room()
		"room_join":
			if str(i["name"]) != "":
				session.set_display_name(str(i["name"]))
			session.join_room(str(i["token"]))
		"room_cancel":
			session.cancel_start()
		"room_invite":
			session.make_invite()
		"room_invite_copy":
			# One press: a fresh invite (the session clears the old one first), on the clipboard as soon as it exists.
			if session != null:
				session.make_invite()
				_invite_wait = 8.0
				menu.note("Making an invite...")
		"room_paste_join":
			# One press: join the room whose invite is on the clipboard; with none there, the Room page's join row says
			# what to do.
			var clip := DisplayServer.clipboard_get().strip_edges() if DisplayServer.has_feature(DisplayServer.FEATURE_CLIPBOARD) else ""
			if clip.begins_with("prim1") and session != null:
				_clear_stale_room_error("room.token")
				_do(menu.event(JSON.stringify({"t": "set_text", "id": "room.token", "text": clip})))
				session.join_room(clip)
			else:
				_do(menu.activate("menu.join"))
		"set_debug_text":
			_save_settings()
			if worlds != null and worlds.has_method("set_debug_text"):
				worlds.set_debug_text(bool(i["on"]))
		"room_copy_invite":
			DisplayServer.clipboard_set(str(i["text"]))
			menu.note("Invite copied.")
		"room_paste":
			_clear_stale_room_error("room.token")
			_do(menu.event(JSON.stringify({"t": "set_text", "id": "room.token", "text": DisplayServer.clipboard_get().strip_edges()})))
		"room_leave":
			session.leave_room()
		"room_quit":
			session.leave_and_quit()
		"watch_load":
			video.load_source(str(i["source"]))
		"watch_seek":
			video.seek_by(float(i["secs"]))
		"watch_toggle":
			video.toggle()
		"watch_spatial":
			video.set_spatial(bool(i["on"]))
		"fit_mirror":
			if fit != null:
				fit.set_mirror(bool(i["on"]))
		"fit_overlay":
			if fit != null:
				fit.set_overlay(bool(i["on"]))
		"fit_source":
			if fit != null:
				fit.set_source(str(i["source"]))
		"fit_edit_side":
			if fit != null:
				fit.set_edit_side(str(i["side"]))
		"fit_link":
			if fit != null:
				fit.set_link(bool(i["on"]))
		"fit_roll":
			if fit != null:
				var deg = i.get("deg") # null (a non-finite number serialised) or anything not a number is ignored
				if deg is float or deg is int:
					fit.set_roll(float(deg))
		"fit_nudge":
			if fit != null:
				var cm = i.get("cm")
				if cm is float or cm is int:
					fit.set_nudge(str(i.get("axis", "")), float(cm))
		"fit_reset":
			if fit != null:
				fit.reset_offsets()
		"fit_height":
			if fit != null:
				var cm = i.get("cm")
				if cm is float or cm is int:
					fit.set_height_cm(float(cm))
		"fit_measure":
			if fit != null:
				fit.measure_now()
		"fit_arm_fit":
			if fit != null:
				fit.set_arm_fit(bool(i["on"]))
		"fit_probe":
			if fit != null:
				fit.set_probe_next(bool(i["on"]))
		"fit_hand_view":
			if fit != null:
				fit.set_hand_view(bool(i["on"]))
		"avatar_select":
			if avatars != null:
				avatars.select_avatar(str(i["id"]))
		"avatar_wear":
			if avatars != null:
				avatars.wear_avatar(str(i["id"]))
		"avatars_open_folder":
			if avatars != null:
				avatars.open_folder()
		"worlds_open_folder":
			if worlds != null and worlds.has_method("open_worlds_folder"):
				worlds.open_worlds_folder()
		"world_choose":
			if worlds != null:
				worlds.choose_world(str(i["id"]))
		"set_media_volume":
			volume_changed.emit("media", "", float(i["percent"]))
			_apply_volumes_to_host()
			_save_settings()
		"set_mute_hint":
			_save_settings()  # the hint's own lease follows the setting (the tree's `hud.monitor`)
		"set_voice_volume":
			volume_changed.emit("voice", "", float(i["percent"]))
			_gain_call("voice_gain", "", int(i["cdb"]))
			_save_settings()
		"set_person_volume":
			volume_changed.emit("person", str(i["id"]), float(i["percent"]))
			_gain_call("person_gain", str(i["id"]), int(i["cdb"]))
			_save_settings()
		"set_input":
			_device_call("input", int(i["seq"]), "voice_input", str(i["id"]))
		"set_output":
			_device_call("output", int(i["seq"]), "voice_output", str(i["id"]))
		_:
			menu.note("That is not available in this version yet.")


## A device switch: the answer comes when voice has reopened the stream (or put the old one
## back), so the panel's pending mark ends with the real outcome.
func _device_call(control: String, seq: int, op: String, id: String) -> void:
	if session == null:
		return
	session.call_session(op, id, [], func(d):
		var ok: bool = d.get("ok", false)
		if ok:
			session._apply_session(d)
		_sync()
		_do(menu.reply(control, seq, ok, "" if ok else str(d.get("error", "the session did not answer")))))


## A volume change. A slider drag makes many; one is in flight per control and the latest
## waits behind it, so voice and its file are not written to for every step.
var _gain_inflight := {}
var _gain_latest := {}


func _gain_call(op: String, arg: String, cdb: int) -> void:
	if session == null:
		return
	var k := op + ":" + arg
	if _gain_inflight.get(k, false):
		_gain_latest[k] = [op, arg, cdb]
		return
	_gain_inflight[k] = true
	session.call_session(op, arg, [str(cdb)], func(d):
		_gain_inflight.erase(k)
		if d.get("ok", false):
			session._apply_session(d)
		else:
			menu.note("Volume not changed: %s" % str(d.get("error", "the session did not answer")))
		if _gain_latest.has(k):
			var n: Array = _gain_latest[k]
			_gain_latest.erase(k)
			_gain_call(n[0], n[1], n[2]))


func _toggle_call(control: String, seq: int, op: String) -> void:
	if session == null:
		return
	session.call_session(op, "", [], func(d):
		var ok: bool = d.get("ok", false)
		if ok:
			session._apply_session(d)
		_sync()
		_do(menu.reply(control, seq, ok, "" if ok else str(d.get("error", "the session did not answer")))))


func _apply_volumes_to_host() -> void:
	if video != null and video.available and video.has_method("set_media_volume"):
		var s = JSON.parse_string(menu.settings_json())
		if typeof(s) == TYPE_DICTIONARY:
			video.set_media_volume(float(s.get("media", 100.0)))


func _read_settings() -> String:
	if not FileAccess.file_exists(settings_path):
		return ""
	return FileAccess.get_file_as_string(settings_path)


func _save_settings() -> void:
	if not settings_path.begins_with("user://"):
		DirAccess.make_dir_recursive_absolute(settings_path.get_base_dir())
	var f := FileAccess.open(settings_path, FileAccess.WRITE)
	if f != null:
		f.store_string(menu.settings_json())
		f.close()


# ---- the tree -> Controls ---------------------------------------------------------------

func _apply() -> void:
	var t = JSON.parse_string(menu.tree_json())
	if typeof(t) != TYPE_DICTIONARY:
		return
	var shape := _shape_of(t["root"])
	if shape != _shape:
		_rebuild(t)
		_shape = shape
	logical_size = Vector2(int(t["width"]), int(t["height"]))
	if t.has("ref_height"):
		ref_size = Vector2(int(t["ref_width"]), int(t["ref_height"]))
	_pages = int(t.get("pages", 1))
	var m := str(t.get("mode", "main"))
	if m != mode:
		mode = m
		mode_changed.emit(m)
	var sz := logical_size * ui_scale
	if size != sz:
		custom_minimum_size = sz
		size = sz
	_update(t["root"])
	hud.apply(t["hud"])


func _shape_of(n: Dictionary) -> String:
	var parts := PackedStringArray()
	_collect_shape(n, parts)
	return ",".join(parts)


func _collect_shape(n: Dictionary, parts: PackedStringArray) -> void:
	var extra := ""
	if n["role"] == "select":
		var ids := []
		for o in n["options"]:
			ids.append(o["id"])
		extra = ":" + "/".join(PackedStringArray(ids))
	parts.append("%s=%s%s" % [n["id"], n["role"], extra])
	for k in n["children"]:
		_collect_shape(k, parts)


func _rebuild(t: Dictionary) -> void:
	for c in get_children():
		c.queue_free()
		remove_child(c)
	_controls.clear()
	_roles.clear()
	var back := Panel.new()
	back.name = "Back"
	back.mouse_filter = Control.MOUSE_FILTER_IGNORE
	back.set_anchors_preset(Control.PRESET_FULL_RECT)
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.12, 0.13, 0.16, float(t.get("background", 1.0)))
	sb.border_color = Color(0.35, 0.38, 0.45, 1.0)
	sb.set_border_width_all(2)
	sb.set_corner_radius_all(6)
	back.add_theme_stylebox_override("panel", sb)
	add_child(back)
	_make_all(t["root"])


func _make_all(n: Dictionary) -> void:
	var c: Control = _make(n)
	c.set_meta("id", n["id"])
	c.set_meta("role", n["role"])
	c.name = str(n["id"]).replace(".", "_")
	add_child(c)
	_controls[n["id"]] = c
	_roles[n["id"]] = n["role"]
	for k in n["children"]:
		_make_all(k)


func _make(n: Dictionary) -> Control:
	var id: String = n["id"]
	match str(n["role"]):
		"label", "notice":
			var l := Label.new()
			l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
			l.clip_text = true
			l.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
			l.add_theme_font_size_override("font_size", roundi(BODY_FONT * ui_scale))
			l.mouse_filter = Control.MOUSE_FILTER_IGNORE
			l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER if n["role"] == "label" else VERTICAL_ALIGNMENT_TOP
			return l
		"button", "toggle", "tab":
			var b := Button.new()
			b.toggle_mode = n["role"] != "button"
			b.clip_text = true
			b.pressed.connect(func():
				_flush_fields()
				_do(menu.activate(id)))
			b.gui_input.connect(func(e): _disabled_press(e, b, id))
			if n["role"] == "tab":
				_tab_style(b)
			if n["role"] == "toggle":
				# a request is outstanding: a bar along the bottom edge, shown until it is answered
				var pend := ColorRect.new()
				pend.name = "Pending"
				pend.color = Color(1.0, 0.85, 0.3)
				pend.mouse_filter = Control.MOUSE_FILTER_IGNORE
				pend.visible = false
				b.add_child(pend)
			if n["role"] == "button":
				var pr := ProgressBar.new()
				pr.name = "Progress"
				pr.show_percentage = false
				pr.min_value = 0.0
				pr.max_value = 1.0
				pr.step = 0.0
				pr.mouse_filter = Control.MOUSE_FILTER_IGNORE
				pr.visible = false
				b.add_child(pr)
			return b
		"slider":
			var c := Control.new()
			var txt := Label.new()
			txt.name = "Text"
			txt.clip_text = true
			txt.mouse_filter = Control.MOUSE_FILTER_IGNORE
			c.add_child(txt)
			var dec := Button.new()
			dec.name = "Dec"
			dec.text = "-"
			dec.pressed.connect(func(): _nudge(id, -1))
			dec.gui_input.connect(func(e): _disabled_press(e, dec, id))
			c.add_child(dec)
			var bar := ProgressBar.new()
			bar.name = "Bar"
			bar.show_percentage = false
			bar.step = 0.0
			bar.gui_input.connect(func(e): _bar_input(e, id))
			c.add_child(bar)
			var inc := Button.new()
			inc.name = "Inc"
			inc.text = "+"
			inc.pressed.connect(func(): _nudge(id, 1))
			inc.gui_input.connect(func(e): _disabled_press(e, inc, id))
			c.add_child(inc)
			return c
		"meter":
			var c := Control.new()
			c.mouse_filter = Control.MOUSE_FILTER_IGNORE
			var txt := Label.new()
			txt.name = "Text"
			txt.clip_text = true
			txt.mouse_filter = Control.MOUSE_FILTER_IGNORE
			c.add_child(txt)
			var bar := ProgressBar.new()
			bar.name = "Bar"
			bar.show_percentage = false
			bar.step = 0.0
			bar.mouse_filter = Control.MOUSE_FILTER_IGNORE
			c.add_child(bar)
			var peak := ColorRect.new()
			peak.name = "Peak"
			peak.color = Color(1.0, 0.85, 0.3)
			peak.mouse_filter = Control.MOUSE_FILTER_IGNORE
			c.add_child(peak)
			return c
		"field":
			var le := LineEdit.new()
			le.clip_contents = true
			le.text_changed.connect(func(t): _field_changed(id, t))
			# In the headset a field asks for the keyboard on a completed click: the press arms it,
			# the release on the field fires it (a click taken off the field does nothing).
			var armed := [false]
			le.gui_input.connect(func(e):
				if vr_mode and e is InputEventMouseButton and e.button_index == MOUSE_BUTTON_LEFT:
					if e.pressed:
						armed[0] = true
					elif armed[0]:
						armed[0] = false
						if Rect2(Vector2.ZERO, le.size).has_point(e.position):
							if le.get_meta("tree_editable", false):
								field_edit_requested.emit(id, le.placeholder_text, le.text)
							else:
								menu.note("That field is read-only."))
			return le
		"select":
			var c := Control.new()
			var txt := Label.new()
			txt.name = "Text"
			txt.clip_text = true
			txt.mouse_filter = Control.MOUSE_FILTER_IGNORE
			c.add_child(txt)
			var prev := Button.new()
			prev.name = "Prev"
			prev.text = "<"
			prev.pressed.connect(func(): _step_option(id, -1))
			prev.gui_input.connect(func(e): _disabled_press(e, prev, id))
			c.add_child(prev)
			var nxt := Button.new()
			nxt.name = "Next"
			nxt.text = ">"
			nxt.pressed.connect(func(): _step_option(id, 1))
			nxt.gui_input.connect(func(e): _disabled_press(e, nxt, id))
			c.add_child(nxt)
			return c
	var g := Control.new() # group
	g.mouse_filter = Control.MOUSE_FILTER_IGNORE
	return g


func _update(n: Dictionary) -> void:
	var c: Control = _controls.get(n["id"])
	if c != null:
		var r: Dictionary = n["rect"]
		c.position = Vector2(int(r["x"]), int(r["y"])) * ui_scale
		c.size = Vector2(int(r["w"]), int(r["h"])) * ui_scale
		var on: bool = n["enabled"]
		if str(n["id"]).begins_with("pager."):
			c.visible = _pages > 1 # a one-page tab has no pager: nothing to explain
		var tip: String = "" if on else str(n.get("disabled_reason", ""))
		c.tooltip_text = tip
		match str(n["role"]):
			"label", "notice":
				c.text = str(n["text"])
				if n["id"] == "page.title":
					c.add_theme_font_size_override("font_size", roundi(TITLE_FONT * ui_scale))
				elif str(n["id"]).begins_with("person.") and str(n["id"]).ends_with(".name"):
					# a person's name heads their row: as big as the row's controls
					c.add_theme_font_size_override("font_size", roundi(CONTROL_FONT * ui_scale))
					c.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
				# However long the text, it keeps to its slot: whole lines that fit, then an
				# ellipsis; the full text is on the tooltip.
				c.max_lines_visible = maxi(1, int(c.size.y / maxf(float(c.get_line_height()), 1.0)))
				if tip == "":
					c.tooltip_text = c.text
				c.add_theme_color_override("font_color", _tone(str(n["tone"])))
			"button":
				c.text = str(n["label"])
				c.disabled = not on
				if str(n["id"]).begins_with("quick."):
					c.add_theme_font_size_override("font_size", roundi(TILE_FONT * ui_scale))
					c.add_theme_color_override("font_color", _tone(str(n["tone"])))
					c.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
				var pr: ProgressBar = c.get_node("Progress")
				pr.visible = n["secondary"] != null
				pr.position = Vector2(_k(4), c.size.y - _k(8))
				pr.size = Vector2(c.size.x - _k(8), _k(5))
				pr.value = float(n["secondary"]) if n["secondary"] != null else 0.0
			"toggle":
				c.text = "%s: %s" % [n["label"], n["text"]]
				if n["id"] == "voice.mic":
					# the microphone button (tab bar, quick tile): big, its state on a line of its own
					c.text = "%s\n%s" % [n["label"], n["text"]]
					c.add_theme_font_size_override("font_size", roundi((TILE_FONT if mode == "quick" else MIC_FONT) * ui_scale))
				c.disabled = not on
				var pend: ColorRect = c.get_node("Pending")
				pend.visible = bool(n["pending"])
				pend.position = Vector2(_k(4), c.size.y - _k(5))
				pend.size = Vector2(c.size.x - _k(8), _k(3))
				c.set_meta("unknown", n["value"]["t"] == "unknown")
				c.set_pressed_no_signal(n["value"]["t"] == "bool" and n["value"]["v"] == true)
				c.add_theme_color_override("font_color", _tone(str(n["tone"])))
				if n["id"] == "voice.mic":
					_mic_style(c, n)
			"tab":
				c.text = str(n["label"])
				c.disabled = not on
				c.set_pressed_no_signal(n["value"]["t"] == "bool" and n["value"]["v"] == true)
			"field":
				c.placeholder_text = str(n["label"])
				c.set_meta("tree_editable", "set_text" in n["actions"])
				c.editable = "set_text" in n["actions"] and not vr_mode
				c.focus_mode = Control.FOCUS_NONE if vr_mode else Control.FOCUS_ALL
				var want: String = str(n["value"]["v"]) if n["value"]["t"] == "text" else ""
				if c.text != want and not c.has_focus():
					c.text = want
				c.set_meta("editable", c.get_meta("tree_editable"))
			"slider":
				_update_slider(c, n, on)
			"meter":
				_update_meter(c, n)
			"select":
				_update_select(c, n, on)
	for k in n["children"]:
		_update(k)


## A tab (the bar down the left, the Settings sections): the selected one is lit, the others are plain.
func _tab_style(b: Button) -> void:
	var cols := {"normal": Color(0.18, 0.19, 0.23), "hover": Color(0.24, 0.26, 0.31), "pressed": Color(0.27, 0.36, 0.55),
		"hover_pressed": Color(0.31, 0.40, 0.60), "disabled": Color(0.15, 0.15, 0.17)}
	for st in cols:
		var sb := StyleBoxFlat.new()
		sb.bg_color = cols[st]
		sb.set_corner_radius_all(4)
		sb.content_margin_left = 10
		b.add_theme_stylebox_override(st, sb)
	b.add_theme_color_override("font_pressed_color", Color(1, 1, 1))
	b.add_theme_color_override("font_hover_pressed_color", Color(1, 1, 1))


## The microphone button is coloured by its state, so it reads at a glance: green live, red muted, grey unknown.
func _mic_style(c: Button, n: Dictionary) -> void:
	var v: Dictionary = n["value"]
	var col := Color(0.30, 0.31, 0.34)
	if v["t"] == "bool":
		col = Color(0.13, 0.42, 0.24) if v["v"] else Color(0.50, 0.16, 0.16)
	for fc in ["font_color", "font_pressed_color", "font_hover_color", "font_hover_pressed_color", "font_disabled_color"]:
		c.add_theme_color_override(fc, Color(1, 1, 1) if fc != "font_disabled_color" else Color(1, 1, 1, 0.6))
	var key := "%s" % col
	if c.get_meta("mic_col", "") == key and c.get_meta("mic_k", 0.0) == ui_scale:
		return
	c.set_meta("mic_col", key)
	c.set_meta("mic_k", ui_scale)
	for st in ["normal", "hover", "pressed", "hover_pressed", "disabled", "focus"]:
		var sb := StyleBoxFlat.new()
		sb.bg_color = col.lightened(0.12) if st.begins_with("hover") else col
		if st == "disabled":
			sb.bg_color = col.darkened(0.25)
		sb.set_corner_radius_all(roundi(_k(6)))
		if st == "focus":
			sb.draw_center = false
		c.add_theme_stylebox_override(st, sb)


func _tone(tone: String) -> Color:
	match tone:
		"warn":
			return Color(1.0, 0.75, 0.4)
		"error":
			return Color(1.0, 0.5, 0.45)
		"live":
			return Color(0.55, 1.0, 0.65)
		"info":
			return Color(0.75, 0.85, 1.0)
	return Color(1, 1, 1)


func _update_slider(c: Control, n: Dictionary, on: bool) -> void:
	var w := c.size.x
	var h := c.size.y
	var txt: Label = c.get_node("Text")
	txt.text = "%s %s" % [n["label"], n["text"]]
	var dec: Button = c.get_node("Dec")
	var inc: Button = c.get_node("Inc")
	var bar: ProgressBar = c.get_node("Bar")
	if w > _k(240):
		# A slider has a row of its own: the label and number on the left, then - bar +, all at the row's height
		# (so - and + are as big a target as any other row's button).
		var lw := minf(_k(250), w * 0.38)
		txt.position = Vector2(0, 0)
		txt.size = Vector2(lw, h)
		txt.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		dec.position = Vector2(lw, 0)
		dec.size = Vector2(_k(40), h)
		inc.position = Vector2(w - _k(40), 0)
		inc.size = Vector2(_k(40), h)
		bar.position = Vector2(lw + _k(44), _k(6))
		bar.size = Vector2(w - lw - _k(88), h - _k(12))
	else:
		txt.position = Vector2(0, 0)
		txt.size = Vector2(w, _k(22))
		dec.position = Vector2(0, _k(24))
		dec.size = Vector2(_k(32), h - _k(24))
		inc.position = Vector2(w - _k(32), _k(24))
		inc.size = Vector2(_k(32), h - _k(24))
		bar.position = Vector2(_k(36), _k(24))
		bar.size = Vector2(w - _k(72), h - _k(24))
	var rg: Dictionary = n["range"]
	bar.min_value = float(rg["min"])
	bar.max_value = float(rg["max"])
	bar.value = float(n["value"]["v"]) if n["value"]["t"] == "number" else float(rg["min"])
	bar.set_meta("step", float(rg["step"]))
	# The unity notch (and any other) the tree marks, drawn as a tick on the bar.
	var notches: Array = rg["notches"]
	var marks: Array = c.get_meta("marks", [])
	while marks.size() < notches.size():
		var m := ColorRect.new()
		m.color = Color(1, 1, 1, 0.9)
		m.mouse_filter = Control.MOUSE_FILTER_IGNORE
		m.name = "Mark%d" % marks.size()
		c.add_child(m)
		marks.append(m)
	c.set_meta("marks", marks)
	for i in marks.size():
		var m: ColorRect = marks[i]
		m.visible = i < notches.size()
		if m.visible:
			var mf := clampf((float(notches[i]) - bar.min_value) / (bar.max_value - bar.min_value), 0.0, 1.0)
			# taller than the bar and bright: on a 0-200 % slider "100 %" sits mid-bar, and the tick says that is normal
			m.position = Vector2(bar.position.x + mf * (bar.size.x - _k(3)), bar.position.y - _k(4))
			m.size = Vector2(_k(3), bar.size.y + _k(8))
	dec.disabled = not on
	inc.disabled = not on
	c.set_meta("enabled", on)


func _update_meter(c: Control, n: Dictionary) -> void:
	var w := c.size.x
	var h := c.size.y
	var txt: Label = c.get_node("Text")
	txt.text = ("%s %s" % [n["label"], n["text"]]).strip_edges()
	txt.position = Vector2(0, 0)
	txt.size = Vector2(w, _k(22))
	var bar: ProgressBar = c.get_node("Bar")
	bar.position = Vector2(0, _k(24))
	bar.size = Vector2(w, h - _k(24))
	# the scale and its marks are the tree's, not ours
	var rg: Dictionary = n["range"]
	bar.min_value = float(rg["min"])
	bar.max_value = float(rg["max"])
	var notches: Array = rg["notches"]
	var marks: Array = c.get_meta("marks", [])
	while marks.size() < notches.size():
		var m := ColorRect.new()
		m.color = Color(1, 1, 1, 0.9)
		m.mouse_filter = Control.MOUSE_FILTER_IGNORE
		m.name = "Mark%d" % marks.size()
		c.add_child(m)
		marks.append(m)
	c.set_meta("marks", marks)
	for i in marks.size():
		var m: ColorRect = marks[i]
		m.visible = i < notches.size()
		if m.visible:
			var mf := clampf((float(notches[i]) - bar.min_value) / (bar.max_value - bar.min_value), 0.0, 1.0)
			m.position = Vector2(mf * (w - _k(2)), _k(24))
			m.size = Vector2(_k(2), h - _k(24))
	var has: bool = n["value"]["t"] == "number"
	bar.set_meta("none", not has)
	bar.value = float(n["value"]["v"]) if has else bar.min_value
	var peak: ColorRect = c.get_node("Peak")
	peak.visible = n["secondary"] != null and has
	if peak.visible:
		var f := clampf((float(n["secondary"]) - bar.min_value) / (bar.max_value - bar.min_value), 0.0, 1.0)
		peak.position = Vector2(f * (w - _k(2)), _k(24))
		peak.size = Vector2(_k(2), h - _k(24))
	c.set_meta("enabled", n["enabled"])


func _update_select(c: Control, n: Dictionary, on: bool) -> void:
	var w := c.size.x
	var h := c.size.y
	var txt: Label = c.get_node("Text")
	txt.text = "%s: %s" % [n["label"], n["text"]]
	txt.position = Vector2(0, 0)
	txt.size = Vector2(w - _k(72), h)
	txt.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	var prev: Button = c.get_node("Prev")
	var nxt: Button = c.get_node("Next")
	prev.position = Vector2(w - _k(68), 0)
	prev.size = Vector2(_k(32), h)
	nxt.position = Vector2(w - _k(34), 0)
	nxt.size = Vector2(_k(32), h)
	prev.disabled = not on
	nxt.disabled = not on
	var ids := []
	for o in n["options"]:
		ids.append(o["id"])
	c.set_meta("options", ids)
	c.set_meta("selected", str(n["value"]["v"]) if n["value"]["t"] == "text" else "")
	# The line shows a clipped name: the whole one is a hover away.
	var sel: String = c.get_meta("selected", "")
	c.tooltip_text = ""
	for o in n["options"]:
		if str(o["id"]) == sel:
			c.tooltip_text = str(o["label"])


# ---- what a person does -----------------------------------------------------------------

## A field's text changed (typed on the desktop, or committed from the headset keyboard): the one
## path to the view-model, which validates and owns the value.
func _field_changed(id: String, text: String) -> void:
	_clear_stale_room_error(id)
	_do(menu.event(JSON.stringify({"t": "set_text", "id": id, "text": text})))


## The invite field was edited or pasted into: an error about what it held before (not an invite, refused) is stale now.
func _clear_stale_room_error(id: String) -> void:
	if id == "room.token" and session != null and session.has_method("clear_error"):
		session.clear_error()


## The headset keyboard's Enter: put `text` in the field and send it down the same path the
## desktop field's own signal takes. False when the field is not on this page any more.
func commit_field(id: String, text: String) -> bool:
	var c = _controls.get(id)
	if not (c is LineEdit) or not c.get_meta("tree_editable", false):
		return false
	c.text = text
	_field_changed(id, text)
	return true


## Text typed or set straight into a field (a script's `text = ...` sends no signal) reaches the
## state before a press that reads it.
func _flush_fields() -> void:
	for id in _controls:
		var c: Control = _controls[id]
		if c is LineEdit and c.editable:
			_do(menu.event(JSON.stringify({"t": "set_text", "id": id, "text": c.text})))


## A press on a disabled control still reaches the panel: it answers by saying why.
func _disabled_press(e: InputEvent, b: Button, id: String) -> void:
	if e is InputEventMouseButton and e.pressed and e.button_index == MOUSE_BUTTON_LEFT and b.disabled:
		_do(menu.activate(id))


func _value_of(id: String) -> float:
	var bar: ProgressBar = _controls[id].get_node("Bar")
	return bar.value


func _nudge(id: String, dir: int) -> void:
	var bar: ProgressBar = _controls[id].get_node("Bar")
	var step := float(bar.get_meta("step", 5.0))
	set_slider(id, clampf(bar.value + dir * step, bar.min_value, bar.max_value))
	_fit_commit(id) # a step button is one whole edit


var _dragging := "" # the slider whose bar the left button is held on

func _bar_input(e: InputEvent, id: String) -> void:
	if e is InputEventMouseButton and e.button_index == MOUSE_BUTTON_LEFT:
		if not e.pressed:
			if _dragging == id:
				_fit_commit(id) # the slider was let go: the one write of this drag
			_dragging = ""
			return
		if _controls[id].get_meta("enabled", true) == false:
			_do(menu.activate(id))
			return
		_dragging = id
		_set_from_bar(id, e.position.x)
	elif e is InputEventMouseMotion and _dragging == id and (e.button_mask & MOUSE_BUTTON_MASK_LEFT) != 0:
		# held and moving: the slider follows (a mouse or a laser pointer; the bar keeps the
		# motion while the button is held, even past its ends)
		_set_from_bar(id, e.position.x)
	elif e is InputEventMouseMotion and _dragging == id:
		_fit_commit(id)
		_dragging = ""


## Fit offsets are saved when an edit is complete (a release, a step), never while a drag moves.
func _fit_commit(id: String) -> void:
	if fit != null and id.begins_with("fit."):
		fit.flush()


func _set_from_bar(id: String, x: float) -> void:
	var bar: ProgressBar = _controls[id].get_node("Bar")
	var f := clampf(x / maxf(bar.size.x, 1.0), 0.0, 1.0)
	var v: float = bar.min_value + f * (bar.max_value - bar.min_value)
	var step := float(bar.get_meta("step", 1.0))
	set_slider(id, clampf(roundf(v / step) * step, bar.min_value, bar.max_value))


func _step_option(id: String, dir: int) -> void:
	var c: Control = _controls[id]
	var ids: Array = c.get_meta("options", [])
	if ids.is_empty():
		return
	var i := ids.find(c.get_meta("selected", ""))
	i = wrapi(i + dir, 0, ids.size())
	choose(id, str(ids[i]))


# ---- headless: do what a click does, and say what is on screen --------------------------

## Press the control with this node id, through its own signal (so a disabled control takes the
## disabled-press path a laser pointer takes). Returns false when no such control exists.
func activate(id: String) -> bool:
	var c: Control = _controls.get(id)
	if c == null:
		return false
	if c is Button and not c.disabled:
		c.pressed.emit()
	elif c is Button:
		_do(menu.activate(id))
	elif _roles.get(id, "") == "slider" or _roles.get(id, "") == "select":
		_do(menu.activate(id))
	else:
		return false
	return true


## The microphone toggle, from anywhere (a controller button; the menu may be closed or on another
## page). It asks voice for the opposite of what the panel shows, as the Microphone row does.
func toggle_mic() -> void:
	if menu != null:
		_do(menu.activate("voice.mic"))


## Show the Quick Menu ("quick") or the Main Menu on a tab ("room", "own", "volumes", "theater", "fit", "worlds",
## "avatars"; "main" keeps the tab it was on).
func show_menu(where: String) -> void:
	if menu == null:
		return
	if where == "quick":
		_do(menu.activate("menu.quick"))
	elif where == "main" or where == "":
		_do(menu.activate("menu.main"))
	else:
		_do(menu.activate("tab." + where))
	_apply() # the shell sizes and places the menu from this tree at once (hidden or not)


## The debug text in the room, on or off (F3; also Settings > Advanced).
func toggle_debug_text() -> void:
	if menu != null:
		_do(menu.activate("settings.debug"))


## Whether the saved settings have the debug text on.
func debug_text() -> bool:
	if menu == null:
		return false
	var s = JSON.parse_string(menu.settings_json())
	return typeof(s) == TYPE_DICTIONARY and bool(s.get("debug_text", false))


func set_slider(id: String, value: float) -> void:
	_do(menu.set_value(id, value))
	if id == "fit.height" and fit != null and TestHook.get_hook("PRIM_FAULT") == "fit-height-live": # test-only fault (debug builds): the slider applies as it moves
		fit.set_height_cm(value)


func choose(id: String, option: String) -> void:
	_do(menu.select(id, option))


## Show one fixed state: a `Reports` as JSON (the clock freezes at its `now_ms`).
func inject(reports_json: String, ui_json := "") -> void:
	session = null
	menu.inject_reports(reports_json)
	menu.set_ui(ui_json)
	_apply()


## Test hook: one tick of time passing with these reports (their `now_ms` is the clock), the
## state kept: what the host does about every 100 ms.
func advance(reports_json: String) -> void:
	session = null
	menu.inject_reports(reports_json)
	_do(menu.tick())
	_apply()


func _clean(s: String) -> String:
	return s.replace("|", " ").replace("\n", " ")


func _bool(b: bool) -> String:
	return "1" if b else "0"


## One line per Control with a node id, in tree order, from the Controls' own state.
func dump() -> PackedStringArray:
	var out := PackedStringArray()
	var tab := ""
	var pages := "1/1"
	for id in _controls.keys():
		var c: Control = _controls[id]
		if id.begins_with("tab.") and c is Button and c.button_pressed:
			tab = id.substr(4)
		if id == "pager.label":
			var rx := RegEx.new()
			rx.compile("Page (\\d+) of (\\d+)")
			var m := rx.search(c.text)
			if m != null:
				pages = "%s/%s" % [m.get_string(1), m.get_string(2)]
	if tab == "" and mode == "quick":
		tab = "quick"
	out.append("panel|%dx%d|%s|%s|bg=%.2f" % [roundi(size.x / ui_scale), roundi(size.y / ui_scale), tab, pages, _bg_alpha()])
	for c in get_children():
		if not c.has_meta("id"):
			continue
		out.append(_line(c))
	out.append(hud.dump_line())
	return out


## The alpha the background is really painted with (read back from its own stylebox).
func _bg_alpha() -> float:
	var back := get_node_or_null("Back")
	if back == null:
		return 0.0
	var sb = back.get_theme_stylebox("panel")
	return sb.bg_color.a if sb is StyleBoxFlat else 0.0


func _line(c: Control) -> String:
	var role: String = c.get_meta("role")
	var enabled := true
	var value := ""
	var text := ""
	match role:
		"label", "notice":
			text = c.text
		"button":
			enabled = not c.disabled
			text = c.text
		"toggle":
			enabled = not c.disabled
			text = c.text.replace("\n", ": ") # the mic button puts its state on a second line
			value = "unknown" if c.get_meta("unknown", false) else ("on" if c.button_pressed else "off")
		"tab":
			enabled = not c.disabled
			text = c.text
			value = "selected" if c.button_pressed else ""
		"slider":
			enabled = not c.get_node("Inc").disabled
			text = c.get_node("Text").text
			value = str(roundi(c.get_node("Bar").value))
		"meter":
			enabled = c.get_meta("enabled", true)
			text = c.get_node("Text").text
			var bar: ProgressBar = c.get_node("Bar")
			value = "none" if bar.get_meta("none", true) else "%.1f" % bar.value
		"field":
			value = c.text
			text = c.placeholder_text
		"select":
			enabled = not c.get_node("Next").disabled
			text = c.get_node("Text").text
			value = str(c.get_meta("selected", ""))
	return "%s|%s|%s|%s|%s|%d,%d,%d,%d|%s" % [
		c.get_meta("id"), role, _bool(enabled), _clean(value), _clean(text),
		roundi(c.position.x / ui_scale), roundi(c.position.y / ui_scale), roundi(c.size.x / ui_scale), roundi(c.size.y / ui_scale), _painted(c, role)]


## What the Control paints beyond its text and value, read back from the Controls themselves
## (the meter's fill, the peak and the marks as fractions of the bar; a pending toggle).
func _painted(c: Control, role: String) -> String:
	if role == "field":
		return "" if c.get_meta("editable", true) else "readonly"
	if role == "toggle":
		return "pending" if c.get_node("Pending").visible else ""
	if role != "meter":
		return ""
	var bar: ProgressBar = c.get_node("Bar")
	var span := bar.max_value - bar.min_value
	var fill := "none"
	var peak := "none"
	if not bar.get_meta("none", true):
		fill = "%.2f" % clampf((bar.value - bar.min_value) / span, 0.0, 1.0)
		var pk: ColorRect = c.get_node("Peak")
		if pk.visible:
			peak = "%.2f" % (pk.position.x / maxf(c.size.x - _k(2.0), 1.0))
	var marks := []
	for m in c.get_meta("marks", []):
		if m.visible:
			marks.append("%.2f" % (m.position.x / maxf(c.size.x - _k(2.0), 1.0)))
	return "fill=%s;peak=%s;marks=%s" % [fill, peak, ",".join(marks)]
