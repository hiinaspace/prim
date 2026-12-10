extends Node3D
## The keyboard for the headset menu's text fields: a second panel in the room, just below the menu,
## tilted to face the head, drawn into its own SubViewport and driven by the same laser and trigger
## code as the menu (ui/vr_menu.gd owns the pointer; this node owns the keys and the text).
##
## It edits a copy of the field's text and shows it on a line at the top, large, with a caret.
## Nothing reaches the field until Enter; Cancel, closing the menu, or the page changing under
## it drops the edit, so the field never holds half-typed text. Enter emits `committed`; the menu
## hands the text to the panel, which sends it down the same path the desktop field's own text
## signal takes (voice_panel.gd `_field_changed`), so validation and the view-model have one source.
##
## Layout: the main block of an ordinary ANSI (US) PC keyboard, key for key and in the usual
## sizes and stagger, so it can be typed by position:
##   ` 1 2 3 4 5 6 7 8 9 0 - =  [Backspace 2]
##   [Tab 1.5] q w e r t y u i o p [ ] [\ 1.5]
##   [Caps 1.75] a s d f g h j k l ; ' [Enter 2.25]
##   [Shift 2.25] z x c v b n m , . / [Shift 2.75]                    [Up]
##   (Ctrl Super Alt: blank)  [Space 6.25]  (AltGr Super Menu Ctrl: blank)   [Left][Down][Right]
## The number and punctuation keys show the shifted character above the plain one; Shift (either
## key) is one-shot: the next character is the shifted one, then it lets go. Caps is a lock for
## letters. Every character a link or a name needs is on this one layer (the symbols are the
## shifted ones), so there is no symbols page. Beside the main block, where a full keyboard has
## its Insert/Home/PgUp cluster, sit the keys of this panel that a keyboard does not have: Copy,
## Paste, Clear, Cancel. Left and Right move the caret, Up and Down jump to the start and the end
## of the line (a single-line field has no other use for them). Tab does nothing in a single line;
## it is drawn dim so the rows keep their places.
## Backspace on an empty line does nothing; held for half a second it repeats ten times a second,
## and stops the moment the laser leaves the key. It removes a whole character with its accents
## and joined emoji (not every grapheme cluster: the common marks, joiners, selectors and skin
## tones) before the caret. Paste inserts the first non-empty line of the system clipboard (and says
## so when it left others out); Copy puts the whole line on it. The text has no length limit:
## opening a value and pressing Enter never changes it.
##
## Size: the panel is 0.86 m wide and a key is 54 of its 1105 units, 4.2 cm, with 0.3 cm between
## keys (the smallest key target is above 4 cm).
##
## The arrangement follows the main block of a standard PC keyboard (the one the headset overlay
## WayVR draws, which S types on), as data in this file's own format; no code or file is copied.
## The idea of a laser-driven key grid with shift, backspace, copy and paste follows godot-xr-tools'
## virtual keyboard (MIT) and Basis's keyboard panel in behaviour only; the code is ours.

signal committed(field_id: String, text: String)
signal cancelled(field_id: String)

const Body := preload("res://avatar/body.gd")
const UNIT := 58.0 # one key's pitch, layout units
const GAP := 4.0 # between keys
const LEFT := 16.0 # margin at the sides
const COLS := 18.5 # 15 for the main block, 0.5 gap, 3 for the arrow cluster
const ROWS_TOP := 70.0
const LOGICAL := Vector2(COLS * UNIT + 2.0 * LEFT, ROWS_TOP + 5.0 * UNIT + 14.0) # the panel in layout units
const WIDTH_M := 0.86
const PX_PER_UNIT := 2.0
const LINE_FONT := 26 # the text line, layout units
const KEY_FONT := 22
const KEY_FONT_SMALL := 17 # two-line captions (shifted over plain)
const HINT_FONT := 13
const REPEAT_DELAY := 0.5 # held backspace
const REPEAT_EVERY := 0.1
const CARET := "|"

# A key is [id] (one unit wide, its own caption), [id, caption] or [id, caption, width in units].
# An id of one character types itself (and is that key's plain character); a gap has the id "".
const GAPK := ""
const ROWS := [
	[["`"], ["1"], ["2"], ["3"], ["4"], ["5"], ["6"], ["7"], ["8"], ["9"], ["0"], ["-"], ["="], ["back", "<<", 2.0],
		["", "", 0.5], ["copy", "Copy", 1.5], ["paste", "Paste", 1.5]],
	[["tab", "Tab", 1.5], ["q"], ["w"], ["e"], ["r"], ["t"], ["y"], ["u"], ["i"], ["o"], ["p"], ["["], ["]"], ["\\", "\\", 1.5],
		["", "", 0.5], ["clear", "Clear", 3.0]],
	[["caps", "Caps", 1.75], ["a"], ["s"], ["d"], ["f"], ["g"], ["h"], ["j"], ["k"], ["l"], [";"], ["'"], ["enter", "Enter", 2.25],
		["", "", 0.5], ["cancel", "Cancel", 3.0]],
	[["shift", "Shift", 2.25], ["z"], ["x"], ["c"], ["v"], ["b"], ["n"], ["m"], [","], ["."], ["/"], ["shift_r", "Shift", 2.75],
		["", "", 1.5], ["up", "^"]],
	[["", "", 3.75], ["space", "Space", 6.25], ["", "", 5.0], ["", "", 0.5], ["left", "<"], ["down", "v"], ["right", ">"]],
]
# the character a key types with Shift
const SHIFTED := {"`": "~", "1": "!", "2": "@", "3": "#", "4": "$", "5": "%", "6": "^", "7": "&", "8": "*", "9": "(", "0": ")",
	"-": "_", "=": "+", "[": "{", "]": "}", "\\": "|", ";": ":", "'": "\"", ",": "<", ".": ">", "/": "?"}

var open := false
var field_id := ""
var buffer := ""
var caret := 0 # index into `buffer` the next character goes to
var shift := false
var caps := false
var viewport: SubViewport
var quad: MeshInstance3D
## The system clipboard (tests replace these where the display server has none).
var clip_get := func() -> String:
	return DisplayServer.clipboard_get() if DisplayServer.has_feature(DisplayServer.FEATURE_CLIPBOARD) else ""
var clip_set := func(t: String) -> void:
	if DisplayServer.has_feature(DisplayServer.FEATURE_CLIPBOARD):
		DisplayServer.clipboard_set(t)

var _panel: Control
var _line: Label
var _hint: Label
var _keys := {} # id -> Button
var _notice_text := ""
var _hint_base := ""
var _held := false # backspace is down
var _held_for := 0.0
var _next_repeat := REPEAT_DELAY
var _repeated := false


func setup() -> void:
	name = "VrKeyboard"
	viewport = SubViewport.new()
	viewport.name = "KeyboardViewport"
	viewport.size = Vector2i(roundi(LOGICAL.x * PX_PER_UNIT), roundi(LOGICAL.y * PX_PER_UNIT))
	viewport.transparent_bg = false
	viewport.disable_3d = true
	viewport.gui_embed_subwindows = true
	viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	add_child(viewport)
	_build()
	var q := QuadMesh.new()
	q.size = Vector2(WIDTH_M, WIDTH_M * LOGICAL.y / LOGICAL.x)
	quad = MeshInstance3D.new()
	quad.name = "KeyboardQuad"
	quad.mesh = q
	var m := StandardMaterial3D.new()
	m.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	m.albedo_texture = viewport.get_texture()
	m.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR
	m.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA
	m.no_depth_test = true # like the menu: a wall nearer than the panel cannot hide what the laser clicks
	m.render_priority = 10
	quad.material_override = m
	quad.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	quad.layers = Body.NO_MIRROR # not in a mirror
	quad.visible = false
	add_child(quad)


func _k(v: float) -> float:
	return v * PX_PER_UNIT


func _flat(c: Color, border := Color(0, 0, 0, 0)) -> StyleBoxFlat:
	var sb := StyleBoxFlat.new()
	sb.bg_color = c
	sb.set_corner_radius_all(roundi(_k(6)))
	if border.a > 0.0:
		sb.set_border_width_all(roundi(_k(1.5)))
		sb.border_color = border
	return sb


func _build() -> void:
	_panel = Panel.new()
	_panel.name = "Keyboard"
	_panel.size = Vector2(viewport.size)
	_panel.add_theme_stylebox_override("panel", _flat(Color(0.075, 0.085, 0.11)))
	viewport.add_child(_panel)
	# the line being edited: a hint (the field's name) at the left, the text and caret to its right
	var line_w := COLS * UNIT - GAP
	var box := Panel.new()
	box.name = "LineBox"
	box.position = Vector2(_k(LEFT), _k(8))
	box.size = Vector2(_k(line_w), _k(54))
	box.add_theme_stylebox_override("panel", _flat(Color(0.03, 0.035, 0.05), Color(0.35, 0.5, 0.75)))
	_panel.add_child(box)
	_hint = Label.new()
	_hint.name = "Hint"
	_hint.position = Vector2(_k(10), 0)
	_hint.size = Vector2(_k(150), _k(54))
	_hint.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	_hint.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	_hint.clip_text = true
	_hint.add_theme_font_size_override("font_size", roundi(_k(HINT_FONT)))
	_hint.add_theme_color_override("font_color", Color(0.6, 0.68, 0.8))
	_hint.mouse_filter = Control.MOUSE_FILTER_IGNORE
	box.add_child(_hint)
	_line = Label.new()
	_line.name = "Line"
	_line.position = Vector2(_k(170), 0)
	_line.size = Vector2(_k(line_w - 180), _k(54))
	_line.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	_line.clip_text = true
	_line.add_theme_font_size_override("font_size", roundi(_k(LINE_FONT)))
	_line.mouse_filter = Control.MOUSE_FILTER_IGNORE
	box.add_child(_line)
	for r in ROWS.size():
		var x := LEFT
		for spec in ROWS[r]:
			var id: String = spec[0]
			var w: float = spec[2] if spec.size() > 2 else 1.0
			if id != GAPK:
				_panel.add_child(_make_key(id, spec, x, r, w))
			x += w * UNIT
	_refresh()


func _make_key(id: String, spec: Array, x: float, r: int, w: float) -> Button:
	var b := Button.new()
	b.name = "Key_" + _key_name(id)
	b.focus_mode = Control.FOCUS_NONE
	b.position = Vector2(_k(x), _k(ROWS_TOP + r * UNIT))
	b.size = Vector2(_k(w * UNIT - GAP), _k(UNIT - GAP))
	b.add_theme_font_size_override("font_size", roundi(_k(KEY_FONT_SMALL if SHIFTED.has(id) else KEY_FONT)))
	b.add_theme_stylebox_override("normal", _flat(Color(0.17, 0.19, 0.25)))
	b.add_theme_stylebox_override("hover", _flat(Color(0.26, 0.31, 0.42)))
	b.add_theme_stylebox_override("pressed", _flat(Color(0.35, 0.5, 0.8)))
	b.add_theme_stylebox_override("focus", StyleBoxEmpty.new())
	b.text = spec[1] if spec.size() > 1 else id
	match id:
		"enter":
			b.add_theme_stylebox_override("normal", _flat(Color(0.14, 0.4, 0.28)))
			b.add_theme_stylebox_override("hover", _flat(Color(0.2, 0.55, 0.38)))
		"cancel":
			b.add_theme_stylebox_override("normal", _flat(Color(0.4, 0.17, 0.17)))
			b.add_theme_stylebox_override("hover", _flat(Color(0.55, 0.24, 0.24)))
		"tab":
			b.add_theme_stylebox_override("normal", _flat(Color(0.12, 0.13, 0.17)))
			b.add_theme_color_override("font_color", Color(0.5, 0.53, 0.6))
	b.pressed.connect(_pressed.bind(id))
	if id == "back":
		b.button_down.connect(func():
			_held = true
			_held_for = 0.0
			_next_repeat = REPEAT_DELAY
			_repeated = false)
		b.button_up.connect(func(): _held = false)
	_keys[id] = b
	return b


static func _key_name(id: String) -> String:
	# node names cannot hold every symbol
	return id if id.length() > 1 else "c%d" % id.unicode_at(0)


## Open on `id`, editing a copy of `text`; `hint` is the field's name. The caret starts at the end.
func open_for(id: String, hint: String, text: String) -> void:
	field_id = id
	buffer = text
	caret = buffer.length()
	shift = false
	caps = false
	_held = false
	_hint_base = hint
	_notice_text = ""
	open = true
	quad.visible = true
	viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	_refresh()


## Close without committing: the edit is dropped.
func close() -> void:
	if not open:
		return
	open = false
	_held = false
	quad.visible = false
	viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	var was := field_id
	field_id = ""
	buffer = ""
	caret = 0
	shift = false
	caps = false
	cancelled.emit(was)


## The Cancel key: the same as `close`.
func cancel() -> void:
	close()


func commit() -> void:
	if not open:
		return
	var id := field_id
	var text := buffer
	open = false
	_held = false
	quad.visible = false
	viewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
	field_id = ""
	buffer = ""
	caret = 0
	shift = false
	caps = false
	committed.emit(id, text)


func _pressed(id: String) -> void:
	if not open:
		return
	_notice_text = ""
	match id:
		"back":
			if _repeated:
				_repeated = false # the repeats already did the work
			else:
				_delete()
		"clear":
			buffer = ""
			caret = 0
		"paste":
			var lines := str(clip_get.call()).replace("\r\n", "\n").replace("\r", "\n").split("\n")
			var kept := 0
			var first := ""
			for l in lines:
				var t: String = l.replace("\t", " ").strip_edges()
				if t != "":
					kept += 1
					if first == "":
						first = t
			_insert(first)
			if kept > 1:
				_notice_text = "Pasted the first line only"
		"copy":
			clip_set.call(buffer)
		"shift", "shift_r":
			shift = not shift
		"caps":
			caps = not caps
		"tab":
			pass # no use in a single line
		"left":
			_step(-1)
		"right":
			_step(1)
		"up":
			caret = 0
		"down":
			caret = buffer.length()
		"space":
			_insert(" ")
		"cancel":
			cancel()
			return
		"enter":
			commit()
			return
		_:
			_insert(typed(id))
			shift = false
	_refresh()


## What the one-character key `id` types now (Shift gives the shifted character; Caps and Shift
## together give a lower-case letter).
func typed(id: String) -> String:
	if SHIFTED.has(id):
		return SHIFTED[id] if shift else id
	var up := id.to_upper()
	if up == id: # not a letter
		return id
	return up if shift != caps else id


func _insert(s: String) -> void:
	buffer = buffer.left(caret) + s + buffer.substr(caret)
	caret += s.length()


## The caret one character left (-1) or right (1), over a mark or joiner with what it is attached to.
func _step(dir: int) -> void:
	if dir < 0:
		caret = maxi(0, caret - 1)
		while caret > 0 and (_is_mark(buffer.unicode_at(caret)) or buffer.unicode_at(caret - 1) == 0x200D):
			caret -= 1
	else:
		caret = mini(buffer.length(), caret + 1)
		while caret < buffer.length() and (_is_mark(buffer.unicode_at(caret)) or buffer.unicode_at(caret - 1) == 0x200D):
			caret += 1


func _delete() -> void:
	if caret == 0:
		return
	var head := buffer.left(caret)
	var tail := buffer.substr(caret)
	var cp := head.unicode_at(head.length() - 1)
	head = head.left(-1)
	# a mark or a joiner goes with what it is attached to, and so does what a joiner joined
	while head.length() > 0 and (_is_mark(cp) or head.unicode_at(head.length() - 1) == 0x200D):
		cp = head.unicode_at(head.length() - 1)
		head = head.left(-1)
	buffer = head + tail
	caret = head.length()
	_refresh()


static func _is_mark(cp: int) -> bool:
	return (cp >= 0x300 and cp <= 0x36F) or (cp >= 0x1AB0 and cp <= 0x1AFF) or (cp >= 0x1DC0 and cp <= 0x1DFF) \
		or (cp >= 0x20D0 and cp <= 0x20FF) or (cp >= 0xFE00 and cp <= 0xFE0F) or cp == 0x200D \
		or (cp >= 0x1F3FB and cp <= 0x1F3FF) or (cp >= 0xE0020 and cp <= 0xE007F)


## Advance the held-backspace repeat by `dt` seconds (the frame loop calls it).
func tick(dt: float) -> void:
	if not open or not _held:
		return
	_held_for += dt
	while _held_for >= _next_repeat:
		_delete()
		_repeated = true
		_next_repeat += REPEAT_EVERY


func _process(dt: float) -> void:
	tick(dt)


func _refresh() -> void:
	if _line == null:
		return
	_line.text = _fit(line_text())
	_hint.text = _notice_text if _notice_text != "" else _hint_base
	for id in _keys:
		if id.length() == 1:
			_keys[id].text = _caption(id)
	var lit := _flat(Color(0.35, 0.5, 0.8))
	var plain := _flat(Color(0.17, 0.19, 0.25))
	for s in ["shift", "shift_r"]:
		_keys[s].add_theme_stylebox_override("normal", lit if shift else plain)
	_keys["caps"].add_theme_stylebox_override("normal", lit if caps else plain)


## The caption drawn on a one-character key: a letter in the case it will type, any other key
## with its shifted character above its plain one.
func _caption(id: String) -> String:
	if SHIFTED.has(id):
		return "%s\n%s" % [SHIFTED[id], id]
	return typed(id)


## The caption on a key now (capitals while Shift or Caps is on; a symbol key shows what it will type).
func key_label(id: String) -> String:
	return typed(id) if id.length() == 1 else str(_keys[id].text)


## The text and its caret, as typed (before it is cut to the line's width).
func line_text() -> String:
	return buffer.left(caret) + CARET + buffer.substr(caret)


func hint_text() -> String:
	return _hint.text if _hint != null else ""


## The line's glyph size in texture pixels.
func line_font_px() -> int:
	return roundi(_k(LINE_FONT))


## When the text up to the caret is longer than the line, its end (where the caret is) stays in
## view. A binary search over the tail: a handful of measurements however long the text is.
func _fit(s: String) -> String:
	var after := s.substr(mini(caret + 1, s.length())) # what follows the caret: the label clips it
	s = s.left(mini(caret + 1, s.length()))
	var font := _line.get_theme_default_font()
	var size := _line.get_theme_font_size("font_size")
	var room := _line.size.x
	if font == null:
		return s.right(200) + after
	var lo := maxi(0, s.length() - 400) # (no line shows more than that)
	if lo == 0 and font.get_string_size(s, HORIZONTAL_ALIGNMENT_LEFT, -1, size).x <= room:
		return s + after
	var hi := s.length() - 1 # the caret always stays
	while lo < hi:
		var mid := (lo + hi) / 2
		if font.get_string_size("..." + s.substr(mid), HORIZONTAL_ALIGNMENT_LEFT, -1, size).x <= room:
			hi = mid
		else:
			lo = mid + 1
	return "..." + s.substr(lo) + after


## What the line label really holds now, and whether it fits its box (so is not clipped).
func rendered_line() -> String:
	return _line.text


func line_fits() -> bool:
	var font := _line.get_theme_default_font()
	return font == null or font.get_string_size(_line.text, HORIZONTAL_ALIGNMENT_LEFT, -1, _line.get_theme_font_size("font_size")).x <= _line.size.x


## True while Del is held down on the key (it repeats then).
func holding() -> bool:
	return _held


## The router tells the keyboard, every frame, where the owning hand's ray is on this panel
## (OUTSIDE-like off-panel coordinates when it is not on it): a held Del lets go the moment the
## ray is off the key.
func hold_check(px: Vector2) -> void:
	if not _held:
		return
	var c: Control = _keys["back"]
	if not Rect2(c.position, c.size).has_point(px):
		_held = false


# ---- for the pointer and the tests -----------------------------------------------------------

func key_ids() -> Array:
	return _keys.keys()


func key_control(id: String) -> Control:
	return _keys.get(id)


## The key ids to press, in order, to type the character `ch` ([] when this layout cannot).
func keys_for(ch: String) -> Array:
	if ch == " ":
		return ["space"]
	if _keys.has(ch) and ch.length() == 1 and ch.to_lower() == ch:
		return [ch]
	if ch.length() == 1 and ch.to_lower() != ch and _keys.has(ch.to_lower()):
		return ["shift", ch.to_lower()]
	for base in SHIFTED:
		if SHIFTED[base] == ch:
			return ["shift", base]
	return []


## A key's size in metres in the room.
func key_world_size(id: String) -> Vector2:
	var c: Control = key_control(id)
	var q: Vector2 = (quad.mesh as QuadMesh).size
	return Vector2(c.size.x / viewport.size.x * q.x, c.size.y / viewport.size.y * q.y)
