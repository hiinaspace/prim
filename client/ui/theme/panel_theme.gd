extends RefCounted
## Builds the one Theme the video panel uses from the tokens (tokens.gd). Roles are theme type variations, so a node says
## what it is (`theme_type_variation = "RowCurrent"`) and gets its look, margins and sizes from here:
##   panel roles   QueuePanel, BarPanel, WellPanel, ChoicePanel          (PanelContainer)
##   text roles    Heading, Caption, Status, TimeText, Count             (Label)
##   buttons       Row, RowCurrent, RowPlayed, Choice                    (Button); icon buttons draw themselves (video_panel.gd Icon)
##   field         Field                                                 (LineEdit)
## Nothing outside this file sets a stylebox, a colour or a font size on a node, except where a comment there says why.

const T := preload("res://ui/theme/tokens.gd")
const FONT_PATH := "res://media/video_panel/fonts/Comfortaa-Regular.ttf"


static func box(color: Color, radius: int, border := 0, border_color := Color.TRANSPARENT, pad_l := 0, pad_r := 0, pad_t := 0, pad_b := 0) -> StyleBoxFlat:
	var sb := StyleBoxFlat.new()
	sb.bg_color = color
	sb.set_corner_radius_all(radius)
	sb.set_border_width_all(border)
	sb.border_color = border_color
	sb.content_margin_left = pad_l
	sb.content_margin_right = pad_r
	sb.content_margin_top = pad_t
	sb.content_margin_bottom = pad_b
	sb.anti_aliasing = true
	return sb


static func _variation(th: Theme, name: String, base: String) -> void:
	th.set_type_variation(name, base)


static func build() -> Theme:
	var th := Theme.new()
	var f = load(FONT_PATH) # Comfortaa (OFL), as VizVid's own skin; the system fallback covers what it lacks (CJK, symbols)
	if f is Font:
		var fv := FontVariation.new()
		fv.base_font = f
		fv.fallbacks = [ThemeDB.fallback_font]
		th.default_font = fv
	th.default_font_size = T.T_BODY

	# ---- panels: one fill and radius per role, one inner padding (SP_5)
	_variation(th, "QueuePanel", "PanelContainer")
	th.set_stylebox("panel", "QueuePanel", box(T.C_BODY, T.R_MD, 0, Color.TRANSPARENT, T.SP_5, T.SP_5, T.SP_5, T.SP_5))
	for n in ["BarPanel", "ChoicePanel"]:
		_variation(th, n, "PanelContainer")
		th.set_stylebox("panel", n, box(T.C_BODY, T.R_MD, 0, Color.TRANSPARENT, T.SP_4, T.SP_4, T.SP_4, T.SP_4))
	_variation(th, "WellPanel", "PanelContainer") # the field and the texts inside carry their own inset (WellInset, Field)
	th.set_stylebox("panel", "WellPanel", box(T.C_WELL, T.R_SM))
	# ---- margins and tight stacks
	_variation(th, "WellInset", "MarginContainer")
	th.set_constant("margin_left", "WellInset", T.SP_5)
	th.set_constant("margin_right", "WellInset", T.SP_5)
	_variation(th, "ListInset", "MarginContainer")
	th.set_constant("margin_right", "ListInset", T.SP_4)
	_variation(th, "TightVBox", "VBoxContainer")
	th.set_constant("separation", "TightVBox", T.SP_2)
	# ---- icon buttons draw themselves: empty boxes, so nothing paints behind the glyph
	_variation(th, "IconButton", "Button")
	for s in ["normal", "hover", "pressed", "disabled", "focus"]:
		th.set_stylebox(s, "IconButton", StyleBoxEmpty.new())

	# ---- text roles
	var roles := {"Heading": [T.T_HEADING, T.C_TEXT], "Caption": [T.T_CAPTION, T.C_DIM], "Status": [T.T_BODY, T.C_ACCENT],
		"TimeText": [T.T_BODY, T.C_TEXT], "Count": [T.T_BODY, T.C_ACCENT], "Title": [T.T_BODY, T.C_TEXT], "Hint": [T.T_ROW, T.C_DIM]}
	for n in roles:
		_variation(th, n, "Label")
		th.set_font_size("font_size", n, roles[n][0])
		th.set_color("font_color", n, roles[n][1])
	for pair in [["TitleDim", T.C_DIM, "Label"], ["StatusErr", T.C_ERR, "Label"], ["TimeLive", T.C_ERR, "Label"]]:
		_variation(th, pair[0], pair[2])
		th.set_font_size("font_size", pair[0], T.T_BODY)
		th.set_color("font_color", pair[0], pair[1])
	_variation(th, "Badge", "Label")
	th.set_font_size("font_size", "Badge", T.T_CAPTION)
	th.set_color("font_color", "Badge", T.C_WELL_DEEP)
	th.set_stylebox("normal", "Badge", box(T.C_TEXT, T.R_SM / 2, 0, Color.TRANSPARENT, T.SP_2, T.SP_2, 0, 0))

	# ---- queue rows: a pill with the title inset SP_6; the current row has the accent border
	for n in ["Row", "RowCurrent", "RowPlayed"]:
		_variation(th, n, "Button")
		var cur: bool = n == "RowCurrent"
		var fill: Color = Color(0.53, 0.89, 0.9, 0.26) if cur else T.C_WELL
		var bw: int = T.BORDER if cur else 0
		var bc: Color = T.C_ACCENT if cur else Color.TRANSPARENT
		th.set_stylebox("normal", n, box(fill, T.R_PILL, bw, bc, T.SP_6, T.SP_6, 0, 0))
		th.set_stylebox("hover", n, box(fill.lightened(0.18), T.R_PILL, bw, bc, T.SP_6, T.SP_6, 0, 0))
		th.set_stylebox("pressed", n, box(fill.lightened(0.3), T.R_PILL, bw, bc, T.SP_6, T.SP_6, 0, 0))
		th.set_stylebox("focus", n, StyleBoxEmpty.new())
		th.set_font_size("font_size", n, T.T_ROW)
		var col: Color = T.C_TEXT if cur else (T.C_DIM if n == "RowPlayed" else T.C_ACCENT)
		for c in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
			th.set_color(c, n, col)

	# ---- the popup's choices: accent fill, glyph on the left (room for it is the left padding)
	_variation(th, "Choice", "Button")
	th.set_stylebox("normal", "Choice", box(T.C_ACCENT, T.R_SM, 0, Color.TRANSPARENT, T.H_BUTTON, T.SP_5, 0, 0))
	th.set_stylebox("hover", "Choice", box(Color("b4f0f2"), T.R_SM, 0, Color.TRANSPARENT, T.H_BUTTON, T.SP_5, 0, 0))
	th.set_stylebox("pressed", "Choice", box(Color("5fc4c8"), T.R_SM, 0, Color.TRANSPARENT, T.H_BUTTON, T.SP_5, 0, 0))
	th.set_stylebox("focus", "Choice", StyleBoxEmpty.new())
	th.set_font_size("font_size", "Choice", T.T_BODY)
	for c in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
		th.set_color(c, "Choice", T.C_WELL_DEEP)

	# ---- the link field: transparent inside its well; the accent border says it has the keys
	_variation(th, "Field", "LineEdit")
	for s in ["normal", "read_only"]:
		th.set_stylebox(s, "Field", box(Color.TRANSPARENT, T.R_SM, 0, Color.TRANSPARENT, T.SP_5, T.SP_5, 0, 0))
	th.set_stylebox("focus", "Field", box(Color(1, 1, 1, 0.06), T.R_SM, T.BORDER, T.C_ACCENT, T.SP_5, T.SP_5, 0, 0))
	th.set_font_size("font_size", "Field", T.T_BODY)
	th.set_color("font_color", "Field", T.C_ACCENT)
	th.set_color("font_uneditable_color", "Field", T.C_ACCENT)
	th.set_color("font_placeholder_color", "Field", T.C_DIM)
	th.set_color("caret_color", "Field", T.C_TEXT)

	_variation(th, "FieldIdle", "Field") # the field when it is not being typed in: its own text is hidden under the labels
	for c in ["font_color", "font_uneditable_color", "font_selected_color"]:
		th.set_color(c, "FieldIdle", Color.TRANSPARENT)
	# ---- the queue's scroll bar
	th.set_stylebox("scroll", "VScrollBar", box(T.C_WELL, T.R_PILL))
	th.set_stylebox("scroll_focus", "VScrollBar", box(T.C_WELL, T.R_PILL))
	for g in ["grabber", "grabber_highlight", "grabber_pressed"]:
		th.set_stylebox(g, "VScrollBar", box(T.C_ACCENT if g == "grabber" else T.C_TEXT, T.R_PILL))
	# ---- container constants: the same gap everywhere unless a node says otherwise through its own variation
	th.set_constant("separation", "HBoxContainer", T.SP_4)
	th.set_constant("separation", "VBoxContainer", T.SP_4)
	return th
