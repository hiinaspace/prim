extends SceneTree
## The video panel's spacing is on the grid: a walk of the real control tree (after layout) and of its Theme, asserting that
## every gap, padding, margin, radius and border is a token value (client/ui/theme/tokens.gd), that nothing overrides the
## Theme on a node, and that siblings share heights, centres and edges.
##   godot --headless --xr-mode off --path client --script ../tools/test-video-panel-grid.gd
## PRIM_GRID_FAULT=offgrid seeds a 13-unit margin and gap (and an override) to prove the checks can fail.

const PanelS := preload("res://media/video_panel/video_panel.gd")
const T := preload("res://ui/theme/tokens.gd")

class FakeVideo extends Node:
	signal changed
	signal ended(token: int, source: String)
	var available := true
	var current_source := "https://example.test/a.mp4"
	var token := 1
	var status_text := ""
	var last_report := {"state": "ready", "position": 120.0, "duration": 3600.0, "paused": false}
	func position_s() -> float: return 120.0
	func duration_s() -> float: return 3600.0
	func is_paused() -> bool: return false
	func load_source(_u: String) -> void: pass
	func toggle() -> void: pass
	func play() -> void: pass
	func seek_to(_s: float) -> void: pass
	func set_media_volume(_p: float) -> void: pass

var bad := 0
var panel


func ok(name: String, cond: bool, detail := "") -> void:
	if cond:
		print("ok   ", name)
	else:
		bad += 1
		print("FAIL ", name, "  ", detail)


func _initialize() -> void:
	_run.call_deferred()


func _walk(n: Node, out: Array) -> void:
	out.append(n)
	for c in n.get_children():
		_walk(c, out)


func _run() -> void:
	var video := FakeVideo.new()
	root.add_child(video)
	panel = PanelS.new()
	root.add_child(panel)
	panel.setup(video)
	for i in 5:
		panel.playlist.add("https://example.test/path/entry-%d-with-a-fairly-long-name.mp4" % i, "")
	panel.playlist.play_at(1)
	panel.set_url_text("https://example.test/typed")
	for i in 6:
		await process_frame
	if OS.get_environment("PRIM_GRID_FAULT") == "offgrid":
		(panel.ctl("queue_panel").get_child(0) as BoxContainer).add_theme_constant_override("separation", 13)
		(panel.ctl("bar").get_child(0) as BoxContainer).add_theme_constant_override("separation", 5)
		for i in 3:
			await process_frame
	var th: Theme = panel.theme
	var spacing: Array = T.SPACING
	var insets: Array = spacing + [0, T.H_BUTTON, T.LIST_INSET_RIGHT]
	# ---- the Theme's own values
	var bad_sb := []
	for type in th.get_stylebox_type_list():
		for n in th.get_stylebox_list(type):
			var sb := th.get_stylebox(n, type)
			if sb is StyleBoxFlat:
				var f: StyleBoxFlat = sb
				for r in [f.corner_radius_top_left, f.corner_radius_top_right, f.corner_radius_bottom_left, f.corner_radius_bottom_right]:
					if not (r in T.RADII):
						bad_sb.append("%s/%s radius %d" % [type, n, r])
				for w in [f.border_width_left, f.border_width_right, f.border_width_top, f.border_width_bottom]:
					if not (w in T.BORDERS):
						bad_sb.append("%s/%s border %d" % [type, n, w])
				for m in [f.content_margin_left, f.content_margin_right, f.content_margin_top, f.content_margin_bottom]:
					if m >= 0.0 and not (int(m) in insets):
						bad_sb.append("%s/%s margin %s" % [type, n, m])
	ok("the Theme: every radius, border width and padding is a token", bad_sb.is_empty(), str(bad_sb))
	var bad_c := []
	for type in th.get_constant_type_list():
		for n in th.get_constant_list(type):
			var v := th.get_constant(n, type)
			if not (v in insets):
				bad_c.append("%s/%s %d" % [type, n, v])
	ok("the Theme: every separation and margin constant is a spacing token", bad_c.is_empty(), str(bad_c))
	var sizes := []
	for type in th.get_font_size_type_list():
		for n in th.get_font_size_list(type):
			var v := th.get_font_size(n, type)
			if not (v in [T.T_CAPTION, T.T_BODY, T.T_ROW, T.T_HEADING]):
				sizes.append("%s %d" % [type, v])
	ok("the Theme: every font size is a type token", sizes.is_empty(), str(sizes))
	# ---- the nodes
	var nodes := []
	_walk(panel, nodes)
	var overrides := []
	var bad_nodes := []
	for n in nodes:
		if not (n is Control):
			continue
		for p in n.get_property_list():
			var pn: String = p.name
			if pn.begins_with("theme_override_"):
				var item := pn.get_slice("/", 1)
				var set := false
				match pn.get_slice("/", 0):
					"theme_override_styles": set = n.has_theme_stylebox_override(item)
					"theme_override_constants": set = n.has_theme_constant_override(item)
					"theme_override_colors": set = n.has_theme_color_override(item)
					"theme_override_font_sizes": set = n.has_theme_font_size_override(item)
					"theme_override_fonts": set = n.has_theme_font_override(item)
					"theme_override_icons": set = n.has_theme_icon_override(item)
				if set:
					overrides.append("%s %s" % [n.get_path(), pn])
		if n is BoxContainer:
			var sep: int = n.get_theme_constant("separation")
			if not (sep in spacing):
				bad_nodes.append("%s separation %d" % [n.name, sep])
		if n is MarginContainer:
			for m in ["margin_left", "margin_right", "margin_top", "margin_bottom"]:
				if not (n.get_theme_constant(m) in insets):
					bad_nodes.append("%s %s %d" % [n.name, m, n.get_theme_constant(m)])
		if n is PanelContainer:
			var sbp: StyleBox = n.get_theme_stylebox("panel")
			for side in 4:
				var m := int(sbp.get_margin(side))
				if not (m in insets):
					bad_nodes.append("%s padding %d" % [n.name, m])
	ok("no node overrides the Theme", overrides.is_empty(), str(overrides))
	ok("every gap and padding in use is a spacing token", bad_nodes.is_empty(), str(bad_nodes))
	# ---- geometry
	var qp: Control = panel.ctl("queue_panel")
	var bar: Control = panel.ctl("bar")
	ok("the queue panel and the bar share their left and right edges", is_equal_approx(qp.get_global_rect().position.x, bar.get_global_rect().position.x) and is_equal_approx(qp.size.x, bar.size.x), "%s %s" % [qp.get_global_rect(), bar.get_global_rect()])
	ok("the gap between the queue panel and the bar is a token", int(bar.get_global_rect().position.y - qp.get_global_rect().end.y) in spacing, str(bar.get_global_rect().position.y - qp.get_global_rect().end.y))
	var edge_bad := []
	for pair in [[qp, T.SP_5], [bar, T.SP_5]]:
		var pr: Rect2 = (pair[0] as Control).get_global_rect()
		var inner := []
		_walk(pair[0], inner)
		var l := 9999.0
		var r := 9999.0
		var t := 9999.0
		var b := 9999.0
		for c in inner:
			if c == pair[0] or not (c is Control) or not c.is_visible_in_tree() or c.name == "NextCount":
				continue
			var cr: Rect2 = c.get_global_rect()
			if c is VScrollBar or c.get_parent() is ScrollBar:
				continue
			l = minf(l, cr.position.x - pr.position.x)
			r = minf(r, pr.end.x - cr.end.x)
			t = minf(t, cr.position.y - pr.position.y)
			b = minf(b, pr.end.y - cr.end.y)
		var want: int = pair[1]
		if not (is_equal_approx(l, want) and is_equal_approx(r, want) and is_equal_approx(t, want) and is_equal_approx(b, want)):
			edge_bad.append("%s insets L%.0f R%.0f T%.0f B%.0f (want %d)" % [(pair[0] as Control).name, l, r, t, b, want])
	ok("inner padding is equal left/right/top/bottom and equals the token", edge_bad.is_empty(), str(edge_bad))
	# rows: equal heights, icon buttons the same size and centred on the title pill
	var rows := []
	for c in panel._rows.get_children():
		if str(c.name).begins_with("Row"):
			rows.append(c)
	ok("the queue has rows", rows.size() == 5)
	var row_bad := []
	for r in rows:
		var main: Control = r.get_node("RowMain")
		if not is_equal_approx(r.size.y, T.H_ROW) or not is_equal_approx(main.size.y, T.H_ROW):
			row_bad.append("%s height %.1f" % [r.name, r.size.y])
		for c in r.get_children():
			if c == main:
				continue
			if not is_equal_approx(c.size.x, T.H_BUTTON) or not is_equal_approx(c.size.y, T.H_BUTTON):
				row_bad.append("%s/%s size %s" % [r.name, c.name, c.size])
			if absf(c.get_global_rect().get_center().y - main.get_global_rect().get_center().y) > 0.6:
				row_bad.append("%s/%s not centred on its row" % [r.name, c.name])
		var kids: Array = r.get_children()
		for i in range(1, kids.size()):
			var gapx: float = kids[i].position.x - (kids[i - 1].position.x + kids[i - 1].size.x)
			if int(gapx) != T.SP_4:
				row_bad.append("%s gap %d" % [r.name, int(gapx)])
	ok("rows: same height, buttons one size, centred on the title, token gaps", row_bad.is_empty(), str(row_bad))
	var pitch_bad := []
	for i in range(1, rows.size()):
		var g: float = rows[i].get_global_rect().position.y - rows[i - 1].get_global_rect().end.y
		if int(g) != T.SP_2:
			pitch_bad.append(g)
	ok("rows are one token apart", pitch_bad.is_empty(), str(pitch_bad))
	var head: Control = qp.find_child("QueueHeader", true, false)
	var hb := []
	for c in head.get_children():
		if c is Button:
			if not is_equal_approx(c.size.y, T.H_BUTTON) or not is_equal_approx(c.size.x, T.H_BUTTON):
				hb.append("%s %s" % [c.name, c.size])
			if absf(c.get_global_rect().get_center().y - head.get_global_rect().get_center().y) > 0.6:
				hb.append("%s off-centre" % c.name)
	ok("header: icon buttons share one size and the header's centre line", hb.is_empty(), str(hb))
	var brow: Control = bar.find_child("BarRow", true, false)
	var bb := []
	for c in brow.get_children():
		if absf(c.get_global_rect().get_center().y - brow.get_global_rect().get_center().y) > 0.6:
			bb.append("%s off the bar row's centre" % c.name)
	ok("the bar row: every control on one centre line", bb.is_empty(), str(bb))
	var well: Control = panel.ctl("well")
	var tb := []
	for l in [panel._status, panel._title, panel._time]:
		if not l.visible:
			continue
		if l.vertical_alignment != VERTICAL_ALIGNMENT_CENTER or absf(l.get_global_rect().get_center().y - well.get_global_rect().get_center().y) > 0.6:
			tb.append(l.name)
	ok("the well's texts are vertically centred in it", tb.is_empty(), str(tb))
	ok("the seek bar spans the bar's inner width", is_equal_approx(panel._seek.get_global_rect().position.x - bar.get_global_rect().position.x, T.SP_5))
	var tc := true
	for r in rows:
		var main: Button = r.get_node("RowMain")
		var sbx: StyleBoxFlat = main.get_theme_stylebox("normal")
		tc = tc and sbx.content_margin_top == sbx.content_margin_bottom and sbx.content_margin_left == sbx.content_margin_right
	ok("row titles: equal inset left and right, equal above and below", tc)
	print("test-video-panel-grid: %s" % ("FAILED (%d)" % bad if bad > 0 else "all passed"))
	quit(1 if bad > 0 else 0)
