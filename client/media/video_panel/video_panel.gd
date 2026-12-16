extends Control
## The separated video control panel: URL, play/pause, scrub bar with time, title, volume, and a queue.
##
## Laid out after VizVid's separated controls (docs/VIDEO_PANEL.md has the measurements and every place
## this differs): a wide bar with transport, a URL/status/time field, volume and a thin scrub bar along
## its bottom edge, and a queue panel above it. One logical unit is one millimetre on the quad
## (panel_host.gd), so the sizes below are the sizes of the thing in the room at scale 1.
##
## It talks to the film only through the `video` object it is given (RoomVideo, media/room_video.gd, or a
## stand-in in the tests): `load_source`, `toggle`, `play`, `seek_to`, `position_s`, `duration_s`,
## `is_paused`, `current_source`, `last_report`, `status_text`, `available`, `set_media_volume`, and the
## signals `changed` and `ended(token, source)`. The queue (playlist.gd) lives here and is local to this client.
##
## Input is plain Control input. On the desktop the host forwards the mouse and keys into this Control's
## viewport; in the headset VrMenu's pointer does (ui/vr_menu.gd), and the URL field asks for the headset
## keyboard (`edit_requested`) instead of taking keys.

signal edit_requested(id: String, label: String, text: String)

const Playlist := preload("res://media/video_panel/playlist.gd")
const LOGICAL := Vector2(2000, 1090)
const BAR_RECT := Rect2(0, 940, 2000, 150)
const LIST_RECT := Rect2(0, 0, 2000, 920)
const ROW_H := 110.0
const FONT := 44 # queue rows: 4.4 cm at the default width (VizVid's rows are 3.2 cm)
const FONT_PATH := "res://media/video_panel/fonts/Comfortaa-Regular.ttf"

# VizVid's default skin colours (measured off its prefabs), our shapes and icons.
const C_BODY := Color("37424f")
const C_WELL := Color(0.031, 0.051, 0.047, 0.6)
const C_WELL_DEEP := Color("080d0c")
const C_ACCENT := Color("87e2e5")
const C_TEXT := Color.WHITE
const C_DIM := Color(1, 1, 1, 0.5)
const C_ERR := Color("ff9a8f")
const C_HOVER := Color(1, 1, 1, 0.14)
const C_PRESS := Color(1, 1, 1, 0.26)

var video
var playlist = Playlist.new()
## True in the headset: the URL field is read-only and asks for the keyboard.
var vr_mode := false:
	set(v):
		vr_mode = v
		if _url != null:
			_url.editable = not v
			_url.focus_mode = Control.FOCUS_NONE if v else Control.FOCUS_ALL
var now_ms := 0 # test hook: set to a value > 0 to freeze the panel's clock

var _c := {} # name -> Control, for tests and the host
var _url: LineEdit
var _status: Label
var _title: Label
var _time: Label
var _popup: Control
var _scroll: ScrollContainer
var _rows: VBoxContainer
var _empty: Label
var _count: Label
var _seek
var _vol
var _last_ended_token := -1
var _loaded_url := "" # the address this panel last asked the room to play
var _loaded_at := 0
var _token_before := -1 # the film's load counter when we asked
var _loaded_token := -1 # the load counter our request became; -1 until the room has loaded it
var _msg := ""
var _msg_until := 0
var _vol_pct := 100.0
var _muted_from := -1.0
var _dirty := true
var _sig := ""
var _seek_sent_ms := 0
var _hold_note := ""


# ---- small drawn controls ------------------------------------------------------------------

## A flat icon button: the glyph is drawn here (no image files), hover and press tint a rounded well.
class Icon:
	extends Button
	var kind := "play"
	var tone := Color.WHITE
	var well := false # a resting dark well behind the glyph, like VizVid's reload and queue buttons
	var radius := 14.0

	func _init() -> void:
		flat = true
		focus_mode = Control.FOCUS_NONE
		for s in ["normal", "hover", "pressed", "disabled", "focus"]:
			add_theme_stylebox_override(s, StyleBoxEmpty.new())

	func _ready() -> void:
		mouse_entered.connect(queue_redraw)
		mouse_exited.connect(queue_redraw)
		button_down.connect(queue_redraw)
		button_up.connect(queue_redraw)

	func _draw() -> void:
		var r := Rect2(Vector2.ZERO, size)
		var bg := Color(0, 0, 0, 0)
		if well:
			bg = Color(0.031, 0.051, 0.047, 0.6)
		if not disabled and button_pressed:
			bg = Color(1, 1, 1, 0.26)
		elif not disabled and is_hovered():
			bg = Color(1, 1, 1, 0.14) if not well else Color(0.2, 0.26, 0.28, 0.95)
		if bg.a > 0.0:
			var sb := StyleBoxFlat.new()
			sb.bg_color = bg
			sb.set_corner_radius_all(int(radius))
			draw_style_box(sb, r)
		var c := tone
		if disabled:
			c = Color(tone.r, tone.g, tone.b, 0.28)
		var s := minf(size.x, size.y) * 0.42
		var m := size / 2.0
		_glyph(m, s, c)

	func _glyph(m: Vector2, s: float, c: Color) -> void:
		var w := maxf(s * 0.12, 3.0)
		match kind:
			"play":
				draw_colored_polygon(PackedVector2Array([m + Vector2(-0.5, -0.8) * s, m + Vector2(0.85, 0) * s, m + Vector2(-0.5, 0.8) * s]), c)
			"pause":
				draw_rect(Rect2(m + Vector2(-0.62, -0.8) * s, Vector2(0.44, 1.6) * s), c)
				draw_rect(Rect2(m + Vector2(0.18, -0.8) * s, Vector2(0.44, 1.6) * s), c)
			"next":
				draw_colored_polygon(PackedVector2Array([m + Vector2(-0.85, -0.7) * s, m + Vector2(0.0, 0) * s, m + Vector2(-0.85, 0.7) * s]), c)
				draw_colored_polygon(PackedVector2Array([m + Vector2(0.0, -0.7) * s, m + Vector2(0.85, 0) * s, m + Vector2(0.0, 0.7) * s]), c)
			"prev":
				draw_colored_polygon(PackedVector2Array([m + Vector2(0.85, -0.7) * s, m + Vector2(0.0, 0) * s, m + Vector2(0.85, 0.7) * s]), c)
				draw_colored_polygon(PackedVector2Array([m + Vector2(0.0, -0.7) * s, m + Vector2(-0.85, 0) * s, m + Vector2(0.0, 0.7) * s]), c)
			"vol", "mute":
				draw_colored_polygon(PackedVector2Array([m + Vector2(-0.9, -0.3) * s, m + Vector2(-0.45, -0.3) * s, m + Vector2(0.1, -0.8) * s,
					m + Vector2(0.1, 0.8) * s, m + Vector2(-0.45, 0.3) * s, m + Vector2(-0.9, 0.3) * s]), c)
				if kind == "vol":
					draw_arc(m + Vector2(0.1, 0) * s, 0.55 * s, -0.7, 0.7, 12, c, w)
					draw_arc(m + Vector2(0.1, 0) * s, 0.95 * s, -0.7, 0.7, 14, c, w)
				else:
					draw_line(m + Vector2(0.4, -0.4) * s, m + Vector2(1.0, 0.4) * s, c, w)
					draw_line(m + Vector2(1.0, -0.4) * s, m + Vector2(0.4, 0.4) * s, c, w)
			"close":
				draw_line(m + Vector2(-0.6, -0.6) * s, m + Vector2(0.6, 0.6) * s, c, w * 1.2)
				draw_line(m + Vector2(0.6, -0.6) * s, m + Vector2(-0.6, 0.6) * s, c, w * 1.2)
			"up":
				draw_polyline(PackedVector2Array([m + Vector2(-0.7, 0.35) * s, m + Vector2(0, -0.35) * s, m + Vector2(0.7, 0.35) * s]), c, w * 1.2)
			"down":
				draw_polyline(PackedVector2Array([m + Vector2(-0.7, -0.35) * s, m + Vector2(0, 0.35) * s, m + Vector2(0.7, -0.35) * s]), c, w * 1.2)
			"enqueue":
				for i in 3:
					draw_line(m + Vector2(-0.9, -0.6 + i * 0.6) * s, m + Vector2(0.3 if i < 2 else 0.9, -0.6 + i * 0.6) * s, c, w)
				draw_line(m + Vector2(0.6, -0.3) * s, m + Vector2(0.6, 0.3) * s, c, w)
				draw_line(m + Vector2(0.3, 0.0) * s, m + Vector2(0.9, 0.0) * s, c, w)
			"playnext":
				draw_colored_polygon(PackedVector2Array([m + Vector2(-0.9, -0.7) * s, m + Vector2(-0.1, -0.2) * s, m + Vector2(-0.9, 0.3) * s]), c)
				draw_line(m + Vector2(0.2, -0.7) * s, m + Vector2(0.2, 0.3) * s, c, w)
				draw_line(m + Vector2(0.2, 0.3) * s, m + Vector2(0.9, 0.3) * s, c, w)
				draw_line(m + Vector2(-0.9, 0.8) * s, m + Vector2(0.9, 0.8) * s, c, w)
			"repeat", "repeat1":
				draw_arc(m, 0.62 * s, 0.35, PI - 0.35, 12, c, w)
				draw_arc(m, 0.62 * s, PI + 0.35, TAU - 0.35, 12, c, w)
				draw_colored_polygon(PackedVector2Array([m + Vector2(0.8, -0.3) * s, m + Vector2(0.4, -0.6) * s, m + Vector2(0.95, -0.75) * s]), c)
				draw_colored_polygon(PackedVector2Array([m + Vector2(-0.8, 0.3) * s, m + Vector2(-0.4, 0.6) * s, m + Vector2(-0.95, 0.75) * s]), c)
				if kind == "repeat1":
					draw_line(m + Vector2(-0.12, -0.18) * s, m + Vector2(0.06, -0.3) * s, c, w)
					draw_line(m + Vector2(0.06, -0.3) * s, m + Vector2(0.06, 0.3) * s, c, w)
			"shuffle":
				draw_polyline(PackedVector2Array([m + Vector2(-0.9, -0.5) * s, m + Vector2(-0.2, -0.5) * s, m + Vector2(0.3, 0.5) * s, m + Vector2(0.75, 0.5) * s]), c, w)
				draw_polyline(PackedVector2Array([m + Vector2(-0.9, 0.5) * s, m + Vector2(-0.2, 0.5) * s, m + Vector2(0.3, -0.5) * s, m + Vector2(0.75, -0.5) * s]), c, w)
				draw_colored_polygon(PackedVector2Array([m + Vector2(0.7, 0.2) * s, m + Vector2(1.0, 0.5) * s, m + Vector2(0.7, 0.8) * s]), c)
				draw_colored_polygon(PackedVector2Array([m + Vector2(0.7, -0.8) * s, m + Vector2(1.0, -0.5) * s, m + Vector2(0.7, -0.2) * s]), c)
			"copy":
				draw_rect(Rect2(m + Vector2(-0.35, -0.8) * s, Vector2(1.15, 1.2) * s), c, false, w)
				draw_rect(Rect2(m + Vector2(-0.8, -0.35) * s, Vector2(1.15, 1.2) * s), Color(0.031, 0.051, 0.047, 1.0))
				draw_rect(Rect2(m + Vector2(-0.8, -0.35) * s, Vector2(1.15, 1.2) * s), c, false, w)
			"clear":
				draw_rect(Rect2(m + Vector2(-0.6, -0.45) * s, Vector2(1.2, 1.3) * s), c, false, w)
				draw_line(m + Vector2(-0.85, -0.6) * s, m + Vector2(0.85, -0.6) * s, c, w)
				draw_line(m + Vector2(-0.25, -0.85) * s, m + Vector2(0.25, -0.85) * s, c, w)


## A seek or volume bar: click anywhere on it to jump there, drag to scrub. The drawn track is thinner than the
## hit area (the control is taller than the line), so a laser does not need a 2 cm aim.
class Bar:
	extends Control
	signal scrubbed(v: float, final: bool)
	var value := 0.0
	var enabled := true
	var kind := "seek" # "seek": a thin line along the bar's bottom, "volume": a rounded well with a fill
	var dragging := false
	var track := 20.0

	func _gui_input(e: InputEvent) -> void:
		if not enabled:
			return
		if e is InputEventMouseButton and e.button_index == MOUSE_BUTTON_LEFT:
			if e.pressed:
				dragging = true
				_set_from(e.position.x, false)
			elif dragging:
				dragging = false
				_set_from(e.position.x, true)
			accept_event()
		elif e is InputEventMouseMotion and dragging:
			_set_from(e.position.x, false)
			accept_event()

	func _set_from(x: float, final: bool) -> void:
		value = clampf(x / maxf(size.x, 1.0), 0.0, 1.0)
		queue_redraw()
		scrubbed.emit(value, final)

	func set_value_external(v: float) -> void:
		if not dragging:
			value = clampf(v, 0.0, 1.0)
			queue_redraw()

	func _draw() -> void:
		if kind == "volume":
			var r := Rect2(0, 0, size.x, size.y)
			var sb := StyleBoxFlat.new()
			sb.bg_color = Color(0.031, 0.051, 0.047, 0.6)
			sb.set_corner_radius_all(int(size.y / 2.0))
			draw_style_box(sb, r)
			var fill := StyleBoxFlat.new()
			fill.bg_color = Color("87e2e5") if enabled else Color(1, 1, 1, 0.3)
			fill.set_corner_radius_all(int(size.y / 2.0))
			var w := maxf(size.y, size.x * value)
			draw_style_box(fill, Rect2(0, 0, w, size.y))
		else:
			var y := size.y - track
			draw_rect(Rect2(0, y, size.x, track), Color("080d0c"))
			if value > 0.0:
				draw_rect(Rect2(0, y, size.x * value, track), Color("87e2e5") if enabled else Color(0.53, 0.89, 0.9, 0.35))
			if dragging or (enabled and get_viewport() != null and get_viewport().gui_get_hovered_control() == self):
				var hx := size.x * value
				draw_rect(Rect2(hx - 5, y - 6, 10, track + 12), Color.WHITE)


# ---- build -----------------------------------------------------------------------------------

func _init() -> void:
	name = "VideoPanel"
	size = LOGICAL
	custom_minimum_size = LOGICAL
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	var f = load(FONT_PATH) # Comfortaa (OFL), as VizVid's own skin; the system fallback covers what it lacks (CJK, symbols)
	if f is Font:
		var fv := FontVariation.new()
		fv.base_font = f
		fv.fallbacks = [ThemeDB.fallback_font]
		var th := Theme.new()
		th.default_font = fv
		theme = th


func setup(v) -> void:
	video = v
	_build()
	vr_mode = vr_mode # the field's editability follows (set before the field existed)
	if video != null:
		if video.has_signal("ended"):
			video.ended.connect(_on_ended)
		if video.has_signal("changed"):
			video.changed.connect(func(): _dirty = true)
		var i := AudioServer.get_bus_index("Media")
		if i >= 0:
			_vol_pct = clampf(db_to_linear(AudioServer.get_bus_volume_db(i)) * 100.0, 0.0, 100.0)
	playlist.changed.connect(func(): _rebuild_rows(); _dirty = true)
	_rebuild_rows()
	refresh()


func _sb(color: Color, radius: int, border := Color(0, 0, 0, 0), bw := 0) -> StyleBoxFlat:
	var s := StyleBoxFlat.new()
	s.bg_color = color
	s.set_corner_radius_all(radius)
	if bw > 0:
		s.border_color = border
		s.set_border_width_all(bw)
	return s


func _pad(sb: StyleBoxFlat, left: float) -> StyleBoxFlat:
	sb.content_margin_left = left
	return sb


func _label(txt: String, size_px: int, color := C_TEXT, align := HORIZONTAL_ALIGNMENT_LEFT) -> Label:
	var l := Label.new()
	l.text = txt
	l.add_theme_font_size_override("font_size", size_px)
	l.add_theme_color_override("font_color", color)
	l.horizontal_alignment = align
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	l.mouse_filter = Control.MOUSE_FILTER_IGNORE
	l.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	l.clip_text = true
	return l


func _icon(id: String, kind: String, rect: Rect2, tone := C_TEXT, well := false) -> Icon:
	var b := Icon.new()
	b.name = id
	b.kind = kind
	b.tone = tone
	b.well = well
	b.position = rect.position
	b.size = rect.size
	_c[id] = b
	return b


func _build() -> void:
	# ---- the queue panel (above the bar, left) ----
	var list := Panel.new()
	list.name = "QueuePanel"
	list.position = LIST_RECT.position
	list.size = LIST_RECT.size
	list.add_theme_stylebox_override("panel", _sb(C_BODY, 40))
	add_child(list)
	_c["queue_panel"] = list
	var head := _label("Queue", 48, C_TEXT)
	head.position = Vector2(50, 20)
	head.size = Vector2(240, 80)
	list.add_child(head)
	_count = _label("", 30, C_ACCENT)
	_count.position = Vector2(300, 20)
	_count.size = Vector2(110, 80)
	list.add_child(_count)
	var hx := LIST_RECT.size.x - 40.0 - 80.0
	var ic: Icon
	ic = _icon("clear", "clear", Rect2(hx, 20, 80, 80), C_TEXT, true)
	ic.pressed.connect(_on_clear)
	list.add_child(ic)
	ic = _icon("shuffle", "shuffle", Rect2(hx - 90, 20, 80, 80), C_TEXT, true)
	ic.pressed.connect(func(): playlist.shuffle = not playlist.shuffle; _dirty = true)
	list.add_child(ic)
	ic = _icon("repeat", "repeat", Rect2(hx - 180, 20, 80, 80), C_TEXT, true)
	ic.pressed.connect(func(): playlist.repeat = (playlist.repeat + 1) % 3; _dirty = true)
	list.add_child(ic)
	ic = _icon("scroll_down", "down", Rect2(hx - 270, 20, 80, 80), C_TEXT, true)
	ic.pressed.connect(func(): _page(1))
	list.add_child(ic)
	ic = _icon("scroll_up", "up", Rect2(hx - 360, 20, 80, 80), C_TEXT, true)
	ic.pressed.connect(func(): _page(-1))
	list.add_child(ic)
	_scroll = ScrollContainer.new()
	_scroll.name = "QueueScroll"
	_scroll.position = Vector2(30, 120)
	_scroll.size = Vector2(1940, 770)
	_scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	_scroll.vertical_scroll_mode = ScrollContainer.SCROLL_MODE_SHOW_ALWAYS
	var vb := _scroll.get_v_scroll_bar()
	vb.custom_minimum_size.x = 36
	vb.add_theme_stylebox_override("scroll", _sb(C_WELL, 18))
	vb.add_theme_stylebox_override("scroll_focus", _sb(C_WELL, 18))
	vb.add_theme_stylebox_override("grabber", _sb(C_ACCENT, 18))
	vb.add_theme_stylebox_override("grabber_highlight", _sb(C_TEXT, 18))
	vb.add_theme_stylebox_override("grabber_pressed", _sb(C_TEXT, 18))
	list.add_child(_scroll)
	_rows = VBoxContainer.new()
	_rows.name = "QueueRows"
	_rows.add_theme_constant_override("separation", 8)
	_rows.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_scroll.add_child(_rows)
	_empty = _label("Nothing queued. Paste or type a link below.", 40, C_DIM, HORIZONTAL_ALIGNMENT_CENTER)
	_empty.position = Vector2(300, 330)
	_empty.size = Vector2(1400, 120)
	_empty.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	_empty.clip_text = false
	list.add_child(_empty)
	_c["empty"] = _empty

	# ---- the bar ----
	var bar := Panel.new()
	bar.name = "Bar"
	bar.position = BAR_RECT.position
	bar.size = BAR_RECT.size
	bar.add_theme_stylebox_override("panel", _sb(C_BODY, 30))
	add_child(bar)
	_c["bar"] = bar
	ic = _icon("prev", "prev", Rect2(30, 20, 70, 70))
	ic.pressed.connect(_on_prev)
	bar.add_child(ic)
	ic = _icon("play", "play", Rect2(110, 20, 70, 70), C_ACCENT)
	ic.pressed.connect(_on_play_pause)
	bar.add_child(ic)
	ic = _icon("next", "next", Rect2(190, 20, 100, 70))
	ic.pressed.connect(_on_next)
	bar.add_child(ic)
	var badge := _label("", 24, C_WELL_DEEP, HORIZONTAL_ALIGNMENT_CENTER)
	badge.name = "NextCount"
	badge.position = Vector2(252, 14)
	badge.size = Vector2(40, 34)
	badge.add_theme_stylebox_override("normal", _sb(C_TEXT, 8))
	badge.visible = false
	bar.add_child(badge)
	_c["next_count"] = badge

	# the URL / status / time well
	var well := Panel.new()
	well.name = "UrlWell"
	well.position = Vector2(310, 20)
	well.size = Vector2(1070, 70)
	well.add_theme_stylebox_override("panel", _sb(C_WELL, 16))
	well.mouse_filter = Control.MOUSE_FILTER_IGNORE
	bar.add_child(well)
	_url = LineEdit.new()
	_url.name = "UrlInput"
	_url.position = Vector2(310, 20)
	_url.size = Vector2(1070, 70)
	_url.placeholder_text = "Paste or type a link…"
	_url.add_theme_font_size_override("font_size", 28)
	_url.add_theme_color_override("font_color", C_ACCENT)
	_url.add_theme_color_override("font_placeholder_color", C_DIM)
	_url.add_theme_color_override("caret_color", C_TEXT)
	for s in ["normal", "focus", "read_only"]:
		_url.add_theme_stylebox_override(s, _sb(Color(0, 0, 0, 0), 16))
	var pad := _url.get_theme_stylebox("normal") as StyleBoxFlat
	for s in ["normal", "focus", "read_only"]:
		var sb: StyleBoxFlat = _url.get_theme_stylebox(s)
		sb.content_margin_left = 24
		sb.content_margin_right = 24
	_url.add_theme_stylebox_override("focus", _sb(Color(1, 1, 1, 0.06), 16, C_ACCENT, 3))
	_url.clip_contents = true
	_url.text_changed.connect(func(_t): _dirty = true)
	_url.text_submitted.connect(_on_url_submitted)
	_url.gui_input.connect(_url_gui_input)
	bar.add_child(_url)
	_c["url"] = _url
	_status = _label("", 32, C_ACCENT, HORIZONTAL_ALIGNMENT_CENTER)
	_status.position = Vector2(330, 20)
	_status.size = Vector2(1030, 70)
	bar.add_child(_status)
	_title = _label("", 34, C_TEXT)
	_title.position = Vector2(330, 20)
	_title.size = Vector2(640, 70)
	bar.add_child(_title)
	_time = _label("", 34, C_TEXT, HORIZONTAL_ALIGNMENT_RIGHT)
	_time.position = Vector2(990, 20)
	_time.size = Vector2(370, 70)
	bar.add_child(_time)
	_c["status"] = _status
	_c["title"] = _title
	_c["time"] = _time

	ic = _icon("mute", "vol", Rect2(1410, 20, 70, 70), C_ACCENT)
	ic.pressed.connect(_on_mute)
	bar.add_child(ic)
	_vol = Bar.new()
	_vol.name = "Volume"
	_vol.kind = "volume"
	_vol.position = Vector2(1490, 20)
	_vol.size = Vector2(470, 70)
	_vol.value = _vol_pct / 100.0
	_vol.scrubbed.connect(_on_volume)
	bar.add_child(_vol)
	_c["volume"] = _vol
	_seek = Bar.new()
	_seek.name = "Seek"
	_seek.kind = "seek"
	_seek.position = Vector2(20, 100)
	_seek.size = Vector2(1960, 44)
	_seek.enabled = false
	_seek.scrubbed.connect(_on_seek)
	bar.add_child(_seek)
	_c["seek"] = _seek

	# ---- the confirm popup over the URL well ----
	_popup = Panel.new()
	_popup.name = "UrlPopup"
	_popup.position = Vector2(310, 770)
	_popup.size = Vector2(1070, 150)
	_popup.add_theme_stylebox_override("panel", _sb(C_BODY, 30))
	_popup.visible = false
	add_child(_popup)
	_c["popup"] = _popup
	var cap := _label("", 26, C_DIM, HORIZONTAL_ALIGNMENT_LEFT)
	cap.position = Vector2(30, 6)
	cap.size = Vector2(900, 36)
	_popup.add_child(cap)
	_c["popup_caption"] = cap
	var defs := [["popup_play", "play", "Play now", 30.0], ["popup_next", "playnext", "Play next", 300.0], ["popup_add", "enqueue", "Add to queue", 570.0]]
	for d in defs:
		var b := Button.new()
		b.name = d[0]
		b.text = d[2]
		b.position = Vector2(d[3], 46)
		b.size = Vector2(250, 84)
		b.focus_mode = Control.FOCUS_NONE
		b.alignment = HORIZONTAL_ALIGNMENT_LEFT
		b.add_theme_font_size_override("font_size", 28)
		b.add_theme_color_override("font_color", C_WELL_DEEP)
		b.add_theme_color_override("font_hover_color", C_WELL_DEEP)
		b.add_theme_color_override("font_pressed_color", C_WELL_DEEP)
		b.add_theme_stylebox_override("normal", _pad(_sb(C_ACCENT, 18), 84))
		b.add_theme_stylebox_override("hover", _pad(_sb(Color("b4f0f2"), 18), 84))
		b.add_theme_stylebox_override("pressed", _pad(_sb(Color("5fc4c8"), 18), 84))
		b.add_theme_stylebox_override("focus", StyleBoxEmpty.new())
		var gl := Icon.new()
		gl.kind = d[1]
		gl.tone = C_WELL_DEEP
		gl.position = Vector2(14, 12)
		gl.size = Vector2(60, 60)
		gl.mouse_filter = Control.MOUSE_FILTER_IGNORE
		b.add_child(gl)
		_popup.add_child(b)
		_c[d[0]] = b
	_c["popup_play"].pressed.connect(func(): _commit(0))
	_c["popup_next"].pressed.connect(func(): _commit(1))
	_c["popup_add"].pressed.connect(func(): _commit(2))
	ic = _icon("popup_close", "close", Rect2(1010 - 50, 6, 70, 70), C_TEXT)
	ic.pressed.connect(_clear_url)
	_popup.add_child(ic)


func ctl(id: String) -> Control:
	return _c.get(id)


# ---- the URL field -------------------------------------------------------------------------------

func _url_gui_input(e: InputEvent) -> void:
	# In the headset the field is read-only: a completed click on it asks for the keyboard (the same press-arm,
	# release-fire rule the menu's fields use, ui/voice_panel.gd).
	if vr_mode and e is InputEventMouseButton and e.button_index == MOUSE_BUTTON_LEFT:
		if e.pressed:
			_url.set_meta("armed", true)
		elif _url.get_meta("armed", false):
			_url.set_meta("armed", false)
			if Rect2(Vector2.ZERO, _url.size).has_point(e.position):
				edit_requested.emit("video.url", "Link", _url.text)


## The headset keyboard's Enter: the text goes into the field and the three choices appear (VizVid does not play
## on Enter either; the button you press says what happens).
func commit_field(id: String, text: String) -> bool:
	if id != "video.url":
		return false
	_url.text = text
	_dirty = true
	refresh()
	return true


func url_text() -> String:
	return _url.text


func set_url_text(t: String) -> void:
	_url.text = t
	_dirty = true


func _clear_url() -> void:
	_url.text = ""
	_url.release_focus()
	_dirty = true
	refresh()


## 0 play now, 1 play next, 2 add to the end. When nothing is playing, "next" and "add" play at once.
func _commit(how: int) -> void:
	var url := _url.text.strip_edges()
	if url == "":
		return
	var idle := _is_idle()
	var title := Playlist.title_for(url)
	var id: int = playlist.add_next(url, title) if how < 2 else playlist.add(url, title)
	if id == 0:
		_say("The queue is full (%d). Remove something first." % Playlist.MAX_ENTRIES if playlist.is_full() else "Nothing to add.")
		return
	if how == 0 or idle:
		_play_index(_index_of(id))
	_clear_url()


func _index_of(id: int) -> int:
	for i in playlist.entries.size():
		if playlist.entries[i].id == id:
			return i
	return -1


## Desktop Enter: add the link; it plays at once when nothing is playing (VizVid's "Will play instantly" / "Will be enqueued").
func _on_url_submitted(t: String) -> void:
	if t.strip_edges() != "":
		_commit(2)


## Nothing is playing and nothing is about to: a new link plays now instead of waiting.
func _is_idle() -> bool:
	if video == null or not video.available:
		return false
	var src: String = video.current_source
	if _loaded_url != "" and src != _loaded_url and Time.get_ticks_msec() - _loaded_at < 6000:
		return false # our own load is still on its way through the room
	if src == "":
		return true
	return str(video.last_report.get("state", "")) == "ended" and playlist.next_index() < 0


# ---- the buttons -----------------------------------------------------------------------------------

func _play_index(i: int) -> void:
	var e: Dictionary = playlist.play_at(i)
	if e.is_empty():
		return
	_start(e.url)


func _start(url: String) -> void:
	_loaded_url = url
	_loaded_at = Time.get_ticks_msec()
	_loaded_token = -1
	_token_before = video.token if video != null else -1
	if video != null:
		video.load_source(url)
	_adopt_token()
	_dirty = true


## Our request has become a load once the room's film shows our address under a new load number. That number is what
## makes this client "the one that started the film": a peer that loads the same address afterwards gets a new number
## here too (a second queue then does not also advance at the end; see _on_ended).
func _adopt_token() -> void:
	if video == null or _loaded_token >= 0 or _loaded_url == "":
		return
	if video.current_source == _loaded_url and video.token != _token_before:
		_loaded_token = video.token


func _on_play_pause() -> void:
	if video == null:
		return
	var rs: String = str(video.last_report.get("state", ""))
	if video.current_source == "":
		# nothing loaded: play the first waiting entry, if any
		var i := playlist.next_index()
		if i < 0 and playlist.size() > 0:
			i = 0
		if i >= 0:
			_play_index(i)
		return
	if rs == "ended":
		video.seek_to(0.0)
		video.play()
		return
	video.toggle()


func _on_next() -> void:
	var e: Dictionary = playlist.skip()
	if e.is_empty():
		_say("End of the queue.")
		return
	_start(e.url)


func _on_prev() -> void:
	if video != null and video.position_s() > 3.0 or playlist.current <= 0:
		if video != null and video.current_source != "":
			video.seek_to(0.0)
		return
	var e: Dictionary = playlist.previous()
	if not e.is_empty():
		_start(e.url)


func _on_seek(v: float, final: bool) -> void:
	if video == null:
		return
	var d: float = video.duration_s()
	if d <= 0.0:
		return
	var t := Time.get_ticks_msec()
	# a drag sends the position at most every 250 ms, and always the last one on release
	if final or t - _seek_sent_ms >= 250:
		_seek_sent_ms = t
		video.seek_to(v * d)


func _on_volume(v: float, _final: bool) -> void:
	_vol_pct = v * 100.0
	_muted_from = -1.0
	if video != null:
		video.set_media_volume(_vol_pct)
	_dirty = true


func _on_mute() -> void:
	if _muted_from < 0.0:
		_muted_from = maxf(_vol_pct, 5.0)
		_vol_pct = 0.0
	else:
		_vol_pct = _muted_from
		_muted_from = -1.0
	_vol.set_value_external(_vol_pct / 100.0)
	if video != null:
		video.set_media_volume(_vol_pct)
	_dirty = true


func _on_clear() -> void:
	playlist.clear()


func _page(dir: int) -> void:
	_scroll.scroll_vertical = maxi(0, _scroll.scroll_vertical + dir * int((ROW_H + 8.0) * 5))


func _say(t: String) -> void:
	_msg = t
	_msg_until = Time.get_ticks_msec() + 4000
	_dirty = true


# ---- the queue panel -------------------------------------------------------------------------------

func _rebuild_rows() -> void:
	if _rows == null:
		return
	var keep := _scroll.scroll_vertical
	for c in _rows.get_children():
		_rows.remove_child(c)
		c.queue_free()
	var n: int = playlist.size()
	_empty.visible = n == 0
	for i in n:
		_rows.add_child(_make_row(i))
	_count.text = "" if n == 0 else str(n)
	_scroll.set_deferred("scroll_vertical", keep)


func _make_row(i: int) -> Control:
	var e: Dictionary = playlist.entries[i]
	var playing: bool = i == playlist.current
	var played: bool = playlist.current >= 0 and i < playlist.current
	var row := Control.new()
	row.name = "Row%d" % i
	row.custom_minimum_size = Vector2(0, ROW_H)
	row.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var RW := 1900.0 # the row's width: the scroll area less its bar
	var BTN := 88.0
	var GAP := 8.0
	var bx := RW - (4.0 * BTN + 3.0 * GAP)
	var main := Button.new()
	main.name = "RowMain"
	main.focus_mode = Control.FOCUS_NONE
	main.alignment = HORIZONTAL_ALIGNMENT_LEFT
	main.clip_text = true
	main.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	main.text = "%s%d    %s" % ["▶ " if playing else "", i + 1, Playlist.title_for(e.url, e.title)]
	main.add_theme_font_size_override("font_size", FONT)
	var tc := C_TEXT if playing else (C_DIM if played else C_ACCENT)
	for s in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
		main.add_theme_color_override(s, tc)
	var base := Color(0.53, 0.89, 0.9, 0.26) if playing else C_WELL
	main.add_theme_stylebox_override("normal", _pad(_sb(base, 55, C_ACCENT if playing else Color(0, 0, 0, 0), 4 if playing else 0), 36))
	main.add_theme_stylebox_override("hover", _pad(_sb(base.lightened(0.18), 55, C_ACCENT if playing else Color(0, 0, 0, 0), 4 if playing else 0), 36))
	main.add_theme_stylebox_override("pressed", _pad(_sb(base.lightened(0.3), 55), 36))
	main.add_theme_stylebox_override("focus", StyleBoxEmpty.new())
	main.position = Vector2(0, 0)
	main.size = Vector2(bx - 16.0, ROW_H)
	main.set_meta("index", i)
	main.pressed.connect(func(): _play_index(_index_of(e.id)))
	row.add_child(main)
	_c["row%d" % i] = main
	var cp := _icon("copy%d" % i, "copy", Rect2(bx, 11, BTN, BTN), C_TEXT, true)
	cp.pressed.connect(func():
		DisplayServer.clipboard_set(e.url)
		_say("Link copied."))
	row.add_child(cp)
	var up := _icon("up%d" % i, "up", Rect2(bx + (BTN + GAP), 11, BTN, BTN), C_TEXT, true)
	up.disabled = i == 0
	up.pressed.connect(func(): playlist.move(_index_of(e.id), -1))
	row.add_child(up)
	var dn := _icon("down%d" % i, "down", Rect2(bx + 2.0 * (BTN + GAP), 11, BTN, BTN), C_TEXT, true)
	dn.disabled = i == playlist.size() - 1
	dn.pressed.connect(func(): playlist.move(_index_of(e.id), 1))
	row.add_child(dn)
	var del := _icon("del%d" % i, "close", Rect2(bx + 3.0 * (BTN + GAP), 11, BTN, BTN), C_TEXT, true)
	del.pressed.connect(func(): playlist.remove(_index_of(e.id)))
	row.add_child(del)
	return row


# ---- state -> look -----------------------------------------------------------------------------------

func _on_ended(token: int, source: String) -> void:
	# The room's file finished. Only the client that started this entry moves on (the queue is local: a second
	# client's own queue must not also load a "next" and fight over the shared screen).
	if token == _last_ended_token:
		return
	_last_ended_token = token
	if playlist.current < 0 or playlist.current >= playlist.size():
		return
	if playlist.entries[playlist.current].url != source or _loaded_url != source or (token != _loaded_token and str(video.get("fault")) != "advance_any"):
		return
	var e: Dictionary = playlist.advance()
	if not e.is_empty():
		_start(e.url)


func _process(_dt: float) -> void:
	_adopt_token()
	_detach_if_taken_over()
	refresh()


## Somebody else loaded something into the room: this queue no longer holds the playing entry.
func _detach_if_taken_over() -> void:
	if video == null or playlist.current < 0 or playlist.current >= playlist.size():
		return
	var src: String = video.current_source
	if src == "" or src == playlist.entries[playlist.current].url:
		return
	if _loaded_url == playlist.entries[playlist.current].url and Time.get_ticks_msec() - _loaded_at < 6000:
		return # our own load has not come back through the room yet
	playlist.detach()


func fmt_time(s: float) -> String:
	var t := maxi(int(s), 0)
	return "%02d:%02d:%02d" % [t / 3600, (t / 60) % 60, t % 60]


## The one place the panel's picture is decided from the film's state.
func refresh() -> void:
	if video == null or _status == null:
		return
	var avail: bool = video.available
	var src: String = video.current_source if avail else ""
	var rs: String = str(video.last_report.get("state", "")) if avail else ""
	var pos: float = video.position_s() if avail else 0.0
	var dur: float = video.duration_s() if avail else 0.0
	var typing := _url.text != "" or (_url.has_focus() and not vr_mode)
	var mode := "idle"
	if not avail:
		mode = "unavailable"
	elif src == "":
		mode = "idle"
	elif rs == "loading" or rs == "":
		mode = "loading"
	elif rs == "error":
		mode = "error"
	elif dur <= 0.0:
		mode = "live"
	elif rs == "ended":
		mode = "ended"
	elif video.is_paused():
		mode = "paused"
	else:
		mode = "playing"
	if rs == "buffering" and mode == "playing":
		mode = "buffering"
	var msg_on := Time.get_ticks_msec() < _msg_until
	var sig := "%s|%s|%s|%d|%d|%d|%s|%s|%d|%d|%d|%d|%s|%s" % [mode, src, rs, int(pos), int(dur), playlist.current, typing, msg_on, int(_vol_pct), playlist.repeat, int(playlist.shuffle), playlist.pending_count(), _url.text, str(video.status_text) if video != null else ""]
	if mode in ["playing", "paused", "buffering"] and dur > 0.0:
		_seek.set_value_external(clampf(pos / dur, 0.0, 1.0))
	if sig == _sig:
		return
	_sig = sig
	var ptxt := ""
	# --- status line and the time well
	_status.visible = false
	_title.visible = false
	_time.visible = false
	var tone := C_ACCENT
	match mode:
		"unavailable":
			ptxt = str(video.status_text) if video != null else "No video here."
			tone = C_ERR
		"idle":
			ptxt = "Nothing playing"
		"loading":
			ptxt = "Loading…"
		"error":
			ptxt = "Could not play this link."
			var st := str(video.status_text)
			var o := st.find("(")
			if o >= 0 and st.ends_with(")"):
				ptxt += " " + st.substr(o + 1, st.length() - o - 2) # the player's own reason, e.g. "Connection dropped; reloading (1/6)"
			tone = C_ERR
		_:
			pass
	if msg_on:
		ptxt = _msg
		tone = C_ACCENT
	if mode in ["playing", "paused", "buffering", "ended", "live"] and not msg_on:
		var cur := _current_title(src)
		_title.text = cur
		_title.add_theme_color_override("font_color", C_TEXT if mode != "paused" else C_DIM)
		_title.visible = true
		_time.visible = true
		if mode == "live":
			_time.text = "LIVE"
			_time.add_theme_color_override("font_color", C_ERR)
		else:
			_time.text = "%s | %s" % [fmt_time(pos), fmt_time(dur)]
			_time.add_theme_color_override("font_color", C_TEXT)
			if mode == "buffering":
				_time.text = "Buffering… " + _time.text
			elif mode == "ended":
				_time.text = "Ended | " + fmt_time(dur)
	else:
		_status.text = ptxt
		_status.add_theme_color_override("font_color", tone)
		_status.visible = not typing
	# --- when typing the well shows the field, nothing over it
	if typing:
		_title.visible = false
		_time.visible = false
		_status.visible = false
	_url.add_theme_color_override("font_color", C_ACCENT if typing else Color(0, 0, 0, 0))
	_url.placeholder_text = "" if _title.visible else "Paste or type a link…" # the title sits over the field's well
	# --- buttons
	var play: Icon = _c.play
	var can_play: bool = avail and (src != "" and rs != "loading" and rs != "error" and mode != "live" or playlist.size() > 0 and src == "")
	play.disabled = not can_play
	play.kind = "pause" if mode in ["playing", "buffering"] else "play"
	var nx: Icon = _c.next
	nx.disabled = not avail or (playlist.next_index() < 0 and playlist.repeat == 0)
	(_c.prev as Icon).disabled = not avail or src == ""
	var badge: Label = _c.next_count
	var pend: int = playlist.pending_count()
	badge.visible = pend > 0
	badge.text = str(mini(pend, 99))
	var seekable: bool = mode in ["playing", "paused", "buffering"] and dur > 0.0
	_seek.enabled = seekable
	if mode == "loading":
		_seek.set_value_external(1.0)
	elif seekable or mode == "ended":
		_seek.set_value_external(clampf(pos / dur, 0.0, 1.0) if dur > 0.0 else 0.0)
	else:
		_seek.set_value_external(1.0 if mode == "live" else 0.0)
	(_c.mute as Icon).kind = "mute" if _vol_pct <= 0.0 else "vol"
	_vol.set_value_external(_vol_pct / 100.0)
	(_c.repeat as Icon).kind = "repeat1" if playlist.repeat == 2 else "repeat"
	(_c.repeat as Icon).tone = C_ACCENT if playlist.repeat > 0 else C_TEXT
	(_c.shuffle as Icon).tone = C_ACCENT if playlist.shuffle else C_TEXT
	(_c.clear as Icon).disabled = playlist.size() == 0
	for b in [_c.prev, _c.play, _c.next, _c.mute, _c.repeat, _c.shuffle, _c.clear]:
		b.queue_redraw()
	_seek.queue_redraw()
	_vol.queue_redraw()
	# --- the confirm popup
	var show_popup := _url.text.strip_edges() != ""
	_popup.visible = show_popup
	if show_popup:
		(_c.popup_caption as Label).text = "Will play instantly" if _is_idle() else "Will be added to the queue"


func _current_title(src: String) -> String:
	if playlist.current >= 0 and playlist.current < playlist.size():
		var e: Dictionary = playlist.entries[playlist.current]
		if e.url == src:
			return Playlist.title_for(e.url, e.title)
	return Playlist.title_for(src)
