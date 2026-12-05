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
		panel.inject(JSON.stringify(s[1]), JSON.stringify(s[2]))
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

func _flat(n: Dictionary) -> Array:
	var out := [n]
	for k in n["children"]:
		out.append_array(_flat(k))
	return out
