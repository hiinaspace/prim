extends CanvasLayer
## The desktop game menu: one centered, opaque window with pages (Room, Your voice, Volumes,
## Theater), shown and hidden with Esc. It is the same VoicePanel Controls bound to prim-view's
## tree as before; this script owns only the shell: the Esc key, the dim backdrop behind the
## window, centering, and the mouse and movement rules while it is open.
##
## While open: the mouse is visible and free, the backdrop swallows clicks (nothing under the
## menu is hit), and DesktopMove stops reading keys (it checks the "menu_open" group), so typing
## a name or a link never walks the avatar into a wall. Closed: nothing of the menu is visible
## except the small hint line and the non-interactive mute indicator (see hud).
##
## On the desktop the window is about 76% of the screen's height and 63% of its width at 16:9 (the
## panel's own shape, 830 x 564, drawn at a scale that follows the window's height: the same text
## and rows grow with it). In the headset (a `rig` with `xr_active`) the same panel is drawn into a
## SubViewport on a quad in the room (ui/vr_menu.gd), opened with the left B/Y button, and there is
## no shade, no Esc line and no screen icon: the mute icon rides on the head.
##
## Test hooks (the Controls tests and room_test drive): the Room page's controls by their old names.

signal opened(on: bool)

var session
var video # RoomVideo (media/room_video.gd), or null
var voice_panel # VoicePanel (ui/voice_panel.gd)
var rig = null # main.gd (xr_active, xr_origin, xr_camera, hand_nodes): set before setup, null in tests
var vr # VrMenu (ui/vr_menu.gd) in the headset, else null
var open := false
## Menu sketch A (ui/menu_a.gd): a Quick Menu and a Main Menu in place of the old pages. main.gd sets it before setup;
## PRIM_MENU=classic keeps the old window.
var style_a := false
var _chip: Label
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
	voice_panel = _new_panel()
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
	_hint.text = "Esc  menu" if not style_a else "Esc  quick menu"
	_hint.modulate = Color(1, 1, 1, 0.45)
	_hint.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_hint.set_anchors_preset(Control.PRESET_BOTTOM_RIGHT)
	_hint.grow_horizontal = Control.GROW_DIRECTION_BEGIN
	_hint.grow_vertical = Control.GROW_DIRECTION_BEGIN
	_hint.offset_right = -16
	_hint.offset_bottom = -12
	add_child(_hint)
	if style_a:
		# the microphone is always visible: a chip bottom-left, red when muted, green when live
		_chip = Label.new()
		_chip.name = "MicChip"
		_chip.mouse_filter = Control.MOUSE_FILTER_IGNORE
		_chip.set_anchors_preset(Control.PRESET_BOTTOM_LEFT)
		_chip.grow_vertical = Control.GROW_DIRECTION_BEGIN
		_chip.offset_left = 16
		_chip.offset_bottom = -12
		add_child(_chip)
	session.changed.connect(_session_changed)


## The headset's menu: the panel goes into a SubViewport on a quad, the mute icon onto the head.
func _new_panel():
	return preload("res://ui/menu_a.gd").new() if style_a else preload("res://ui/voice_panel.gd").new()


func _setup_vr(sock: String) -> void:
	voice_panel = _new_panel()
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
	var sref = voice_panel.get("scale_ref")
	var scale_logical: Vector2 = sref if sref != null else logical
	if logical.x <= 0.0 or logical.y <= 0.0:
		return
	var vp := view_size()
	if vp == Vector2.ZERO:
		return
	var pv := _preview_texture() != null
	var wide := 1.0 + (PREVIEW_SHARE + PREVIEW_GAP if pv else 0.0) # the window and, when it is there, the turntable
	var share := 0.52 if style_a and voice_panel.mode == "quick" else HEIGHT_SHARE
	voice_panel.set_ui_scale(minf(share * vp.y / scale_logical.y, WIDTH_SHARE_MAX * vp.x / (scale_logical.x * wide)))
	var pair_w: float = voice_panel.size.x * wide
	voice_panel.position = Vector2((vp.x - pair_w) / 2.0, (vp.y - voice_panel.size.y) / 2.0).round()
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
	_pv.size = Vector2(w * PREVIEW_SHARE, voice_panel.size.y)
	_pv.position = Vector2(voice_panel.position.x + w * (1.0 + PREVIEW_GAP), voice_panel.position.y)
	_pv_tex.texture = _preview_texture()


## The window's size in pixels (zero before the menu is in the tree).
func view_size() -> Vector2:
	if view_override != Vector2.ZERO:
		return view_override
	return get_viewport().get_visible_rect().size if get_viewport() != null else Vector2.ZERO


func _process(_dt: float) -> void:
	if open:
		_layout()
	if _chip != null:
		var ms: String = voice_panel.mic_state()
		_chip.text = {"live": "V   Mic live", "muted": "V   Mic muted", "off": "Mic off"}[ms]
		var sb := StyleBoxFlat.new()
		sb.bg_color = {"live": Color(0.14, 0.40, 0.25, 0.85), "muted": Color(0.52, 0.16, 0.16, 0.85), "off": Color(0.2, 0.2, 0.2, 0.7)}[ms]
		sb.set_corner_radius_all(8)
		sb.content_margin_left = 12
		sb.content_margin_right = 12
		sb.content_margin_top = 6
		sb.content_margin_bottom = 6
		_chip.add_theme_stylebox_override("normal", sb)
		_chip.visible = not open


func _session_changed() -> void:
	# A client with no room has nothing to look at but this menu: open it once, on the Room page.
	if _first and session.phase in ["choose", "removed"]:
		_first = false
		set_open(true)
	elif style_a and _first and session.phase == "in_room" and session.members.size() <= 1 and vr == null:
		# first run, alone: the Quick Menu opens once, with Join a friend and Invite a friend
		_first = false
		set_open(true)
	elif session.phase == "in_room":
		_first = false


func _input(ev: InputEvent) -> void:
	if vr != null:
		return
	if ev is InputEventKey and ev.pressed and not ev.echo and ev.physical_keycode == KEY_TAB and style_a:
		var tf: Control = get_viewport().gui_get_focus_owner() if get_viewport() != null else null
		if not (tf is LineEdit or tf is TextEdit):
			set_open(not open)
			get_viewport().set_input_as_handled()
	elif ev is InputEventKey and ev.pressed and not ev.echo and ev.physical_keycode == KEY_ESCAPE:
		set_open(not open)
		get_viewport().set_input_as_handled()
	elif ev is InputEventKey and ev.pressed and not ev.echo and ev.physical_keycode == KEY_V \
			and not (ev.ctrl_pressed or ev.alt_pressed or ev.meta_pressed):
		# V toggles the microphone, as in Basis, unless a text field has the keyboard
		var f: Control = get_viewport().gui_get_focus_owner() if get_viewport() != null else null
		if f is LineEdit or f is TextEdit:
			return
		voice_panel.toggle_mic()
		get_viewport().set_input_as_handled()


func set_open(on: bool) -> void:
	if on == open and voice_panel.visible == on:
		return
	if on and style_a and not open:
		voice_panel.show_page("quick")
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
