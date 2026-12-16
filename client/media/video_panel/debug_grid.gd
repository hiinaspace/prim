extends Control
## A spacing overlay for the video panel (debug and stills only): outlines every visible control, fills each container's
## padding in magenta and each gap between siblings in cyan. If the rhythm is off, it shows here as a band of the wrong width.

var target: Control


func _init() -> void:
	name = "DebugGrid"
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	z_index = 100


func _process(_dt: float) -> void:
	queue_redraw()


func _draw() -> void:
	if target == null:
		return
	_walk(target)


func _local(r: Rect2) -> Rect2:
	return Rect2(r.position - get_global_rect().position, r.size)


func _walk(n: Control) -> void:
	if n == self or not n.visible:
		return
	var r := _local(n.get_global_rect())
	draw_rect(r, Color(1, 1, 0, 0.55), false, 1.5)
	var pad := Color(1, 0, 0.8, 0.38)
	var gap := Color(0, 0.9, 1, 0.38)
	if n is MarginContainer:
		var l := n.get_theme_constant("margin_left")
		var rr := n.get_theme_constant("margin_right")
		var t := n.get_theme_constant("margin_top")
		var b := n.get_theme_constant("margin_bottom")
		draw_rect(Rect2(r.position, Vector2(l, r.size.y)), pad)
		draw_rect(Rect2(r.position + Vector2(r.size.x - rr, 0), Vector2(rr, r.size.y)), pad)
		draw_rect(Rect2(r.position + Vector2(l, 0), Vector2(r.size.x - l - rr, t)), pad)
		draw_rect(Rect2(r.position + Vector2(l, r.size.y - b), Vector2(r.size.x - l - rr, b)), pad)
	elif n is PanelContainer:
		var sb := n.get_theme_stylebox("panel")
		if sb != null:
			var l2 := sb.get_margin(SIDE_LEFT)
			var r2 := sb.get_margin(SIDE_RIGHT)
			var t2 := sb.get_margin(SIDE_TOP)
			var b2 := sb.get_margin(SIDE_BOTTOM)
			draw_rect(Rect2(r.position, Vector2(l2, r.size.y)), pad)
			draw_rect(Rect2(r.position + Vector2(r.size.x - r2, 0), Vector2(r2, r.size.y)), pad)
			draw_rect(Rect2(r.position + Vector2(l2, 0), Vector2(r.size.x - l2 - r2, t2)), pad)
			draw_rect(Rect2(r.position + Vector2(l2, r.size.y - b2), Vector2(r.size.x - l2 - r2, b2)), pad)
	elif n is BoxContainer:
		var kids: Array = []
		for c in n.get_children():
			if c is Control and c.visible:
				kids.append(c)
		for i in range(1, kids.size()):
			var a := _local((kids[i - 1] as Control).get_global_rect())
			var c2 := _local((kids[i] as Control).get_global_rect())
			if n is HBoxContainer:
				draw_rect(Rect2(a.end.x, r.position.y, c2.position.x - a.end.x, r.size.y), gap)
			else:
				draw_rect(Rect2(r.position.x, a.end.y, r.size.x, c2.position.y - a.end.y), gap)
	for c in n.get_children():
		if c is Control:
			_walk(c)
