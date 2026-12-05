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
## Test hooks (the Controls tests and room_test drive): the Room page's controls by their old names.

signal opened(on: bool)

var session
var video # RoomVideo (media/room_video.gd), or null
var voice_panel # VoicePanel (ui/voice_panel.gd)
var open := false
var _shade: ColorRect
var _hint: Label
var _hud_holder: Control
var _first := true


var settings_path := ""  # (tests point the saved settings elsewhere)


func setup(s, v = null, sock := "") -> void:
	session = s
	video = v
	layer = 10
	name = "RoomMenu"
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
	var sz: Vector2 = voice_panel.custom_minimum_size
	voice_panel.set_anchors_preset(Control.PRESET_CENTER)
	voice_panel.offset_left = -sz.x / 2.0
	voice_panel.offset_right = sz.x / 2.0
	voice_panel.offset_top = -sz.y / 2.0
	voice_panel.offset_bottom = sz.y / 2.0
	voice_panel.grow_horizontal = Control.GROW_DIRECTION_BOTH
	voice_panel.grow_vertical = Control.GROW_DIRECTION_BOTH
	# The mute hint lives beside the menu, not in it: drawn with the menu closed, hidden while it
	# is open (the menu has the microphone toggle itself).
	_hud_holder = Control.new()
	_hud_holder.name = "HudHolder"
	_hud_holder.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_hud_holder.set_anchors_preset(Control.PRESET_FULL_RECT)
	add_child(_hud_holder)
	_hud_holder.add_child(voice_panel.hud)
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


func _session_changed() -> void:
	# A client with no room has nothing to look at but this menu: open it once, on the Room page.
	if _first and session.phase in ["choose", "removed"]:
		_first = false
		set_open(true)
	elif session.phase == "in_room":
		_first = false


func _input(ev: InputEvent) -> void:
	if ev is InputEventKey and ev.pressed and not ev.echo and ev.physical_keycode == KEY_ESCAPE:
		set_open(not open)
		get_viewport().set_input_as_handled()


func set_open(on: bool) -> void:
	if on == open and voice_panel.visible == on:
		return
	open = on
	_shade.visible = on
	voice_panel.visible = on
	_hint.visible = not on
	_hud_holder.visible = not on
	if on:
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
	return _shade.visible or voice_panel.visible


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
