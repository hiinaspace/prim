# Headless check of the voice and audio panel: the REAL Control tree against prim-view's tree.
#   godot --headless --audio-driver Dummy --path client --script tools/test-voice-panel.gd -- [fixtures dir]
# (from a bundle with the native extension staged; the fixtures are crates/prim-view/fixtures.)
#
# For every state (each recorded fixture frame, plus tabs, pages, long lists, stale and unwired
# states) the panel shows the state, and the text dump of its Controls (role, name, enabled,
# value, text, rectangle) must equal the dump the native extension computes from the tree
# alone. Across ALL states the panel size and every slot rectangle must be identical: nothing
# moves when the state changes. Then the panel is driven by node id, as a click would.
extends SceneTree

var bad := 0
func check(ok: bool, what: String) -> void:
	print(("ok   " if ok else "FAIL ") + what)
	if not ok: bad += 1

const T0 := 10000

func reports(voice, extra := {}) -> Dictionary:
	var r := {
		"now_ms": T0, "voice": voice, "voice_at_ms": T0 if voice != null else null,
		"devices": {"inputs": [{"id": "usb", "name": "USB microphone"}, {"id": "bi", "name": "Built-in"}],
			"outputs": [{"id": "hp", "name": "Headphones"}], "input": "usb", "output": "hp"},
		"people": [{"id": "a", "name": "Ana", "speaking": false}, {"id": "b", "name": "Bo", "speaking": true}],
		"unwired": [],
	}
	r.merge(extra, true)
	return r

func people(n: int) -> Array:
	var out := []
	for i in n:
		out.append({"id": "p%d" % i, "name": "Person %d" % i, "speaking": i % 3 == 0})
	return out

func ready_voice() -> Dictionary:
	return {"running": true, "wanted": true, "mic": false, "deaf": false, "state": "running", "detail": "", "pid": 7, "starts": 1,
		"audio_open": true, "audio_error": "", "phase": "ready"}

func states(dir: String) -> Array:
	var out := []
	for f in DirAccess.get_files_at(dir):
		if not f.ends_with(".json"):
			continue
		var fx = JSON.parse_string(FileAccess.get_file_as_string(dir + "/" + f))
		for fr in fx.get("frames", []):
			if fr.get("ok", false):
				out.append([f + "@" + str(fr["t_ms"]), reports(fr["voice"]), {}])
	var v := ready_voice()
	v["mic_level"] = {"rms_db": -31.5, "peak_db": -12.25}
	v["loopback"] = {"state": "recording", "t": 1.0, "of": 4.0, "reason": "", "refused": ""}
	out.append(["recording", reports(v), {}])
	v = v.duplicate(true)
	v["loopback"] = {"state": "playing", "t": 2.0, "of": 4.0, "reason": "", "refused": ""}
	out.append(["playing", reports(v), {}])
	v["mic"] = true
	out.append(["live", reports(v), {}])
	out.append(["none yet", reports(null), {}])
	# a long wrapped device error, and the meter at its scale's ends and middle
	var e := ready_voice()
	e["audio_open"] = false
	e["phase"] = "device_error"
	e["audio_error"] = "the microphone would not open: input config: ALSA function 'snd_pcm_open' failed with error 'No such device or address (os error 6)' while trying device hw:CARD=Microphone,DEV=0 after trying plughw, default, sysdefault and every other name the host lists"
	out.append(["long error", reports(e), {}])
	for db in [-100.0, -60.0, -30.0, 0.0]:
		var m := ready_voice()
		m["mic_level"] = {"rms_db": db, "peak_db": minf(db + 10.0, 0.0)}
		out.append(["meter %d dB" % int(db), reports(m), {}])
	out.append(["stale", reports(ready_voice(), {"now_ms": T0 + 5000}), {}])
	out.append(["unwired", reports(ready_voice(), {"unwired": ["devices", "voice_volume", "person_volume"]}), {}])
	for n in [0, 4, 5, 10, 11, 15]:
		for page in [0, 1, 2]:
			out.append(["volumes %d people page %d" % [n, page], reports(ready_voice(), {"people": people(n)}), {"tab": "volumes", "page": page}])
	out.append(["volumes unwired", reports(ready_voice(), {"unwired": ["media_volume", "voice_volume", "person_volume"]}), {"tab": "volumes"}])
	return out

func room(phase: String, extra := {}) -> Dictionary:
	var r := {"phase": phase, "lifecycle": "open" if phase == "in_room" else "", "name": "Ana", "my_id": "ab12",
		"invite": "", "members": [], "error": "", "attached": false, "joining": false}
	r.merge(extra, true)
	return r

func members(n: int) -> Array:
	var out := [{"id": "ab12", "name": "Ana", "me": true, "online": true}]
	for i in n:
		out.append({"id": "m%d" % i, "name": "Guest %d" % i, "me": false, "online": i % 2 == 0})
	return out

## Muted, ready voice at time t with a fresh level of db (or none).
func hud_reports(t: int, db, mic := false) -> Dictionary:
	var v := ready_voice()
	v["mic"] = mic
	var r := reports(v, {"now_ms": t, "voice_at_ms": t})
	if db != null:
		r["level"] = {"rms_db": db, "peak_db": db + 6.0}
		r["level_at_ms"] = t
	return r

# (the tab buttons share the tab bar's width, so they are 3 or 4 wide with the client's capability: a
# client that can play video always has four, in every state; the bar itself must not move)
func slot_signature(lines: PackedStringArray) -> Array:
	# The panel's size and the rectangle of every slot that has to stay put.
	var sig := []
	for l in lines:
		var p := l.split("|")
		if p[0] == "panel":
			sig.append("panel " + p[1])
			continue
		var id: String = p[0]
		if id in ["voice", "voice.status", "notice.voice", "notice.action", "voice.tabs", "voice.page", "voice.pager", "pager.prev", "pager.label", "pager.next"] or id.begins_with("row."):
			sig.append(id + " " + p[5])
	return sig

func _init() -> void:
	var dir := OS.get_cmdline_user_args()[0] if OS.get_cmdline_user_args().size() > 0 else ProjectSettings.globalize_path("res://../crates/prim-view/fixtures")
	var P = load("res://ui/voice_panel.gd")
	if not ClassDB.class_exists("PrimMenu"):
		check(false, "the native extension provides PrimMenu")
		quit(1)
		return
	var panel = P.new()
	panel.settings_path = OS.get_temp_dir().path_join("prim-vp-%d-menu.json" % OS.get_process_id())  # (never the real saved settings)
	root.add_child(panel)
	panel.setup(null)
	var all := states(dir)
	# the Room page, in each phase the room session can be in, and a long roster on pages
	for ph in ["connecting", "choose", "removed"]:
		all.append(["room " + ph, reports(null, {"room": room(ph)}), {"tab": "room"}])
	all.append(["room pending join", reports(null, {"room": room("pending", {"joining": true})}), {"tab": "room"}])
	all.append(["room pending host", reports(null, {"room": room("pending")}), {"tab": "room"}])
	all.append(["room error", reports(null, {"room": room("choose", {"error": "That invite is used up. " + "Ask for a new one. ".repeat(12)})}), {"tab": "room"}])
	all.append(["room in", reports(ready_voice(), {"room": room("in_room", {"members": members(1)})}), {"tab": "room"}])
	all.append(["room in invite", reports(ready_voice(), {"room": room("in_room", {"members": members(2), "invite": "prim1" + "x".repeat(80)})}), {"tab": "room"}])
	for page in [0, 1, 2, 3]:
		all.append(["room members page %d" % page, reports(ready_voice(), {"room": room("in_room", {"members": members(14)})}), {"tab": "room", "page": page}])
	all.append(["theater", reports(ready_voice(), {"room": room("in_room", {"members": members(1)}), "watch": {"status": "Nothing loaded.", "spatial": false}}), {"tab": "theater"}])
	all.append(["theater spatial", reports(ready_voice(), {"room": room("in_room"), "watch": {"status": "Playing 01:02 / 10:00", "spatial": true}}), {"tab": "theater"}])
	check(all.size() > 20, "there are states to check: %d" % all.size())
	var first := PackedStringArray()
	var mism := 0
	var drift := 0
	var seen_shapes := {}
	for s in all:
		panel.inject(JSON.stringify(_ints(s[1])), JSON.stringify(_ints(s[2])))
		var want: PackedStringArray = panel.menu.expected_dump()
		var got: PackedStringArray = panel.dump()
		if want != got:
			mism += 1
			if mism <= 3:
				print("MISMATCH in state ", s[0])
				for i in maxi(want.size(), got.size()):
					var a := want[i] if i < want.size() else "<none>"
					var b := got[i] if i < got.size() else "<none>"
					if a != b:
						print("  tree   : ", a)
						print("  control: ", b)
		var sig := slot_signature(got)
		if first.is_empty():
			first = PackedStringArray(sig)
		elif PackedStringArray(sig) != first:
			drift += 1
			if drift <= 3:
				print("SLOT DRIFT in state ", s[0], ": ", sig, " vs ", first)
		seen_shapes[panel._shape] = true
	check(mism == 0, "the Control tree equals the tree in every state (%d states, %d mismatches)" % [all.size(), mism])
	check(drift == 0, "panel size and every slot rectangle are the same in every state (%d shapes, %d drifts)" % [seen_shapes.size(), drift])
	check(seen_shapes.size() >= 4, "several different row shapes were exercised")

	# The window is opaque: the background stylebox it draws has alpha 1 (the dump line says so).
	panel.inject(JSON.stringify(reports(ready_voice())))
	check(panel.dump()[0].ends_with("|bg=1.00"), "the background draws opaque: " + panel.dump()[0])
	var back_sb: StyleBoxFlat = panel.get_node("Back").get_theme_stylebox("panel")
	check(back_sb.bg_color.a == 1.0, "the Back panel's own stylebox alpha is 1")

	# The comparison itself is sharp: change one Control and it must fail.
	panel.inject(JSON.stringify(reports(ready_voice())))
	var ok_dump: PackedStringArray = panel.dump()
	panel._controls["voice.mic"].text = "Microphone: Live"
	check(panel.dump() != panel.menu.expected_dump(), "a Control that disagrees with the tree is caught (text)")
	panel._apply()
	panel._controls["voice.mic"].disabled = true
	check(panel.dump() != panel.menu.expected_dump(), "a Control that disagrees with the tree is caught (enabled)")
	panel._apply()
	check(panel.dump() == panel.menu.expected_dump(), "and the next frame puts it right")

	# Driven by node id, as a click does.
	panel.inject(JSON.stringify(reports(ready_voice(), {"people": people(9)})))
	check(panel.dump()[0].begins_with("panel|520x"), "panel line: " + panel.dump()[0])
	check(panel.activate("tab.volumes"), "activate tab.volumes")
	check(panel.dump()[0].contains("|volumes|1/2"), "the volumes tab, page 1 of 2: " + panel.dump()[0])
	check(panel.activate("pager.next"), "activate pager.next")
	check(panel.dump()[0].contains("|volumes|2/2"), "page 2 of 2: " + panel.dump()[0])
	panel.activate("tab.own")
	check(panel.dump()[0].contains("|own|1/1"), "back to your voice, first page")
	# A request: pressing mute asks the session; the Control does not flip by itself.
	var line := ""
	for l in panel.dump():
		if l.begins_with("voice.mic|"):
			line = l
	panel.activate("voice.mic")
	var after := ""
	for l in panel.dump():
		if l.begins_with("voice.mic|"):
			after = l
	check(line.split("|")[3] == after.split("|")[3], "a press does not change what the microphone shows: " + after)
	var t = JSON.parse_string(panel.menu.tree_json())
	var mic = null
	for n in _flat(t["root"]):
		if n["id"] == "voice.mic":
			mic = n
	check(mic != null and mic["pending"], "the press is pending in the tree")
	# While the request is out the toggle DRAWS it (a bar on the Control), and the dump says so.
	check(_draw_of(panel, "voice.mic") == "pending", "a pending mute is drawn as pending: '%s'" % _draw_of(panel, "voice.mic"))
	panel.inject(JSON.stringify(reports(ready_voice())))
	check(_draw_of(panel, "voice.mic") == "", "an idle toggle draws no pending bar: '%s'" % _draw_of(panel, "voice.mic"))
	# The meter's scale is the tree's: -30 dB on -60..0 fills half, with marks at -18 and -6.
	var lv := ready_voice()
	lv["mic_level"] = {"rms_db": -30.0, "peak_db": -6.0}
	panel.inject(JSON.stringify(reports(lv)))
	check(_draw_of(panel, "voice.meter") == "fill=0.50;peak=0.90;marks=0.70,0.90", "the meter draws the tree's scale: " + _draw_of(panel, "voice.meter"))
	var bar: ProgressBar = panel._controls["voice.meter"].get_node("Bar")
	check(bar.min_value == -60.0 and bar.max_value == 0.0, "the meter bar's own range is -60..0: %s..%s" % [bar.min_value, bar.max_value])
	# A long error stays in its slot: whole lines, then an ellipsis; the rest is on the tooltip.
	var le := ready_voice()
	le["audio_open"] = false
	le["phase"] = "device_error"
	le["audio_error"] = "x".repeat(10) + " " + "very long device error ".repeat(30)
	panel.inject(JSON.stringify(reports(le)))
	for id in ["notice.voice"]:
		var nc: Control = panel._controls[id]
		check(nc.size.y <= 44.0 and nc.get_minimum_size().y <= 44.0, "%s stays inside its 44 px slot: size %s, wants %s" % [id, nc.size.y, nc.get_minimum_size().y])
		# (headless Godot has no text shaping, so wrapping itself cannot be measured here: the
		# Control's settings are what keep it in the slot on a real screen)
		var lines: int = nc.max_lines_visible
		check(lines >= 1 and lines * nc.get_line_height() <= nc.size.y, "%s shows at most %d whole lines of %d px in its %d px slot" % [id, lines, nc.get_line_height(), nc.size.y])
		check(nc.text_overrun_behavior == TextServer.OVERRUN_TRIM_ELLIPSIS and nc.autowrap_mode != TextServer.AUTOWRAP_OFF, "%s wraps and ends a long text in an ellipsis" % id)
	check(panel._controls["notice.voice"].tooltip_text.length() > 100, "the full error is on the tooltip")
	# Long member and person names stay in their row slot: ellipsis, the whole name on the tooltip.
	# (Headless Godot has no text shaping; the Control's settings are what keep a shaped font in.)
	var longname := "Wolfeschlegelsteinhausenbergerdorff ".repeat(4).strip_edges()
	var lm := members(3)
	lm[1]["name"] = longname
	var lp := people(3)
	lp[0]["name"] = longname
	var long_views := [["room", "member.m0", reports(ready_voice(), {"room": room("in_room", {"members": lm})}), {"tab": "room", "page": 1}],
		["volumes", "person.%s.name" % str(lp[0]["id"]), reports(ready_voice(), {"people": lp}), {"tab": "volumes"}]]
	for lview in long_views:
		panel.inject(JSON.stringify(lview[2]), JSON.stringify(lview[3]))
		var lc: Control = panel._controls.get(lview[1])
		check(lc != null, "%s page: the long name's control exists (%s)" % [lview[0], lview[1]])
		if lc == null:
			continue
		var slot := 48.0
		check(lc.size.y <= slot and lc.position.x >= 0 and lc.position.x + lc.size.x <= panel.size.x and lc.get_minimum_size().y <= slot,
			"%s page: a long name stays inside its row: size %s, wants %s" % [lview[0], lc.size, lc.get_minimum_size()])
		check(lc.clip_text and lc.text_overrun_behavior == TextServer.OVERRUN_TRIM_ELLIPSIS and lc.max_lines_visible >= 1 and lc.max_lines_visible * lc.get_line_height() <= lc.size.y,
			"%s page: it is clipped to whole lines with an ellipsis" % lview[0])
		check(lc.tooltip_text.contains("Wolfeschlegelstein") and lc.tooltip_text.length() > 100, "%s page: the whole name is on the tooltip" % lview[0])
	# Only a test this panel started is renewed.
	var rec := ready_voice()
	rec["loopback"] = {"state": "recording", "t": 1.0, "of": 4.0, "reason": "", "refused": ""}
	panel.inject(JSON.stringify(reports(rec)))
	check(not panel.menu.test_running(), "another client's recording is not this panel's to renew")
	panel.inject(JSON.stringify(reports(ready_voice())))
	panel.activate("voice.test")
	panel.inject(JSON.stringify(reports(rec)))
	check(panel.menu.test_running(), "a test this panel started is renewed")
	panel.inject(JSON.stringify(reports(ready_voice())))
	check(not panel.menu.test_running(), "and it is not, once it ended")
	# Two clients of the same kind hold separate meter leases.
	var a = P.new()
	var b = P.new()
	root.add_child(a)
	root.add_child(b)
	a.setup(_Calls.new())
	b.setup(_Calls.new())
	var wa := str(a.get("_who"))
	var wb := str(b.get("_who"))
	check(wa not in ["", "null", "menu"] and wa != wb, "two panels ask as different requesters: %s / %s" % [wa, wb])
	# A press on a disabled control says why, and sends nothing.
	panel.inject(JSON.stringify(reports(ready_voice(), {"unwired": ["devices"]})))
	panel.activate("voice.input")
	var note := ""
	for l in panel.dump():
		if l.begins_with("notice.action|"):
			note = l.split("|")[4]
	check(note != "", "a press on a disabled control fills the notice: " + note)
	# The Room page: typing is flushed into the press, the invite field is read-only.
	panel.inject(JSON.stringify(reports(null, {"room": room("choose")})), JSON.stringify({"tab": "room"}))
	check(panel._controls["room.name"] is LineEdit and panel._controls["room.name"].editable, "the name is an editable field")
	panel._controls["room.name"].text = "Zed"
	panel._controls["room.token"].text = "prim1abc"
	panel.inject(JSON.stringify(reports(ready_voice(), {"room": room("in_room", {"invite": "prim1zzz", "members": members(1)})})), JSON.stringify({"tab": "room"}))
	check(not panel._controls["room.invitetext"].editable, "the invite field is read-only")
	check(_draw_of(panel, "room.invitetext") == "readonly", "and the dump says it draws read-only")

	# The mute hint: muted and talking shows it, silence fades it, unmuted never, nothing is sent.
	var tm := 20000
	panel.inject(JSON.stringify(hud_reports(tm, null)))
	check(panel.dump()[panel.dump().size() - 1] == "hud|mute|0|0.00||", "nothing shows at first: " + panel.dump()[panel.dump().size() - 1])
	var hl := ""
	for i in 10:
		tm += 100
		panel.advance(JSON.stringify(hud_reports(tm, -25.0)))
	hl = panel.hud.dump_line()
	check(hl == "hud|mute|1|1.00|speaking_muted|You are muted", "muted and talking: the hint is drawn: " + hl)
	check(panel.hud.visible and panel.hud.modulate.a == 1.0, "the Control itself is visible at full alpha")
	check(panel.dump()[panel.dump().size() - 1] == hl, "the panel dump carries the hint line")
	check(panel.hud.mouse_filter == Control.MOUSE_FILTER_IGNORE, "the hint takes no clicks")
	for i in 8:
		tm += 100
		panel.advance(JSON.stringify(hud_reports(tm, -80.0)))
	check(panel.hud.visible and panel.hud.modulate.a == 1.0, "held right after the speech stops")
	for i in 3:
		tm += 100
		panel.advance(JSON.stringify(hud_reports(tm, -80.0)))
	var mid: float = panel.hud.modulate.a
	check(mid > 0.0 and mid < 1.0, "then fading: alpha %.2f" % mid)
	for i in 8:
		tm += 100
		panel.advance(JSON.stringify(hud_reports(tm, -80.0)))
	check(not panel.hud.visible and panel.hud.modulate.a == 0.0, "gone within 1.9 s of the last speech: " + panel.hud.dump_line())
	check(panel.menu.hud_monitor(), "while muted the hint wants the level")
	# unmuted + talking: not shown (the unmute itself shows 'Mic on' for a moment, not the speech)
	for i in 20:
		tm += 100
		panel.advance(JSON.stringify(hud_reports(tm, -20.0, true)))
	check(panel.hud.dump_line().contains("unmuted") or not panel.hud.visible, "unmuted: no speech hint: " + panel.hud.dump_line())
	for i in 30:
		tm += 100
		panel.advance(JSON.stringify(hud_reports(tm, -20.0, true)))
	check(not panel.hud.visible and not panel.menu.hud_monitor(), "unmuted and talking: nothing, and no extra lease: " + panel.hud.dump_line())
	# the tree and the Controls agree on the hint in every one of those states
	check(panel.dump() == panel.menu.expected_dump(), "the hint line equals the tree's")

	# Sliders and selects.
	panel.inject(JSON.stringify(reports(ready_voice())), JSON.stringify({"tab": "volumes"}))
	panel.set_slider("volume.media", 40.0)
	var v := ""
	for l in panel.dump():
		if l.begins_with("volume.media|"):
			v = l.split("|")[3]
	check(v == "40", "set_slider moves the slider: " + v)
	_audio_checks(panel)
	quit(1 if bad > 0 else 0)

# ---- the device selects and the volume sliders, read back from the Controls ----------------------

func _dev(i: String, n: String, d := false) -> Dictionary:
	return {"id": i, "name": n, "default": d}

func _audio(ins: Array, outs: Array, extra := {}) -> Dictionary:
	var a := {"inputs": ins, "outputs": outs, "input": {"selected": null, "active": ins[0]["name"] if ins.size() > 0 else ""},
		"output": {"selected": null, "active": outs[0]["name"] if outs.size() > 0 else ""}, "voice_cdb": 0, "people": {}, "notice": "", "seq": 0}
	a.merge(extra, true)
	return a

func _with(a: Dictionary, extra := {}) -> Dictionary:
	var v := ready_voice()
	v["audio"] = a
	return reports(v, extra)

func _node(panel, id: String) -> Control:
	return panel._controls.get(id)

func _walk(n: Node, out: Array) -> void:
	out.append(n)
	for c in n.get_children():
		_walk(c, out)

func _audio_checks(panel) -> void:
	var few := _audio([_dev("i0", "Microphone 0", true), _dev("i1", "Microphone 1")], [_dev("o0", "Speakers 0", true), _dev("o1", "Speakers 1")])
	var many_in := []
	var many_out := []
	for i in 40:
		many_in.append(_dev("i%d" % i, "Capture device number %d" % i, i == 0))
		many_out.append(_dev("o%d" % i, "Playback device number %d" % i, i == 0))
	# 1. Many devices: every one is a step away in the select, and nothing moves.
	panel.inject(JSON.stringify(_ints(_with(few))))
	var r_in: Rect2 = Rect2(_node(panel, "voice.input").position, _node(panel, "voice.input").size)
	var r_out: Rect2 = Rect2(_node(panel, "voice.output").position, _node(panel, "voice.output").size)
	var size_few: Vector2 = panel.size
	check(_node(panel, "voice.input").get_meta("options").size() == 3, "two microphones: System default and both (%s)" % [_node(panel, "voice.input").get_meta("options")])
	panel.inject(JSON.stringify(_ints(_with(_audio(many_in, many_out)))))
	var opts: Array = _node(panel, "voice.input").get_meta("options")
	check(opts.size() == 41 and opts[0] == "" and opts[40] == "i39", "forty microphones: every one is an option of the select (%d)" % opts.size())
	check(Rect2(_node(panel, "voice.input").position, _node(panel, "voice.input").size) == r_in and Rect2(_node(panel, "voice.output").position, _node(panel, "voice.output").size) == r_out and panel.size == size_few,
		"forty devices: the select rows and the panel keep their rectangles (no reflow)")
	var all_nodes := []
	_walk(panel, all_nodes)
	var scrolls := all_nodes.filter(func(n): return n is ScrollContainer or n is ScrollBar or n is ItemList or n is OptionButton)
	check(scrolls.is_empty(), "no scroll container, scroll bar or drop-down list anywhere in the panel (%d)" % scrolls.size())
	# Choosing the last one is one request.
	panel.choose("voice.input", "i39")
	var nd := {}
	var st := [JSON.parse_string(panel.menu.tree_json())["root"]]
	while not st.is_empty():
		var c: Dictionary = st.pop_back()
		if c["id"] == "voice.input":
			nd = c
		for k in c["children"]:
			st.append(k)
	check(nd.get("pending", false) == true and str(nd.get("target", "")).contains("i39"), "choosing device forty is one request, shown pending on the select: pending=%s target=%s" % [nd.get("pending"), nd.get("target")])
	# 2. Long names: clipped to the line, the whole name on the tooltip.
	var long_in := "Razer Seiren Elite Professional Studio Condenser USB Microphone (Analog Stereo, Front Panel)"
	var la := _audio([_dev("i0", "Microphone 0", true), _dev("long", long_in)], [_dev("o0", "Speakers 0", true)], {"input": {"selected": "long", "active": long_in}})
	panel.inject(JSON.stringify(_ints(_with(la))))
	var sel: Control = _node(panel, "voice.input")
	var line: String = sel.get_node("Text").text
	check(line.length() <= "Microphone device: ".length() + 26 and line.ends_with("\u2026"), "a long name is cut with an ellipsis on the line: %s" % line)
	check(sel.tooltip_text == long_in, "the full name is the tooltip: %s" % sel.tooltip_text)
	check(sel.get_node("Text").size.x <= sel.size.x, "the label fits inside the row")
	# 3. A device that went away.
	var lost := _audio([_dev("i0", "Microphone 0", true)], [_dev("o0", "Speakers 0", true)],
		{"input": {"selected": "gone", "active": "Microphone 0"}, "notice": "Gone Mic is not connected; using the system default microphone"})
	panel.inject(JSON.stringify(_ints(_with(lost))))
	check(_node(panel, "voice.input").get_node("Text").text.contains("Not connected"), "a lost device says so on its line: %s" % _node(panel, "voice.input").get_node("Text").text)
	check(_node(panel, "notice.action").text.contains("not connected; using the system default"), "and the notice says what voice did: %s" % _node(panel, "notice.action").text)
	check(not _node(panel, "voice.input").get_node("Next").disabled, "stepping to another device stays possible")
	# 4. A switch that failed: the select still shows what voice reports, the reason is in the notice.
	var failed := _audio([_dev("i0", "Microphone 0", true)], [_dev("o0", "Speakers 0", true), _dev("o1", "Speakers 1")],
		{"output": {"selected": "o0", "active": "Speakers 0"}, "notice": "could not use the speakers Speakers 1: the device did not open; kept the previous ones"})
	panel.inject(JSON.stringify(_ints(_with(failed))))
	check(_node(panel, "voice.output").get_meta("selected") == "o0" and _node(panel, "notice.action").text.contains("did not open"),
		"a failed switch: the old device stays shown and the reason is on the panel: %s" % _node(panel, "notice.action").text)
	# 5. Volumes: the voice slider draws 0 to 200 with its notch at 100, saved values are shown, a boost is drawn.
	var boosted := _audio([_dev("i0", "Microphone 0", true)], [_dev("o0", "Speakers 0", true)], {"voice_cdb": 600, "people": {"a": 420, "b": -602}})
	panel.inject(JSON.stringify(_ints(_with(boosted))), JSON.stringify({"tab": "volumes"}))
	var vs: Control = _node(panel, "volume.voice")
	var bar: ProgressBar = vs.get_node("Bar")
	check(bar.min_value == 0.0 and bar.max_value == 200.0, "the voice slider draws 0 to 200 (%s to %s)" % [bar.min_value, bar.max_value])
	check(bar.value == 200.0, "boosted (+6 dB) the voice slider is at the top: %s" % bar.value)
	var marks: Array = vs.get_meta("marks", [])
	var mark_ok: bool = marks.size() == 1 and marks[0].visible and absf((marks[0].position.x - bar.position.x) / (bar.size.x - 2.0) - 0.5) < 0.01
	check(mark_ok, "its notch is drawn at 100, the middle of the bar (%d marks)" % marks.size())
	check(_node(panel, "person.a.volume").get_node("Bar").value == 170.0 and _node(panel, "person.b.volume").get_node("Bar").value == 50.0,
		"each person's slider shows the saved value (170 and 50): %s, %s" % [_node(panel, "person.a.volume").get_node("Bar").value, _node(panel, "person.b.volume").get_node("Bar").value])
	check(_node(panel, "volume.voice").get_node("Inc").disabled == false and _node(panel, "person.a.volume").get_node("Dec").disabled == false, "the sliders are enabled")
	check(_line_of(panel, "volume.voice").contains("|1|"), "and the dump says enabled")
	# 6. The mute hint row.
	panel.inject(JSON.stringify(_ints(_with(few))), JSON.stringify({"tab": "volumes"}))
	var hint: Control = _node(panel, "volume.hint")
	check(hint != null and hint.text.ends_with("Mute hint: on") and hint.button_pressed, "the Volumes page has the mute hint row, on by default: %s" % (hint.text if hint != null else "(missing)"))
	check(JSON.parse_string(panel.menu.tree_json())["hud"]["monitor"] == true, "on: the hint holds the microphone lease while muted")
	panel.activate("volume.hint")
	check(_node(panel, "volume.hint").text.ends_with("Mute hint: off") and not _node(panel, "volume.hint").button_pressed, "pressing it turns it off")
	check(JSON.parse_string(panel.menu.tree_json())["hud"]["monitor"] == false, "off: the lease is released")
	check(panel.dump() == panel.menu.expected_dump(), "the Controls equal the tree with the hint off")
	var kept := FileAccess.get_file_as_string(panel.settings_path)
	DirAccess.remove_absolute(panel.settings_path)
	check(kept.contains("\"mute_hint\":false"), "and the setting is saved where the menu keeps it: %s" % kept)
	panel.activate("volume.hint")
	check(_node(panel, "volume.hint").text.ends_with("Mute hint: on") and JSON.parse_string(panel.menu.tree_json())["hud"]["monitor"] == true, "on again: the lease is back")
	# 7. The menu's own settings live beside this profile's audio.json, not in the Godot user dir
	# that every profile of one account shares: a hint turned off in profile A is on in profile B.
	var prof := OS.get_temp_dir().path_join("prim-vp-prof-%d" % OS.get_process_id())
	var PP = load("res://ui/voice_panel.gd")
	OS.set_environment("PRIM_AUDIO_SETTINGS", prof.path_join("a").path_join("audio.json"))
	var pa = PP.new()
	panel.get_parent().add_child(pa)
	pa.setup(null)
	pa.inject(JSON.stringify(_ints(_with(few))), JSON.stringify({"tab": "volumes"}))
	pa.activate("volume.hint")
	var fa := prof.path_join("a").path_join("prim-menu.json")
	check(FileAccess.file_exists(fa) and FileAccess.get_file_as_string(fa).contains("\"mute_hint\":false"), "profile A's hint setting is written beside its audio.json (%s)" % fa)
	OS.set_environment("PRIM_AUDIO_SETTINGS", prof.path_join("b").path_join("audio.json"))
	var pb = PP.new()
	panel.get_parent().add_child(pb)
	pb.setup(null)
	pb.inject(JSON.stringify(_ints(_with(few))), JSON.stringify({"tab": "volumes"}))
	check(_node(pb, "volume.hint").text.ends_with("Mute hint: on"), "profile B does not inherit it: %s" % _node(pb, "volume.hint").text)
	OS.unset_environment("PRIM_AUDIO_SETTINGS")
	DirAccess.remove_absolute(fa)
	DirAccess.remove_absolute(prof.path_join("a"))
	DirAccess.remove_absolute(prof.path_join("b"))
	DirAccess.remove_absolute(prof)
	pa.queue_free()
	pb.queue_free()

class _Calls extends Node:
	var voice := {}
	var members := {}
	var names := {}
	var me := ""
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func call_session(_op: String, _arg: String, _extra, _cb: Callable) -> void: pass
	func _apply_session(_d) -> void: pass

func _line_of(panel, id: String) -> String:
	for l in panel.dump():
		if l.begins_with(id + "|"):
			return l
	return ""

func _draw_of(panel, id: String) -> String:
	for l in panel.dump():
		if l.begins_with(id + "|"):
			var p: PackedStringArray = l.split("|")
			return p[6] if p.size() > 6 else "(no draw field)"
	return "?"

## JSON parsed by Godot has every number as a float; the owners' integers (a pid, a count) must
## go back in as integers or the native side rejects the whole report.
func _ints(v):
	if typeof(v) == TYPE_DICTIONARY:
		var d := {}
		for k in v:
			d[k] = _ints(v[k])
		return d
	if typeof(v) == TYPE_ARRAY:
		return v.map(func(x): return _ints(x))
	if typeof(v) == TYPE_FLOAT and v == floorf(v) and absf(v) < 1e15:
		return int(v)
	return v

func _flat(n: Dictionary) -> Array:
	var out := [n]
	for k in n["children"]:
		out.append_array(_flat(k))
	return out
