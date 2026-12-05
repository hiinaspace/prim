extends Control
## The mute hint: a small pill near the bottom of the screen that says "You are muted" when you
## talk with the microphone muted, and for a moment when mute changes. Not interactive, and
## not part of the menu: it is drawn with the menu closed. All it does is copy the tree's
## `hud` (visible, opacity, text) onto its own Controls; the fade is the tree's opacity, not an
## animation of its own, so what the dump says is what is drawn.
##
## `dump_line()` reports what the Controls really are (visible, modulate alpha, the label's
## text), in the format of prim-view's `hud_line`.

var kind := "mute"
var reason := ""
var _pill: PanelContainer
var _label: Label
var _dot: ColorRect


func _init() -> void:
	name = "MuteHud"
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	set_anchors_preset(Control.PRESET_CENTER_BOTTOM)
	grow_horizontal = Control.GROW_DIRECTION_BOTH
	grow_vertical = Control.GROW_DIRECTION_BEGIN
	offset_top = -120
	offset_bottom = -80
	offset_left = -110
	offset_right = 110
	_pill = PanelContainer.new()
	_pill.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_pill.set_anchors_preset(Control.PRESET_FULL_RECT)
	var sb := StyleBoxFlat.new()
	sb.bg_color = Color(0.12, 0.13, 0.16, 0.92)
	sb.border_color = Color(0.9, 0.35, 0.3, 1.0)
	sb.set_border_width_all(2)
	sb.set_corner_radius_all(20)
	sb.content_margin_left = 16
	sb.content_margin_right = 16
	_pill.add_theme_stylebox_override("panel", sb)
	add_child(_pill)
	var row := HBoxContainer.new()
	row.mouse_filter = Control.MOUSE_FILTER_IGNORE
	row.alignment = BoxContainer.ALIGNMENT_CENTER
	row.add_theme_constant_override("separation", 10)
	_pill.add_child(row)
	_dot = ColorRect.new()
	_dot.custom_minimum_size = Vector2(12, 12)
	_dot.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_dot.mouse_filter = Control.MOUSE_FILTER_IGNORE
	row.add_child(_dot)
	_label = Label.new()
	_label.mouse_filter = Control.MOUSE_FILTER_IGNORE
	row.add_child(_label)
	visible = false
	modulate.a = 0.0


## Copy the tree's hud onto the Controls.
func apply(h: Dictionary) -> void:
	kind = str(h.get("kind", "mute"))
	reason = str(h.get("reason", ""))
	var op := float(h.get("opacity", 0.0))
	modulate.a = op
	visible = bool(h.get("visible", false)) and op > 0.0
	_label.text = str(h.get("text", ""))
	# red while the room cannot hear you, green for the moment the mic opens
	_dot.color = Color(0.35, 0.85, 0.45) if reason == "unmuted" else Color(0.95, 0.35, 0.3)


## What the Controls are, in the dump's format: hud|kind|visible|opacity|reason|text.
func dump_line() -> String:
	var vis := 1 if visible else 0
	var a := modulate.a if visible else 0.0
	return "hud|%s|%d|%.2f|%s|%s" % [kind, vis, a, reason if visible else "", _label.text if visible else ""]
