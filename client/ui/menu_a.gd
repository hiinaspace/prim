extends Control
## Menu sketch A: a VRChat-style split. A small Quick Menu (one-press tiles) and a larger Main Menu
## (Worlds, Avatars, Room, Film, Settings). One Control that RoomMenu (desktop) and VrMenu (headset)
## host in place of the old VoicePanel; it answers the same few calls they make of it (`logical_size`,
## `set_ui_scale`, `field_edit_requested`, `commit_field`, `toggle_mic`, `hud`, `_controls`).
##
## It owns no room logic: it reads the RoomSession, RoomVideo, AvatarPicker and main.gd (worlds), and
## calls their methods. The audio pages (Settings > Audio, Volumes) are the old VoicePanel, kept as a
## child with its own tab strip cropped away, so the native menu tree still decides voice behaviour.
##
## Pages are rebuilt when what they show changes (a signature of the data), never while a text field
## has the keyboard, and the text fields themselves are made once and re-parented, so typing is kept.

signal field_edit_requested(id: String, label: String, text: String)
signal close_requested
signal mode_changed

const VoicePanel := preload("res://ui/voice_panel.gd")

# logical sizes of the two menus
const QUICK_SIZE := Vector2(640, 380)
const MAIN_SIZE := Vector2(1000, 640)
## Heights in logical units. In the headset 1 unit = 0.9 mm (ui/vr_menu.gd), so ROW 56 is about 50 mm.
const ROW := 56
const TILE := 124
const FONT := 18
const FONT_BIG := 24
const FONT_SMALL := 15
const INNER_CROP := 160.0 # the old panel's notices and tab strip, cut off (its rows start at 166)

const C_BG := Color(0.10, 0.11, 0.14)
const C_EDGE := Color(0.32, 0.35, 0.42)
const C_TILE := Color(0.17, 0.19, 0.24)
const C_TILE_HOT := Color(0.24, 0.27, 0.34)
const C_SEL := Color(0.31, 0.36, 0.46)
const C_LIVE := Color(0.14, 0.40, 0.25) # microphone live
const C_MUTED := Color(0.52, 0.16, 0.16) # microphone muted
const C_TEXT := Color(0.93, 0.94, 0.96)
const C_DIM := Color(0.62, 0.65, 0.72)

var session
var video
var worlds # main.gd: worlds_report(), choose_world(id), view (room view with the debug label)
var fit # FitDebug
var _avatars # AvatarPicker (readable only through `avatar_picker`: RoomMenu/VrMenu must not draw the old preview panels)
var avatars:
	get:
		return null
	set(v):
		_avatars = v
		inner.avatars = null

var vr_mode := false
var ui_scale := 1.0
var mode := "quick" # quick | main
var view_name := "" # quick: "" | "join"
var tab := "worlds"
var sub := "audio" # Settings sub-page: audio | volumes | advanced
var inner # VoicePanel (the old panel: audio pages)
var hud:
	get:
		return inner.hud
var _controls := {} # my text fields by id (VrMenu asks whether one is still on screen)
var logical_size: Vector2:
	get:
		if mode != "quick":
			return MAIN_SIZE
		return Vector2(QUICK_SIZE.x, 360.0 if (alone() and view_name == "") else (QUICK_SIZE.y if view_name == "" else 300.0))

## The size that the window-fit scale is worked out from, so the tiles stay one size when the quick menu is shorter.
var scale_ref: Vector2:
	get:
		return QUICK_SIZE if mode == "quick" else MAIN_SIZE
var debug_text := false
var _sig := ""
var _clock := 0.0
var _note := "" # one visible line of what the last press did ("Invite copied.")
var _note_until := 0.0
var _invite_pending := false
var _invite_deadline := 0.0
var _root: Control
var _edit_in_progress := false
var _fields := {} # id -> LineEdit
var _join_field: LineEdit
var _name_field: LineEdit
var _film_field: LineEdit
var _eye_cm := 0.0
var _avatar_page_open := false


func _init() -> void:
	name = "MenuA"
	clip_contents = true
	mouse_filter = Control.MOUSE_FILTER_STOP
	inner = VoicePanel.new()
	inner.visible = false


func setup(s, v = null, sock := "", _first_tab := "") -> void:
	session = s
	video = v
	inner.vr_mode = vr_mode
	add_child(inner) # first child; moved into the Settings page while it shows
	inner.setup(s, v, sock, "own")
	inner.field_edit_requested.connect(func(id, l, t): field_edit_requested.emit(id, l, t))
	_join_field = _make_field("join", "Paste an invite (prim1...)")
	_name_field = _make_field("name", "Your name")
	_film_field = _make_field("film", "Paste a link")
	_name_field.text = s.display_name() if s != null else ""
	_name_field.text_submitted.connect(func(t): _set_name(t))
	_name_field.focus_exited.connect(func(): _set_name(_name_field.text))
	_join_field.text_changed.connect(func(_t): if session != null: session.clear_error())
	_join_field.text_submitted.connect(func(_t): _join())
	_film_field.text_submitted.connect(func(_t): _film_add(true))
	if s != null:
		s.changed.connect(func(): _sig = "")
	_rebuild()


func _make_field(id: String, placeholder: String) -> LineEdit:
	var le := LineEdit.new()
	le.placeholder_text = placeholder
	le.set_meta("tree_editable", true)
	le.focus_entered.connect(func(): _edit_in_progress = true)
	le.focus_exited.connect(func(): _edit_in_progress = false)
	var armed := [false]
	le.gui_input.connect(func(e):
		if vr_mode and e is InputEventMouseButton and e.button_index == MOUSE_BUTTON_LEFT:
			if e.pressed:
				armed[0] = true
			elif armed[0]:
				armed[0] = false
				if Rect2(Vector2.ZERO, le.size).has_point(e.position):
					field_edit_requested.emit(id, le.placeholder_text, le.text))
	_fields[id] = le
	_controls[id] = le
	return le


func commit_field(id: String, text: String) -> bool:
	var le = _fields.get(id)
	if le is LineEdit:
		le.text = text
		le.text_changed.emit(text)
		if id == "name":
			_set_name(text)
		return true
	return inner.commit_field(id, text)


func set_ui_scale(k: float) -> void:
	k = maxf(k, 0.05)
	if is_equal_approx(k, ui_scale):
		return
	ui_scale = k
	_sig = ""
	_resize()


func _resize() -> void:
	size = logical_size * ui_scale
	custom_minimum_size = size


func _k(v: float) -> float:
	return v * ui_scale


func toggle_mic() -> void:
	inner.toggle_mic()


func mic_state() -> String:
	var v: Dictionary = session.voice if session != null else {}
	if v.is_empty():
		return "off"
	return "live" if bool(v.get("mic", false)) else "muted"


## Open in a given place: "quick" or a Main Menu tab ("worlds", "avatars", "room", "film", "settings").
func show_page(where: String) -> void:
	if where == "quick":
		mode = "quick"
		view_name = ""
	else:
		mode = "main"
		tab = where
	_sig = ""
	_resize()
	mode_changed.emit()


func _set_name(t: String) -> void:
	t = t.strip_edges()
	if t != "" and session != null and t != session.display_name():
		session.set_display_name(t)
		_say("Name set to %s." % t)


func _say(text: String) -> void:
	_note = text
	_note_until = Time.get_ticks_msec() / 1000.0 + 5.0
	_sig = ""


func alone() -> bool:
	return session != null and session.members.size() <= 1


# ---- frame loop -------------------------------------------------------------------------

func _process(dt: float) -> void:
	_clock += dt
	var now := Time.get_ticks_msec() / 1000.0
	if _note != "" and now > _note_until:
		_note = ""
		_sig = ""
	# the invite arrives from the daemon a moment after the press: copy it the moment it is here
	if _invite_pending and session != null and session.invite != "":
		_invite_pending = false
		DisplayServer.clipboard_set(session.invite)
		_say("Invite copied. Send it to your friend.")
	if _invite_pending and now > _invite_deadline:
		_invite_pending = false
		_say("Could not make an invite. Try again.")
	_apply_debug()
	if not is_visible_in_tree():
		_set_avatar_page(false)
		return
	_set_avatar_page(mode == "main" and tab == "avatars")
	var sig := _signature()
	if sig != _sig and not _edit_in_progress:
		_sig = sig
		_rebuild()
	elif mode == "main" and tab == "settings" and sub != "advanced":
		_place_inner()
	if mode == "main" and tab == "avatars":
		_update_preview()


func _apply_debug() -> void:
	var v = worlds.get("view") if worlds != null else null
	if v != null and v.get("hud") != null and is_instance_valid(v.hud):
		v.hud.visible = debug_text
	if v != null and v.get("board") != null and is_instance_valid(v.board):
		v.board.visible = debug_text and v.board.visible


func _set_avatar_page(on: bool) -> void:
	if _avatars == null or on == _avatar_page_open:
		return
	_avatar_page_open = on
	_avatars.page_open(on)


func _signature() -> String:
	_resize()
	var p := PackedStringArray([mode, view_name, tab, sub, str(ui_scale), mic_state(), _note, str(vr_mode)])
	if session != null:
		p.append("%s|%s|%s|%s|%d|%s" % [session.phase, session.lifecycle, session.invite, session.error, session.members.size(), str(session.solo)])
		p.append(JSON.stringify(session.names))
	if mode == "main":
		match tab:
			"worlds":
				if worlds != null:
					p.append(JSON.stringify(worlds.worlds_report()))
			"avatars":
				if _avatars != null:
					p.append(JSON.stringify(_avatars.avatars_report()))
			"film":
				if video != null and video.available:
					p.append("%s|%s|%s|%d" % [video.status_text, video.current_source, str(video.is_paused()), int(video.position_s() / 5.0)])
					p.append(JSON.stringify(video.queue_view()))
			"settings":
				if sub == "advanced" and fit != null:
					p.append(str(snappedf(float(fit.info().get("height_cm", 0.0)), 0.5)))
					p.append(str(fit.info().get("measuring", false)))
	return "#".join(p)


# ---- building ---------------------------------------------------------------------------

func _style(bg: Color, border := Color(0, 0, 0, 0), radius := 8) -> StyleBoxFlat:
	var sb := StyleBoxFlat.new()
	sb.bg_color = bg
	sb.set_corner_radius_all(roundi(_k(radius)))
	if border.a > 0.0:
		sb.set_border_width_all(maxi(1, roundi(_k(2))))
		sb.border_color = border
	sb.content_margin_left = _k(10)
	sb.content_margin_right = _k(10)
	sb.content_margin_top = _k(4)
	sb.content_margin_bottom = _k(4)
	return sb


func _label(text: String, size: float = FONT, color := C_TEXT, align := HORIZONTAL_ALIGNMENT_LEFT) -> Label:
	var l := Label.new()
	l.text = text
	l.horizontal_alignment = align
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	l.add_theme_font_size_override("font_size", roundi(_k(size)))
	l.add_theme_color_override("font_color", color)
	l.clip_text = true
	l.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	l.mouse_filter = Control.MOUSE_FILTER_IGNORE
	return l


func _button(text: String, cb: Callable, h: float = ROW, bg := C_TILE, size: float = FONT) -> Button:
	var b := Button.new()
	b.text = text
	b.custom_minimum_size = Vector2(0, _k(h))
	b.add_theme_font_size_override("font_size", roundi(_k(size)))
	b.add_theme_color_override("font_color", C_TEXT)
	b.add_theme_color_override("font_hover_color", C_TEXT)
	b.add_theme_color_override("font_pressed_color", C_TEXT)
	b.add_theme_color_override("font_disabled_color", Color(C_DIM, 0.6))
	b.add_theme_stylebox_override("normal", _style(bg))
	b.add_theme_stylebox_override("hover", _style(bg.lightened(0.18)))
	b.add_theme_stylebox_override("pressed", _style(bg.lightened(0.3)))
	b.add_theme_stylebox_override("disabled", _style(bg.darkened(0.2)))
	b.add_theme_stylebox_override("focus", StyleBoxEmpty.new())
	b.clip_text = true
	b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	b.pressed.connect(cb)
	return b


## A big tile: a title and a smaller line of state under it.
func _tile(title: String, state: String, cb: Callable, h: float, bg := C_TILE, big := false) -> Button:
	var b := _button("", cb, h, bg)
	var box := VBoxContainer.new()
	box.set_anchors_preset(Control.PRESET_FULL_RECT)
	box.alignment = BoxContainer.ALIGNMENT_CENTER
	box.mouse_filter = Control.MOUSE_FILTER_IGNORE
	box.add_child(_label(title, FONT_BIG if big else FONT + 2, C_TEXT, HORIZONTAL_ALIGNMENT_CENTER))
	if state != "":
		box.add_child(_label(state, FONT_SMALL, C_TEXT if bg != C_TILE else C_DIM, HORIZONTAL_ALIGNMENT_CENTER))
	b.add_child(box)
	return b


func _reparent_to(n: Control, parent: Node) -> void:
	if n.get_parent() != null:
		n.get_parent().remove_child(n)
	parent.add_child(n)


func _field_style(le: LineEdit) -> void:
	le.custom_minimum_size = Vector2(0, _k(ROW))
	le.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	le.add_theme_font_size_override("font_size", roundi(_k(FONT)))
	le.add_theme_stylebox_override("normal", _style(Color(0.07, 0.08, 0.10), C_EDGE))
	le.add_theme_stylebox_override("focus", _style(Color(0.07, 0.08, 0.10), Color(0.6, 0.7, 0.9)))
	le.add_theme_stylebox_override("read_only", _style(Color(0.07, 0.08, 0.10), C_EDGE))
	le.editable = not vr_mode
	le.context_menu_enabled = not vr_mode


func _rebuild() -> void:
	# keep the persistent children out of the tree that is about to be freed
	for f in _fields.values():
		if f.get_parent() != null:
			f.get_parent().remove_child(f)
	if inner.get_parent() != self:
		_reparent_to(inner, self)
	inner.visible = false
	if _root != null:
		remove_child(_root)
		_root.queue_free()
	var sz := logical_size * ui_scale
	custom_minimum_size = sz
	size = sz
	_root = PanelContainer.new()
	_root.name = "Root"
	(_root as PanelContainer).add_theme_stylebox_override("panel", _style(C_BG, C_EDGE, 10))
	add_child(_root)
	_root.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	if mode == "quick":
		_build_quick()
	else:
		_build_main()


func _margin(parent: Control, m := 14) -> VBoxContainer:
	var mc := MarginContainer.new()
	for s in ["left", "right", "top", "bottom"]:
		mc.add_theme_constant_override("margin_" + s, roundi(_k(m)))
	parent.add_child(mc)
	var v := VBoxContainer.new()
	v.add_theme_constant_override("separation", roundi(_k(10)))
	mc.add_child(v)
	return v


# ---- quick menu -------------------------------------------------------------------------

func _build_quick() -> void:
	var v := _margin(_root)
	if view_name == "join":
		_build_join(v)
		return
	var members: int = session.members.size() if session != null else 1
	var hdr := HBoxContainer.new()
	hdr.add_child(_label(session.display_name() if session != null else "", FONT, C_TEXT))
	hdr.get_child(0).size_flags_horizontal = Control.SIZE_EXPAND_FILL
	hdr.add_child(_label("%d here" % maxi(members, 1), FONT, C_DIM, HORIZONTAL_ALIGNMENT_RIGHT))
	v.add_child(hdr)
	var ms := mic_state()
	var mic_bg := C_LIVE if ms == "live" else (C_MUTED if ms == "muted" else C_TILE)
	var mic_txt: String = {"live": "Live", "muted": "Muted", "off": "Off"}[ms]
	if alone():
		var big := HBoxContainer.new()
		big.add_theme_constant_override("separation", roundi(_k(10)))
		big.add_child(_tile("Join a friend", "", _go_join, TILE * 1.15, C_SEL, true))
		big.add_child(_tile("Invite a friend", "", _invite, TILE * 1.15, C_SEL, true))
		v.add_child(big)
		var small := HBoxContainer.new()
		small.add_theme_constant_override("separation", roundi(_k(10)))
		small.add_child(_tile("Mic", mic_txt, toggle_mic, TILE * 0.78, mic_bg))
		small.add_child(_tile("Film", "", func(): show_page("film"), TILE * 0.78))
		small.add_child(_tile("Avatar", "", func(): show_page("avatars"), TILE * 0.78))
		small.add_child(_tile("Worlds", "", func(): show_page("worlds"), TILE * 0.78))
		small.add_child(_tile("Settings", "", func(): show_page("settings"), TILE * 0.78))
		v.add_child(small)
	else:
		var g := GridContainer.new()
		g.columns = 4
		g.add_theme_constant_override("h_separation", roundi(_k(10)))
		g.add_theme_constant_override("v_separation", roundi(_k(10)))
		g.add_child(_tile("Mic", mic_txt, toggle_mic, TILE, mic_bg))
		g.add_child(_tile("Invite", "", _invite, TILE))
		g.add_child(_tile("Film", "", func(): show_page("film"), TILE))
		g.add_child(_tile("Avatar", "", func(): show_page("avatars"), TILE))
		g.add_child(_tile("Worlds", "", func(): show_page("worlds"), TILE))
		g.add_child(_tile("Room", "", func(): show_page("room"), TILE))
		g.add_child(_tile("Settings", "", func(): show_page("settings"), TILE))
		g.add_child(_tile("Leave", "", _leave, TILE))
		v.add_child(g)
	var foot := _label(_note if _note != "" else (session.error if session != null else ""), FONT_SMALL, C_DIM)
	foot.custom_minimum_size = Vector2(0, _k(24))
	v.add_child(foot)


func _build_join(v: VBoxContainer) -> void:
	v.add_child(_label("Join a friend", FONT_BIG))
	_field_style(_join_field)
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", roundi(_k(10)))
	_reparent_to(_join_field, row)
	var paste := _button("Paste", _paste)
	paste.size_flags_horizontal = Control.SIZE_SHRINK_END
	paste.custom_minimum_size = Vector2(_k(120), _k(ROW))
	row.add_child(paste)
	v.add_child(row)
	var err: String = session.error if session != null else ""
	var joining: bool = session != null and session.phase == "pending" and session.starting_kind == "join"
	v.add_child(_label("Joining..." if joining else err, FONT_SMALL, Color(0.95, 0.55, 0.5) if err != "" and not joining else C_DIM))
	var spacer := Control.new()
	spacer.size_flags_vertical = Control.SIZE_EXPAND_FILL
	v.add_child(spacer)
	var acts := HBoxContainer.new()
	acts.add_theme_constant_override("separation", roundi(_k(10)))
	acts.add_child(_button("Back", _go_quick))
	if joining:
		acts.add_child(_button("Cancel", func(): session.cancel_start(), ROW, C_MUTED))
	else:
		acts.add_child(_button("Join", _join, ROW, C_SEL))
	v.add_child(acts)


func _paste() -> void:
	var t := DisplayServer.clipboard_get().strip_edges()
	_join_field.text = t
	if session != null:
		session.clear_error()
	_sig = ""
	if t.begins_with("prim1"):
		_join() # a copied invite: one press from the Join page


func _join() -> void:
	if session == null:
		return
	session.join_room(_join_field.text)
	_sig = ""


func _invite() -> void:
	if session == null:
		return
	_invite_pending = true
	_invite_deadline = Time.get_ticks_msec() / 1000.0 + 20.0
	session.make_invite()
	_say("Making an invite...")
	_note_until = _invite_deadline


func _leave() -> void:
	if session != null:
		session.leave_room()
		_say("You left the room.")
	show_page("quick")


# ---- main menu --------------------------------------------------------------------------

const TABS := [["worlds", "Worlds"], ["avatars", "Avatars"], ["room", "Room"], ["film", "Film"], ["settings", "Settings"]]


func _build_main() -> void:
	var v := _margin(_root, 12)
	var hdr := HBoxContainer.new()
	hdr.add_theme_constant_override("separation", roundi(_k(8)))
	var back := _button("<  Quick", func(): show_page("quick"), ROW, C_TILE)
	back.size_flags_horizontal = Control.SIZE_SHRINK_BEGIN
	back.custom_minimum_size = Vector2(_k(120), _k(ROW))
	hdr.add_child(back)
	for t in TABS:
		var id: String = t[0]
		var b := _button(t[1], func(): _go_tab(id), ROW, C_SEL if tab == id else C_TILE)
		hdr.add_child(b)
	var ms := mic_state()
	var mic := _button("Mic  " + {"live": "Live", "muted": "Muted", "off": "Off"}[ms], toggle_mic, ROW, C_LIVE if ms == "live" else (C_MUTED if ms == "muted" else C_TILE))
	mic.size_flags_horizontal = Control.SIZE_SHRINK_END
	mic.custom_minimum_size = Vector2(_k(150), _k(ROW))
	hdr.add_child(mic)
	v.add_child(hdr)
	var body := VBoxContainer.new()
	body.size_flags_vertical = Control.SIZE_EXPAND_FILL
	body.add_theme_constant_override("separation", roundi(_k(8)))
	v.add_child(body)
	match tab:
		"worlds":
			_page_worlds(body)
		"avatars":
			_page_avatars(body)
		"room":
			_page_room(body)
		"film":
			_page_film(body)
		_:
			_page_settings(body)


func _page_worlds(body: VBoxContainer) -> void:
	var rep: Dictionary = worlds.worlds_report() if worlds != null else {}
	var g := GridContainer.new()
	g.columns = 2
	g.add_theme_constant_override("h_separation", roundi(_k(10)))
	g.add_theme_constant_override("v_separation", roundi(_k(10)))
	for e in rep.get("entries", []):
		var here: bool = str(e.id) == str(rep.get("current", ""))
		var loading: bool = str(e.id) == str(rep.get("loading", ""))
		var state := "Here now" if here else ("Loading..." if loading else "")
		var id: String = e.id
		g.add_child(_tile(str(e.name), state, func(): worlds.choose_world(id), 96, C_SEL if here else C_TILE))
	body.add_child(g)
	var sp := Control.new()
	sp.size_flags_vertical = Control.SIZE_EXPAND_FILL
	body.add_child(sp)
	var st := str(rep.get("status", ""))
	if st != "":
		body.add_child(_label(st, FONT_SMALL, C_DIM))


var _pv_tex: TextureRect


func _page_avatars(body: VBoxContainer) -> void:
	var rep: Dictionary = _avatars.avatars_report() if _avatars != null else {}
	var h := HBoxContainer.new()
	h.size_flags_vertical = Control.SIZE_EXPAND_FILL
	h.add_theme_constant_override("separation", roundi(_k(14)))
	body.add_child(h)
	var list := VBoxContainer.new()
	list.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	list.add_theme_constant_override("separation", roundi(_k(8)))
	h.add_child(list)
	var worn: String = str(rep.get("worn", ""))
	var sel: String = str(rep.get("selected", ""))
	var n := 0
	for e in rep.get("entries", []):
		if n >= 7:
			break
		n += 1
		var id: String = e.id
		var label: String = str(e.name) + ("   (wearing)" if id == worn else "")
		list.add_child(_button(label, func(): _avatars.select_avatar(id), ROW, C_SEL if id == sel else C_TILE))
	if n == 0:
		list.add_child(_label("No avatars yet.", FONT, C_DIM))
	var right := VBoxContainer.new()
	right.custom_minimum_size = Vector2(_k(330), 0)
	right.add_theme_constant_override("separation", roundi(_k(8)))
	h.add_child(right)
	var prev := ColorRect.new()
	prev.color = Color(0.07, 0.08, 0.10)
	prev.size_flags_vertical = Control.SIZE_EXPAND_FILL
	right.add_child(prev)
	_pv_tex = TextureRect.new()
	_pv_tex.set_anchors_preset(Control.PRESET_FULL_RECT)
	_pv_tex.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	_pv_tex.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
	_pv_tex.mouse_filter = Control.MOUSE_FILTER_IGNORE
	prev.add_child(_pv_tex)
	var st := ""
	var can := false
	if sel != "" and sel != worn:
		for e in rep.get("entries", []):
			if e.id == sel:
				can = str(e.state) == "ready"
				st = "Loading..." if str(e.state) == "loading" else ("Could not load." if str(e.state) == "failed" else "")
	var wear := _button("Wear this avatar" if sel != worn or sel == "" else "Wearing", func(): _avatars.wear_avatar(sel), ROW, C_SEL if can else C_TILE)
	wear.disabled = not can
	right.add_child(wear)
	var note := str(rep.get("status", "")) if st == "" else st
	if note != "":
		body.add_child(_label(note, FONT_SMALL, C_DIM))
	var fold := _button("Open avatar folder", func(): _avatars.open_folder(), 44, C_TILE, FONT_SMALL)
	fold.size_flags_horizontal = Control.SIZE_SHRINK_BEGIN
	fold.custom_minimum_size = Vector2(_k(240), _k(44))
	body.add_child(fold)


func _update_preview() -> void:
	if _pv_tex != null and is_instance_valid(_pv_tex) and _avatars != null and _avatars.preview != null:
		_pv_tex.texture = _avatars.preview.texture()


func _page_room(body: VBoxContainer) -> void:
	if session != null and _name_field.text == "" and not _name_field.has_focus():
		_name_field.text = session.display_name()
	_field_style(_name_field)
	var nr := HBoxContainer.new()
	nr.add_theme_constant_override("separation", roundi(_k(10)))
	var l := _label("Your name", FONT, C_DIM)
	l.custom_minimum_size = Vector2(_k(130), 0)
	nr.add_child(l)
	_reparent_to(_name_field, nr)
	body.add_child(nr)
	var people := VBoxContainer.new()
	people.add_theme_constant_override("separation", roundi(_k(4)))
	body.add_child(_label("In this room", FONT_SMALL, C_DIM))
	if session != null:
		var keys: Array = session.members.keys()
		keys.sort_custom(func(a, b): return (a == session.me) and (b != session.me))
		for k in keys:
			var nm: String = session.names.get(k, "")
			if nm == "":
				nm = session.short(k)
			var on: bool = bool(session.members[k].get("online", false))
			people.add_child(_label("%s%s%s" % [nm, "  (you)" if k == session.me else "", "" if on or k == session.me else "  (away)"], FONT))
	body.add_child(people)
	var sp := Control.new()
	sp.size_flags_vertical = Control.SIZE_EXPAND_FILL
	body.add_child(sp)
	if session != null and session.invite != "":
		var ir := HBoxContainer.new()
		ir.add_theme_constant_override("separation", roundi(_k(10)))
		var le := LineEdit.new()
		le.text = session.invite
		le.editable = false
		_field_style(le)
		le.editable = false
		ir.add_child(le)
		var cp := _button("Copy", _copy_invite)
		cp.size_flags_horizontal = Control.SIZE_SHRINK_END
		cp.custom_minimum_size = Vector2(_k(120), _k(ROW))
		ir.add_child(cp)
		body.add_child(ir)
	if _note != "":
		body.add_child(_label(_note, FONT_SMALL, C_DIM))
	var acts := HBoxContainer.new()
	acts.add_theme_constant_override("separation", roundi(_k(10)))
	acts.add_child(_button("Invite a friend", _invite, ROW, C_SEL))
	acts.add_child(_button("Join a friend", _go_join))
	if not alone():
		acts.add_child(_button("Leave room", _leave))
	body.add_child(acts)


func _film_add(play: bool) -> void:
	if video == null or not video.available:
		return
	var t := _film_field.text.strip_edges()
	if t == "":
		return
	video.queue_add(t, false, play)
	_film_field.text = ""
	_say("Sent to everyone in the room.")


func _page_film(body: VBoxContainer) -> void:
	if video == null or not video.available:
		body.add_child(_label("Film is not available on this machine.", FONT, C_DIM))
		return
	body.add_child(_label(video.status_text, FONT, C_TEXT))
	_field_style(_film_field)
	body.add_child(_film_field)
	var r1 := HBoxContainer.new()
	r1.add_theme_constant_override("separation", roundi(_k(10)))
	r1.add_child(_button("Play for everyone", func(): _film_add(true), ROW, C_SEL))
	r1.add_child(_button("Add to queue", func(): _film_add(false)))
	body.add_child(r1)
	var r2 := HBoxContainer.new()
	r2.add_theme_constant_override("separation", roundi(_k(10)))
	r2.add_child(_button("-30s", func(): video.seek_by(-30.0)))
	r2.add_child(_button("-10s", func(): video.seek_by(-10.0)))
	r2.add_child(_button("Play" if video.is_paused() else "Pause", func(): video.toggle(), ROW, C_SEL))
	r2.add_child(_button("+10s", func(): video.seek_by(10.0)))
	r2.add_child(_button("+30s", func(): video.seek_by(30.0)))
	body.add_child(r2)
	var q: Dictionary = video.queue_view()
	var items: Array = q.get("entries", q.get("items", []))
	if items.size() > 0:
		body.add_child(_label("Queue", FONT_SMALL, C_DIM))
		var shown := 0
		for it in items:
			if shown >= 3:
				break
			shown += 1
			body.add_child(_label(str(it.get("title", it.get("url", it.get("source", "")))) if it is Dictionary else str(it), FONT))
	var sp := Control.new()
	sp.size_flags_vertical = Control.SIZE_EXPAND_FILL
	body.add_child(sp)
	if _note != "":
		body.add_child(_label(_note, FONT_SMALL, C_DIM))


var _inner_box: Control


func _page_settings(body: VBoxContainer) -> void:
	var sr := HBoxContainer.new()
	sr.add_theme_constant_override("separation", roundi(_k(8)))
	for t in [["audio", "Audio"], ["volumes", "Volumes"], ["advanced", "Advanced"]]:
		var id: String = t[0]
		sr.add_child(_button(t[1], func(): _go_sub(id), 48, C_SEL if sub == id else C_TILE))
	body.add_child(sr)
	if sub == "advanced":
		_page_advanced(body)
		return
	_inner_box = Control.new()
	_inner_box.clip_contents = true
	_inner_box.size_flags_vertical = Control.SIZE_EXPAND_FILL
	_inner_box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_inner_box.mouse_filter = Control.MOUSE_FILTER_PASS
	body.add_child(_inner_box)
	_reparent_to(inner, _inner_box)
	inner.menu.set_ui(JSON.stringify({"tab": "own" if sub == "audio" else "volumes"}))
	inner.visible = true
	_place_inner()


func _place_inner() -> void:
	if _inner_box == null or not is_instance_valid(_inner_box) or inner.get_parent() != _inner_box:
		return
	var bs := _inner_box.size
	if bs.x < 10.0:
		return
	var s := minf(bs.x / 830.0, bs.y / (564.0 - INNER_CROP))
	inner.set_ui_scale(s)
	# the old panel's pager says "Page 1 of 1" on a one-page tab: nothing to show
	var lab = inner._controls.get("pager.label")
	var one: bool = lab is Label and (lab.text.ends_with("of 1"))
	for pid in ["pager.prev", "pager.label", "pager.next"]:
		var pc = inner._controls.get(pid)
		if pc != null:
			pc.visible = not one
	inner.position = Vector2(roundf((bs.x - 830.0 * s) / 2.0), -INNER_CROP * s)


func _page_advanced(body: VBoxContainer) -> void:
	var dbg := _button("Debug text:  " + ("On" if debug_text else "Off"), _toggle_debug, ROW, C_SEL if debug_text else C_TILE)
	body.add_child(dbg)
	if fit != null:
		var inf: Dictionary = fit.info()
		var cm := float(inf.get("height_cm", 0.0))
		if cm <= 0.0:
			cm = 160.0
		var row := HBoxContainer.new()
		row.add_theme_constant_override("separation", roundi(_k(10)))
		var l := _label("Eye height  %d cm" % roundi(cm), FONT)
		l.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		row.add_child(l)
		var dn := _button("-1", func(): _height(cm - 1.0))
		dn.size_flags_horizontal = Control.SIZE_SHRINK_END
		dn.custom_minimum_size = Vector2(_k(90), _k(ROW))
		row.add_child(dn)
		var up := _button("+1", func(): _height(cm + 1.0))
		up.size_flags_horizontal = Control.SIZE_SHRINK_END
		up.custom_minimum_size = Vector2(_k(90), _k(ROW))
		row.add_child(up)
		body.add_child(row)
		if bool(inf.get("can_measure", false)):
			body.add_child(_button("Measure me (stand tall, arms out)" if not bool(inf.get("measuring", false)) else "Measuring...", func(): fit.measure_now(), ROW))
	var sp := Control.new()
	sp.size_flags_vertical = Control.SIZE_EXPAND_FILL
	body.add_child(sp)
	body.add_child(_button("Quit Prim", func(): session.leave_and_quit(), ROW, C_MUTED))


func _go_join() -> void:
	mode = "quick"
	view_name = "join"
	_sig = ""
	_resize()
	mode_changed.emit()


func _go_quick() -> void:
	view_name = ""
	_sig = ""


func _go_tab(id: String) -> void:
	tab = id
	_sig = ""


func _go_sub(id: String) -> void:
	sub = id
	_sig = ""


func _toggle_debug() -> void:
	debug_text = not debug_text
	_sig = ""


func _height(cm: float) -> void:
	fit.set_height_cm(cm)
	_sig = ""


func _copy_invite() -> void:
	DisplayServer.clipboard_set(session.invite)
	_say("Invite copied.")

