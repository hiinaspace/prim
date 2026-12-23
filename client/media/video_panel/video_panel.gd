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
const T := preload("res://ui/theme/tokens.gd")
const PanelTheme := preload("res://ui/theme/panel_theme.gd")
const C_BODY := T.C_BODY
const C_WELL := T.C_WELL
const C_WELL_DEEP := T.C_WELL_DEEP
const C_ACCENT := T.C_ACCENT
const C_TEXT := T.C_TEXT
const C_DIM := T.C_DIM
const C_ERR := T.C_ERR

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
var starts := 0 # how many times this panel asked the room to load something (tests count it)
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
## The room's playback host understands the shared queue (docs/VIDEO_QUEUE.md): the list is the room's record and every
## edit is a request to the room. Otherwise the list is this panel's own.
var shared := false
var _q_stamp := -1
var _hold_note := ""


# ---- small drawn controls ------------------------------------------------------------------

## A flat icon button: the glyph is drawn here (no image files), hover and press tint a rounded well.
class Icon:
	extends Button
	var kind := "play"
	var tone := Color.WHITE
	var well := false # a resting dark well behind the glyph, like VizVid's reload and queue buttons
	var radius := T.R_SM

	func _init() -> void:
		flat = true
		focus_mode = Control.FOCUS_NONE
		theme_type_variation = "IconButton" # no boxes of its own: it draws its glyph and its hover/press tint in _draw

	func _ready() -> void:
		mouse_entered.connect(queue_redraw)
		mouse_exited.connect(queue_redraw)
		button_down.connect(queue_redraw)
		button_up.connect(queue_redraw)

	func _draw() -> void:
		var r := Rect2(Vector2.ZERO, size)
		var bg := Color(0, 0, 0, 0)
		if well:
			bg = T.C_WELL
		if not disabled and button_pressed:
			bg = T.C_PRESS
		elif not disabled and is_hovered():
			bg = T.C_HOVER if not well else Color(0.2, 0.26, 0.28, 0.95)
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
				draw_polyline(PackedVector2Array([m + Vector2(-0.35, -0.35) * s, m + Vector2(-0.35, -0.8) * s, m + Vector2(0.8, -0.8) * s, m + Vector2(0.8, 0.4) * s, m + Vector2(0.35, 0.4) * s]), c, w)
				draw_rect(Rect2(m + Vector2(-0.8, -0.35) * s, Vector2(1.15, 1.15) * s), c, false, w)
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
	var track := float(T.SEEK_TRACK)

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
			sb.bg_color = T.C_WELL
			sb.set_corner_radius_all(int(size.y / 2.0))
			draw_style_box(sb, r)
			var fill := StyleBoxFlat.new()
			fill.bg_color = T.C_ACCENT if enabled else Color(1, 1, 1, 0.3)
			fill.set_corner_radius_all(int(size.y / 2.0))
			var w := maxf(size.y, size.x * value)
			draw_style_box(fill, Rect2(0, 0, w, size.y))
		else:
			var y := size.y - track
			draw_rect(Rect2(0, y, size.x, track), T.C_WELL_DEEP)
			if value > 0.0:
				draw_rect(Rect2(0, y, size.x * value, track), T.C_ACCENT if enabled else Color(0.53, 0.89, 0.9, 0.35))
			if dragging or (enabled and get_viewport() != null and get_viewport().gui_get_hovered_control() == self):
				var hx := size.x * value
				draw_rect(Rect2(hx - 5, y - 6, 10, track + 12), Color.WHITE)


# ---- build -----------------------------------------------------------------------------------

func _init() -> void:
	name = "VideoPanel"
	size = LOGICAL
	custom_minimum_size = LOGICAL
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	theme = PanelTheme.build() # the one Theme: every role below is a type variation of it (ui/theme/)


func setup(v) -> void:
	video = v
	_build()
	vr_mode = vr_mode # the field's editability follows (set before the field existed)
	if video != null:
		if video.has_signal("ended"):
			video.ended.connect(_on_ended)
		if video.has_signal("changed"):
			video.changed.connect(func(): _dirty = true)
		if video.has_signal("queue_notice"):
			video.queue_notice.connect(func(kind: String, text: String):
				if text != "":
					_say(text)
				elif kind == "queue_unavailable":
					_say("The queue stays on this computer."))
		var i := AudioServer.get_bus_index("Media")
		if i >= 0:
			_vol_pct = clampf(db_to_linear(AudioServer.get_bus_volume_db(i)) * 100.0, 0.0, 100.0)
	playlist.changed.connect(func(): _rebuild_rows(); _dirty = true)
	_rebuild_rows()
	refresh()


## A role-styled label: `role` is a type variation of the panel's Theme.
func _text(txt: String, role: String, align := HORIZONTAL_ALIGNMENT_LEFT) -> Label:
	var l := Label.new()
	l.text = txt
	l.theme_type_variation = role
	l.horizontal_alignment = align
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	l.mouse_filter = Control.MOUSE_FILTER_IGNORE
	l.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	l.clip_text = true
	return l


func _icon(id: String, kind: String, tone := C_TEXT, well := false, wide := T.H_BUTTON) -> Icon:
	var b := Icon.new()
	b.name = id
	b.kind = kind
	b.tone = tone
	b.well = well
	b.custom_minimum_size = Vector2(wide, T.H_BUTTON)
	b.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_c[id] = b
	return b


func _spacer() -> Control:
	var c := Control.new()
	c.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	c.mouse_filter = Control.MOUSE_FILTER_IGNORE
	return c


## The whole panel is containers: a VBox (queue panel over bar), each a PanelContainer whose Theme variation carries the
## padding and radius, rows of HBoxes with the Theme's separation. Coordinates appear only where a comment says so.
func _build() -> void:
	var layout := VBoxContainer.new()
	layout.name = "Layout"
	layout.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	layout.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(layout)

	# ---- the queue panel
	var list := PanelContainer.new()
	list.name = "QueuePanel"
	list.theme_type_variation = "QueuePanel"
	list.size_flags_vertical = Control.SIZE_EXPAND_FILL
	layout.add_child(list)
	_c["queue_panel"] = list
	var lv := VBoxContainer.new()
	list.add_child(lv)
	var head := HBoxContainer.new()
	head.name = "QueueHeader"
	lv.add_child(head)
	var htitle := _text("Queue", "Heading")
	htitle.custom_minimum_size.y = T.H_BUTTON
	htitle.text_overrun_behavior = TextServer.OVERRUN_NO_TRIMMING # a trimming label has no minimum width, and a box would squeeze it away
	htitle.clip_text = false
	head.add_child(htitle)
	_count = _text("", "Count")
	_count.text_overrun_behavior = TextServer.OVERRUN_NO_TRIMMING
	_count.clip_text = false
	head.add_child(_count)
	head.add_child(_spacer())
	var ic: Icon
	for d in [["scroll_up", "up"], ["scroll_down", "down"], ["repeat", "repeat"], ["shuffle", "shuffle"], ["clear", "clear"]]:
		ic = _icon(d[0], d[1], C_TEXT, true)
		head.add_child(ic)
	_c.scroll_up.pressed.connect(func(): _page(-1))
	_c.scroll_down.pressed.connect(func(): _page(1))
	_c.repeat.pressed.connect(func():
		if shared:
			video.queue_set_mode((playlist.repeat + 1) % 3, -1)
		else:
			playlist.repeat = (playlist.repeat + 1) % 3
		_dirty = true)
	_c.shuffle.pressed.connect(func():
		if shared:
			video.queue_set_mode(-1, 0 if playlist.shuffle else 1)
		else:
			playlist.shuffle = not playlist.shuffle
		_dirty = true)
	_c.clear.pressed.connect(_on_clear)
	_scroll = ScrollContainer.new()
	_scroll.name = "QueueScroll"
	_scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	_scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	_scroll.vertical_scroll_mode = ScrollContainer.SCROLL_MODE_SHOW_ALWAYS
	_scroll.get_v_scroll_bar().custom_minimum_size.x = T.SCROLLBAR # the engine's bar node has no theme item for its width
	lv.add_child(_scroll)
	var inset := MarginContainer.new() # air between the rows and the scroll bar
	inset.theme_type_variation = "ListInset"
	inset.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_scroll.add_child(inset)
	_rows = VBoxContainer.new()
	_rows.name = "QueueRows"
	_rows.theme_type_variation = "TightVBox"
	_rows.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	inset.add_child(_rows)
	_empty = _text("Nothing queued. Paste or type a link below.", "Hint", HORIZONTAL_ALIGNMENT_CENTER)
	_empty.custom_minimum_size.y = 4 * T.H_ROW
	_empty.clip_text = false
	_rows.add_child(_empty)
	_c["empty"] = _empty

	# ---- the bar
	var bar := PanelContainer.new()
	bar.name = "Bar"
	bar.theme_type_variation = "BarPanel"
	layout.add_child(bar)
	_c["bar"] = bar
	var bv := VBoxContainer.new()
	bv.theme_type_variation = "TightVBox"
	bar.add_child(bv)
	var brow := HBoxContainer.new()
	brow.name = "BarRow"
	bv.add_child(brow)
	brow.add_child(_icon("prev", "prev"))
	brow.add_child(_icon("play", "play", C_ACCENT))
	var nx := _icon("next", "next", C_TEXT, false, T.H_BUTTON + T.SP_4)
	brow.add_child(nx)
	var badge := _text("", "Badge", HORIZONTAL_ALIGNMENT_CENTER)
	badge.name = "NextCount"
	badge.text_overrun_behavior = TextServer.OVERRUN_NO_TRIMMING
	badge.clip_text = false
	badge.visible = false
	badge.set_anchors_preset(Control.PRESET_TOP_RIGHT) # a corner badge over the button: anchored, not laid out
	badge.grow_horizontal = Control.GROW_DIRECTION_BEGIN
	nx.add_child(badge)
	_c["next_count"] = badge
	_c.prev.pressed.connect(_on_prev)
	_c.play.pressed.connect(_on_play_pause)
	nx.pressed.connect(_on_next)

	# the URL / status / time well: the field fills it, the texts are laid over it
	var well := PanelContainer.new()
	well.name = "UrlWell"
	well.theme_type_variation = "WellPanel"
	well.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	well.custom_minimum_size.y = T.H_FIELD
	brow.add_child(well)
	_c["well"] = well
	_url = LineEdit.new()
	_url.name = "UrlInput"
	_url.theme_type_variation = "FieldIdle"
	_url.placeholder_text = "Paste or type a link…"
	_url.clip_contents = true
	_url.text_changed.connect(func(_t): _dirty = true)
	_url.text_submitted.connect(_on_url_submitted)
	_url.gui_input.connect(_url_gui_input)
	well.add_child(_url)
	_c["url"] = _url
	var over := MarginContainer.new()
	over.theme_type_variation = "WellInset"
	over.mouse_filter = Control.MOUSE_FILTER_IGNORE
	well.add_child(over)
	var orow := HBoxContainer.new()
	orow.mouse_filter = Control.MOUSE_FILTER_IGNORE
	over.add_child(orow)
	_status = _text("", "Status", HORIZONTAL_ALIGNMENT_CENTER)
	_status.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	orow.add_child(_status)
	_title = _text("", "Title")
	_title.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	orow.add_child(_title)
	_time = _text("", "TimeText", HORIZONTAL_ALIGNMENT_RIGHT)
	_time.text_overrun_behavior = TextServer.OVERRUN_NO_TRIMMING
	_time.clip_text = false
	orow.add_child(_time)
	_c["status"] = _status
	_c["title"] = _title
	_c["time"] = _time

	brow.add_child(_icon("mute", "vol", C_ACCENT))
	_c.mute.pressed.connect(_on_mute)
	_vol = Bar.new()
	_vol.name = "Volume"
	_vol.kind = "volume"
	_vol.custom_minimum_size = Vector2(5 * T.H_BUTTON, T.H_BUTTON)
	_vol.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_vol.value = _vol_pct / 100.0
	_vol.scrubbed.connect(_on_volume)
	brow.add_child(_vol)
	_c["volume"] = _vol
	_seek = Bar.new()
	_seek.name = "Seek"
	_seek.kind = "seek"
	_seek.custom_minimum_size.y = T.H_SEEK
	_seek.enabled = false
	_seek.scrubbed.connect(_on_seek)
	bv.add_child(_seek)
	_c["seek"] = _seek

	# ---- the confirm popup: floats over the queue above the well (placed in _place_popup, not laid out)
	_popup = PanelContainer.new()
	_popup.name = "UrlPopup"
	_popup.theme_type_variation = "ChoicePanel"
	_popup.visible = false
	add_child(_popup)
	_c["popup"] = _popup
	var pv := VBoxContainer.new()
	pv.theme_type_variation = "TightVBox"
	_popup.add_child(pv)
	var cap := _text("", "Caption")
	pv.add_child(cap)
	_c["popup_caption"] = cap
	var prow := HBoxContainer.new()
	pv.add_child(prow)
	var defs := [["popup_play", "play", "Play now"], ["popup_next", "playnext", "Play next"], ["popup_add", "enqueue", "Add to queue"]]
	for d in defs:
		var b := Button.new()
		b.name = d[0]
		b.text = d[2]
		b.theme_type_variation = "Choice"
		b.focus_mode = Control.FOCUS_NONE
		b.alignment = HORIZONTAL_ALIGNMENT_LEFT
		b.custom_minimum_size.y = T.H_BUTTON
		var gl := Icon.new() # the glyph sits in the button's left padding
		gl.kind = d[1]
		gl.tone = C_WELL_DEEP
		gl.custom_minimum_size = Vector2(T.H_BUTTON - T.SP_4, T.H_BUTTON)
		gl.mouse_filter = Control.MOUSE_FILTER_IGNORE
		b.add_child(gl)
		prow.add_child(b)
		_c[d[0]] = b
	prow.add_child(_spacer())
	prow.add_child(_icon("popup_close", "close"))
	_c["popup_play"].pressed.connect(func(): _commit(0))
	_c["popup_next"].pressed.connect(func(): _commit(1))
	_c["popup_add"].pressed.connect(func(): _commit(2))
	_c["popup_close"].pressed.connect(_clear_url)


## The popup stands just above the well, its left edge on the well's (the one place a position is computed).
func _place_popup() -> void:
	if _popup == null or not _popup.visible:
		return
	var w: Control = _c["well"]
	var r := w.get_global_rect()
	var mine := get_global_rect()
	_popup.size = _popup.get_combined_minimum_size()
	_popup.position = Vector2(r.position.x - mine.position.x, r.position.y - mine.position.y - T.SP_4 - _popup.size.y)


## Draws the spacing overlay (debug_grid.gd) over the panel: outlines, padding in magenta, gaps in cyan.
func show_grid(on: bool) -> void:
	var g := get_node_or_null("DebugGrid")
	if g != null:
		g.queue_free()
	if on:
		g = preload("res://media/video_panel/debug_grid.gd").new()
		g.target = self
		g.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		add_child(g)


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
	var bad := Playlist.link_problem(url)
	if bad != "":
		_say(bad) # not sent anywhere: a malformed address never reaches the player
		return
	var idle := _is_idle()
	var title := Playlist.title_for(url)
	if shared:
		# The room orders it, and refuses with a message when it is full; the row appears when the room's record has it.
		if playlist.size() + playlist.pending_ops.size() >= Playlist.MAX_ENTRIES:
			_say("The queue is full (%d). Remove something first." % Playlist.MAX_ENTRIES)
			return
		starts += 1 if (how == 0 or idle) else 0
		if how == 0 or idle:
			_loaded_url = url
			_loaded_at = Time.get_ticks_msec()
		video.queue_add(url, how < 2, how == 0 or idle)
		_clear_url()
		return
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
	if shared:
		if i >= 0 and i < playlist.size():
			starts += 1
			video.queue_play_at(playlist.entries[i].id)
		return
	var e: Dictionary = playlist.play_at(i)
	if e.is_empty():
		return
	_start(e.url)


func _start(url: String) -> void:
	starts += 1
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
	if shared:
		video.queue_next()
		return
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
	if shared:
		video.queue_previous()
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
	if shared:
		video.queue_clear()
	else:
		playlist.clear()


## Move entry `id` one place up (-1) or down (+1): in the room as "after this one", which means the same thing
## whatever else was moved meanwhile.
func _move(id: int, dir: int) -> void:
	var i := _index_of(id)
	if i < 0:
		return
	if not shared:
		playlist.move(i, dir)
		return
	var j := i + dir
	if j < 0 or j >= playlist.size():
		return
	var after := 0
	if dir < 0:
		after = int(playlist.entries[i - 2].id) if i >= 2 else 0
	else:
		after = int(playlist.entries[i + 1].id)
	video.queue_move(id, after)


func _remove(id: int) -> void:
	if shared:
		video.queue_remove(id)
	else:
		playlist.remove(_index_of(id))


func _page(dir: int) -> void:
	_scroll.scroll_vertical = maxi(0, _scroll.scroll_vertical + dir * (T.H_ROW + T.SP_2) * 5)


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
		if c != _empty:
			_rows.remove_child(c)
			c.queue_free()
	var n: int = playlist.size()
	for i in n:
		_rows.add_child(_make_row(i))
	for k in playlist.pending_ops.size():
		# An add that the room has not answered yet: dimmed, and gone (or a real row) with the answer.
		var pr := Button.new()
		pr.name = "Pending%d" % k
		pr.theme_type_variation = "RowPlayed"
		pr.disabled = true
		pr.alignment = HORIZONTAL_ALIGNMENT_LEFT
		pr.clip_text = true
		pr.text = "…    %s" % Playlist.title_for(playlist.pending_ops[k].url)
		pr.custom_minimum_size.y = T.H_ROW
		_rows.add_child(pr)
	_empty.visible = n == 0 and playlist.pending_ops.is_empty()
	_count.text = "" if n == 0 else str(n)
	_scroll.set_deferred("scroll_vertical", keep)


## One queue row: the title pill (a Button whose look is its role: Row, RowCurrent or RowPlayed) and the per-entry buttons
## at the right edge, in one HBox.
func _make_row(i: int) -> Control:
	var e: Dictionary = playlist.entries[i]
	var playing: bool = i == playlist.current
	var played: bool = playlist.current >= 0 and i < playlist.current
	var row := HBoxContainer.new()
	row.name = "Row%d" % i
	var main := Button.new()
	main.name = "RowMain"
	main.theme_type_variation = "RowCurrent" if playing else ("RowPlayed" if played else "Row")
	main.focus_mode = Control.FOCUS_NONE
	main.alignment = HORIZONTAL_ALIGNMENT_LEFT
	main.clip_text = true
	main.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	main.text = "%s%d    %s" % ["▶ " if playing else "", i + 1, Playlist.title_for(e.url, e.title)]
	main.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	main.custom_minimum_size.y = T.H_ROW
	main.set_meta("index", i)
	main.pressed.connect(func(): _play_index(_index_of(e.id)))
	row.add_child(main)
	_c["row%d" % i] = main
	var cp := _icon("copy%d" % i, "copy", C_TEXT, true)
	cp.pressed.connect(func():
		DisplayServer.clipboard_set(e.url)
		_say("Link copied."))
	row.add_child(cp)
	var up := _icon("up%d" % i, "up", C_TEXT, true)
	up.disabled = i == 0
	up.pressed.connect(func(): _move(e.id, -1))
	row.add_child(up)
	var dn := _icon("down%d" % i, "down", C_TEXT, true)
	dn.disabled = i == playlist.size() - 1
	dn.pressed.connect(func(): _move(e.id, 1))
	row.add_child(dn)
	var del := _icon("del%d" % i, "close", C_TEXT, true)
	del.pressed.connect(func(): _remove(e.id))
	row.add_child(del)
	return row


# ---- state -> look -----------------------------------------------------------------------------------

func _on_ended(token: int, source: String) -> void:
	# The room's file finished. Only the client that started this entry moves on (the queue is local: a second
	# client's own queue must not also load a "next" and fight over the shared screen).
	if token == _last_ended_token:
		return
	_last_ended_token = token
	if shared:
		return # the room's playback host advances the room's queue, once
	if playlist.current < 0 or playlist.current >= playlist.size():
		return
	if playlist.entries[playlist.current].url != source or _loaded_url != source or (token != _loaded_token and str(video.get("fault")) != "advance_any"):
		return
	var e: Dictionary = playlist.advance()
	if not e.is_empty():
		_start(e.url)


func _process(_dt: float) -> void:
	_sync_shared()
	_adopt_token()
	_detach_if_taken_over()
	refresh()
	_place_popup()


## Follow the room's record while its playback host understands it.
func _sync_shared() -> void:
	var sh: bool = video != null and video.available and video.has_method("queue_capable") and video.queue_capable()
	if sh != shared:
		shared = sh
		_q_stamp = -1
		_dirty = true
		if shared:
			_carry_local_list_over()
	if shared:
		var st: int = video.queue_stamp()
		if st != _q_stamp:
			_q_stamp = st
			if playlist.apply_record(video.queue_view()):
				_dirty = true
	elif not playlist.pending_ops.is_empty():
		playlist.pending_ops = []
		_rebuild_rows()


## The room's playback host now understands the shared queue and this panel has a list of its own: offer it
## to the room when the room has none, otherwise say it stays here (an edit made on this computer is never
## silently dropped).
func _carry_local_list_over() -> void:
	if playlist.entries.is_empty() or video == null:
		return
	var room_has: bool = not video.queue_view().get("entries", []).is_empty()
	if room_has:
		_say("The room already has a queue: %d link(s) from this computer's list were not added." % playlist.entries.size())
		return
	for e in playlist.entries:
		video.queue_add(str(e.url), false, false)
	_say("Added %d link(s) from this computer's list to the room's queue." % playlist.entries.size())


## Somebody else loaded something into the room: this queue no longer holds the playing entry.
func _detach_if_taken_over() -> void:
	if shared or video == null or playlist.current < 0 or playlist.current >= playlist.size():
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
	elif dur <= 0.0 or Playlist.is_live_url(src):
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
	var out_of_sync: String = video.sync_text() if avail and video.has_method("sync_text") else ""
	var sig := "%s|%s|%s|%d|%d|%d|%s|%s|%d|%d|%d|%d|%s|%s|%s" % [mode, src, rs, int(pos), int(dur), playlist.current, typing, msg_on, int(_vol_pct), playlist.repeat, int(playlist.shuffle), playlist.pending_count(), _url.text, str(video.status_text) if video != null else "", out_of_sync]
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
			ptxt = "Paste or type a link to play"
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
	elif out_of_sync != "":
		# Plain first version (a taste call for S): the warning takes the title's place, in the error tone.
		ptxt = out_of_sync
		tone = C_ERR
	if mode in ["playing", "paused", "buffering", "ended", "live"] and not msg_on:
		var cur := _current_title(src) if out_of_sync == "" else out_of_sync
		_title.text = cur
		_title.theme_type_variation = ("TitleDim" if mode == "paused" else "Title") if out_of_sync == "" else "StatusErr"
		_title.visible = true
		_time.visible = true
		if mode == "live":
			_time.text = "LIVE"
			_time.theme_type_variation = "TimeLive"
		else:
			_time.text = "%s | %s" % [fmt_time(pos), fmt_time(dur)]
			_time.theme_type_variation = "TimeText"
			if mode == "buffering":
				_time.text = "Buffering… " + _time.text
			elif mode == "ended":
				_time.text = "Ended | " + fmt_time(dur)
	else:
		_status.text = ptxt
		_status.theme_type_variation = "StatusErr" if tone == C_ERR else "Status"
		_status.visible = not typing
	# --- when typing the well shows the field, nothing over it
	if typing:
		_title.visible = false
		_time.visible = false
		_status.visible = false
	_url.theme_type_variation = "Field" if typing else "FieldIdle" # idle: the text is drawn by the title/status labels, not the field
	_url.placeholder_text = "" if (_title.visible or _status.visible) else "Paste or type a link…" # a label over the well replaces the hint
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
	var seekable: bool = mode in ["playing", "paused", "buffering"] and dur > 0.0 and not Playlist.is_live_url(src)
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
