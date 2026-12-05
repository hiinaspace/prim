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

func slot_signature(lines: PackedStringArray) -> Array:
	# The panel's size and the rectangle of every slot that has to stay put.
	var sig := []
	for l in lines:
		var p := l.split("|")
		if p[0] == "panel":
			sig.append("panel " + p[1])
			continue
		var id: String = p[0]
		if id in ["voice", "voice.status", "notice.voice", "notice.action", "voice.tabs", "tab.own", "tab.volumes", "voice.page", "voice.pager", "pager.prev", "pager.label", "pager.next"] or id.begins_with("row."):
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
	root.add_child(panel)
	panel.setup(null)
	var all := states(dir)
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
	# Sliders and selects.
	panel.inject(JSON.stringify(reports(ready_voice())), JSON.stringify({"tab": "volumes"}))
	panel.set_slider("volume.media", 40.0)
	var v := ""
	for l in panel.dump():
		if l.begins_with("volume.media|"):
			v = l.split("|")[3]
	check(v == "40", "set_slider moves the slider: " + v)
	quit(1 if bad > 0 else 0)

class _Calls extends Node:
	var voice := {}
	var members := {}
	var names := {}
	var me := ""
	func voice_age_ms() -> int: return 0
	func short(k) -> String: return str(k)
	func call_session(_op: String, _arg: String, _extra, _cb: Callable) -> void: pass
	func _apply_session(_d) -> void: pass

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
