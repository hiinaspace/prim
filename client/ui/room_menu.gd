extends CanvasLayer
## The game menu's shell, in the split players know from VRChat and ChilloutVR: Esc (or Tab) opens the
## Quick Menu, a small centred window of big one-press tiles (Mic, Invite a friend, Join a friend, Leave,
## and the pages); a page tile opens the Main Menu (tabs down the left: Room, Avatar, Worlds, Video,
## Settings, the Mic at the foot of the bar). Both are the same VoicePanel Controls bound to prim-view's
## tree (the tree says which menu it is); this script owns only the shell: the keys (Esc, Tab, V, F3),
## the dim backdrop behind the window, centering, and the mouse and movement rules while it is open.
##
## While open: the mouse is visible and free, the backdrop swallows clicks (nothing under the
## menu is hit), and DesktopMove stops reading keys (it checks the "menu_open" group), so typing
## a name or a link never walks the avatar into a wall. Closed: nothing of the menu is visible
## except the small hint line and the non-interactive mute indicator (see hud).
##
## On the desktop the Main Menu is about 76% of the screen's height (its own shape, 830 x 580, drawn at a
## scale that follows the window's height: the same text and rows grow with it); the Quick Menu is drawn
## at the same scale, so it is smaller. In the headset (a `rig` with `xr_active`) the same panel is drawn
## into a SubViewport on a quad (ui/vr_menu.gd): B/Y opens the Quick Menu on that hand, and there is no
## shade, no Esc line and no screen icon: the mute icon rides on the head.
##
## First run: alone in the room you start in, the Quick Menu opens once per install (a `menu-seen` marker
## beside the menu's settings), showing Join a friend and Invite a friend.
##
## Test hooks (the Controls tests and room_test drive): the Room page's controls by their old names.

signal opened(on: bool)

var session
var video # RoomVideo (media/room_video.gd), or null
var voice_panel # VoicePanel (ui/voice_panel.gd)
var rig = null # main.gd (xr_active, xr_origin, xr_camera, hand_nodes): set before setup, null in tests
var vr # VrMenu (ui/vr_menu.gd) in the headset, else null
var open := false
## The desktop window's share of the screen's height (and the widest share of its width).
const HEIGHT_SHARE := 0.76
const WIDTH_SHARE_MAX := 0.95
var _shade: ColorRect
var _hint: Label
var _hud_holder: Control
var _first := true
var _pv: ColorRect # the Avatars page's turntable, beside the window (only while the page is open)
var _pv_tex: TextureRect
const PREVIEW_SHARE := 0.42 # of the window's width
const PREVIEW_GAP := 0.012 # of the window's width


var settings_path := ""  # (tests point the saved settings elsewhere)
var view_override := Vector2.ZERO:  # (tests: a headless window is 64 x 64; this stands in for the window's size)
	set(v):
		view_override = v
		if voice_panel != null:
			voice_panel.hud.view_override = v
			_layout()


func setup(s, v = null, sock := "") -> void:
	session = s
	video = v
	layer = 10
	name = "RoomMenu"
	if rig != null and rig.xr_active:
		_setup_vr(sock)
		return
	_shade = ColorRect.new()
	_shade.name = "Shade"
	_shade.color = Color(0, 0, 0, 0.45)
	_shade.set_anchors_preset(Control.PRESET_FULL_RECT)
	_shade.mouse_filter = Control.MOUSE_FILTER_STOP
	_shade.visible = false
	add_child(_shade)
	voice_panel = preload("res://ui/voice_panel.gd").new()
	voice_panel.visible = false
	if settings_path != "":
		voice_panel.settings_path = settings_path
	add_child(voice_panel)
	voice_panel.setup(session, video, sock, "room")
	_layout()
	# The mute hint lives beside the menu, not in it: drawn with the menu closed, hidden while it
	# is open (the menu has the microphone toggle itself).
	_hud_holder = Control.new()
	_hud_holder.name = "HudHolder"
	_hud_holder.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_hud_holder.set_anchors_preset(Control.PRESET_FULL_RECT)
	add_child(_hud_holder)
	_hud_holder.add_child(voice_panel.hud)
	voice_panel.hud.view_override = view_override
	_hint = Label.new()
	_hint.name = "Hint"
	_hint.text = "Esc  menu"
	_hint.modulate = Color(1, 1, 1, 0.45)
	_hint.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_hint.set_anchors_preset(Control.PRESET_BOTTOM_RIGHT)
	_hint.grow_horizontal = Control.GROW_DIRECTION_BEGIN
	_hint.grow_vertical = Control.GROW_DIRECTION_BEGIN
	_hint.offset_right = -16
	_hint.offset_bottom = -12
	add_child(_hint)
	session.changed.connect(_session_changed)


## The headset's menu: the panel goes into a SubViewport on a quad, the mute icon onto the head.
func _setup_vr(sock: String) -> void:
	voice_panel = preload("res://ui/voice_panel.gd").new()
	voice_panel.visible = false
	voice_panel.vr_mode = true
	if settings_path != "":
		voice_panel.settings_path = settings_path
	voice_panel.setup(session, video, sock, "room")
	vr = preload("res://ui/vr_menu.gd").new()
	rig.xr_origin.add_child(vr)
	vr.setup(rig, voice_panel, self)
	voice_panel.hud.setup_head(rig.xr_camera)
	session.changed.connect(_session_changed)


## Desktop: the panel's size follows the window's height, centered. (The width is the panel's own
## shape; a very narrow window shrinks it to fit.)
func _layout() -> void:
	if vr != null or voice_panel == null:
		return
	var logical: Vector2 = voice_panel.logical_size
	if logical.x <= 0.0 or logical.y <= 0.0:
		return
	# one scale for both menus: the Main Menu's shape decides it
	var ref: Vector2 = voice_panel.ref_size if voice_panel.ref_size.x > 0.0 else logical
	var vp := view_size()
	if vp == Vector2.ZERO:
		return
	var pv := _preview_texture() != null
	# The window stays put and keeps its scale whatever the page: the tab bar never moves under the pointer. The
	# Avatar page's turntable takes the room to the window's right.
	voice_panel.set_ui_scale(minf(HEIGHT_SHARE * vp.y / ref.y, WIDTH_SHARE_MAX * vp.x / ref.x))
	voice_panel.position = ((vp - voice_panel.size) / 2.0).round()
	_place_preview(pv)


## The turntable's texture while the Avatars page has one, else null.
func _preview_texture() -> Texture2D:
	var a = voice_panel.avatars if voice_panel != null else null
	if a == null or a.preview == null or not open:
		return null
	return a.preview.texture()


func _place_preview(on: bool) -> void:
	if not on:
		if _pv != null: # freed with the page: nothing is kept for a page that is not open
			_pv.free()
			_pv = null
			_pv_tex = null
		return
	if _pv == null:
		_pv = ColorRect.new()
		_pv.name = "AvatarPreviewPanel"
		_pv.color = Color(0.16, 0.17, 0.20)
		_pv.mouse_filter = Control.MOUSE_FILTER_IGNORE
		_pv_tex = TextureRect.new()
		_pv_tex.name = "AvatarPreviewTexture"
		_pv_tex.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
		_pv_tex.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
		_pv_tex.mouse_filter = Control.MOUSE_FILTER_IGNORE
		_pv_tex.set_anchors_preset(Control.PRESET_FULL_RECT)
		_pv.add_child(_pv_tex)
		add_child(_pv)
	var w: float = voice_panel.size.x
	var x0: float = voice_panel.position.x + w * (1.0 + PREVIEW_GAP)
	var room_w: float = view_size().x - x0 - w * PREVIEW_GAP
	_pv.size = Vector2(clampf(room_w, 0.0, w * PREVIEW_SHARE), voice_panel.size.y)
	_pv.position = Vector2(x0, voice_panel.position.y)
	_pv.visible = _pv.size.x >= 80.0 # a window too narrow for it shows the list alone
	_pv_tex.texture = _preview_texture()


## The window's size in pixels (zero before the menu is in the tree).
func view_size() -> Vector2:
	if view_override != Vector2.ZERO:
		return view_override
	return get_viewport().get_visible_rect().size if get_viewport() != null else Vector2.ZERO


func _process(_dt: float) -> void:
	if open:
		_layout()


func _session_changed() -> void:
	# A client with no room has nothing to look at but this menu: open it once, on the Room page.
	if _first and session.phase in ["choose", "removed"]:
		_first = false
		set_open(true, "room")
	elif session.phase == "in_room":
		# First run, alone in the room you start in: the Quick Menu, whose two big tiles are Join a friend and Invite
		# a friend. Once per install, not per launch.
		if _first and bool(session.get("solo")) and session.members.size() <= 1 and not _seen_marker_exists():
			_write_seen_marker()
			_first = false
			set_open(true, "quick")
		_first = false


func _seen_marker() -> String:
	var base: String = voice_panel.settings_path.get_base_dir()
	return base.path_join("menu-seen")


func _seen_marker_exists() -> bool:
	return FileAccess.file_exists(_seen_marker())


func _write_seen_marker() -> void:
	var p := _seen_marker()
	if not p.begins_with("user://"):
		DirAccess.make_dir_recursive_absolute(p.get_base_dir())
	var f := FileAccess.open(p, FileAccess.WRITE)
	if f != null:
		f.store_string("1\n")
		f.close()


func _input(ev: InputEvent) -> void:
	if vr != null:
		return
	if ev is InputEventKey and ev.pressed and not ev.echo and _is_key(ev, KEY_ESCAPE):
		set_open(not open, "quick")
		get_viewport().set_input_as_handled()
	elif ev is InputEventKey and ev.pressed and not ev.echo and _is_key(ev, KEY_TAB) \
			and not (ev.ctrl_pressed or ev.alt_pressed or ev.meta_pressed or ev.shift_pressed):
		# Tab is the same as Esc, unless a text field has the keyboard
		var tf: Control = get_viewport().gui_get_focus_owner() if get_viewport() != null else null
		if tf is LineEdit or tf is TextEdit:
			return
		set_open(not open, "quick")
		get_viewport().set_input_as_handled()
	elif ev is InputEventKey and ev.pressed and not ev.echo and _is_key(ev, KEY_F3):
		voice_panel.toggle_debug_text() # the debug text in the room (also Settings > Advanced)
		get_viewport().set_input_as_handled()
	elif ev is InputEventKey and ev.pressed and not ev.echo and ev.physical_keycode == KEY_V \
			and not (ev.ctrl_pressed or ev.alt_pressed or ev.meta_pressed):
		# V toggles the microphone, as in Basis, unless a text field has the keyboard
		var f: Control = get_viewport().gui_get_focus_owner() if get_viewport() != null else null
		if f is LineEdit or f is TextEdit:
			return
		voice_panel.toggle_mic()
		get_viewport().set_input_as_handled()


## Esc, Tab and F3 are the same key on every layout: matched by the key it says (as a virtual keyboard sends it, wtype or
## a remote desktop) or by where it sits.
static func _is_key(ev: InputEventKey, k: Key) -> bool:
	return ev.physical_keycode == k or ev.keycode == k


## Open or close. `where`: "quick" (the Quick Menu: Esc, Tab, B/Y), "main" (the Main Menu where it was) or a page
## ("room", "own", ...). In the headset `side` is the hand whose button opened the Quick Menu ("" puts it ahead of
## the head).
func set_open(on: bool, where := "main", side := "") -> void:
	if on and not open:
		voice_panel.show_menu(where)
		if vr != null:
			vr.quick_side = side
	if on == open and voice_panel.visible == on:
		return
	open = on
	voice_panel.visible = on
	if vr != null:
		vr.set_open(on)
		voice_panel.hud.suppressed = on
		opened.emit(on)
		return
	_shade.visible = on
	if not on and _pv != null:
		_place_preview(false)
	_hint.visible = not on
	_hud_holder.visible = not on
	if on:
		_layout()
		add_to_group("menu_open")
		Input.mouse_mode = Input.MOUSE_MODE_VISIBLE
	else:
		remove_from_group("menu_open")
		var f := get_viewport().gui_get_focus_owner()
		if f != null:
			f.release_focus()
	opened.emit(on)


func is_open() -> bool:
	return open


## The mute hint, a Control (ui/mute_hud.gd) for tests to read.
func hud():
	return voice_panel.hud


## True when something of the menu (the window or its shade) is on screen. The hint line and
## the indicator are not the menu.
func menu_visible() -> bool:
	return voice_panel.visible or (_shade != null and _shade.visible)


## The window's rectangle in the viewport, for the "centered" check.
func window_rect() -> Rect2:
	return Rect2(voice_panel.global_position, voice_panel.size)


func _ctl(id: String):
	return voice_panel._controls.get(id)


# Compatibility names the old HUD had (room_test drives these). Null while the Room page is
# not the page showing, as before for a control not in the current phase.
var name_edit: LineEdit:
	get: return _ctl("room.name")
var name_button: Button:
	get: return _ctl("room.setname")
var host_button: Button:
	get: return _ctl("room.host")
var token_edit: LineEdit:
	get: return _ctl("room.token")
var paste_button: Button:
	get: return _ctl("room.paste")
var join_button: Button:
	get: return _ctl("room.join")
var cancel_button: Button:
	get: return _ctl("room.cancel")
var invite_button: Button:
	get: return _ctl("room.invite")
var invite_edit: LineEdit:
	get: return _ctl("room.invitetext")
var copy_button: Button:
	get: return _ctl("room.copy")
var leave_button: Button:
	get: return _ctl("room.leave")
var quit_button: Button:
	get: return _ctl("room.quit")
