extends SceneTree
## Lip sync oracle: recorded speech goes in, Alicia's mouth blend shape weights must move.
##
##   godot --headless --path client -s res://avatar/mouth_test.gd -- --speech FILE16K.f32 --out report.json
##   (tools/test-lipsync.py drives it; PRIM_FAULT=mouth-unbound makes it red)
##
## The chain under test, with nothing replaced but the microphone: speech samples -> the Rust evaluator (PrimMouth.test_evaluate,
## the same Analyzer `prim voice` runs) -> the voice.visemes file (the voice client's own encoder) -> PrimMouth.weights() read by the
## Mouth node (avatar/mouth.gd) -> expressions.gd -> blend shapes of the in-tree Alicia's face. A live microphone is never used.

const Loader := preload("res://avatar/alicia_loader.gd")
const MouthNode := preload("res://avatar/mouth.gd")
const Expressions := preload("res://avatar/expressions.gd")

class FakeBody extends RefCounted:
	var model: Node3D

class FakeLocal extends Node:
	signal body_replaced
	var body = FakeBody.new()

var checks: Array = []
var args := {}


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("lipsync: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not detail.is_empty() else ""])


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	_run.call_deferred()


func _finish() -> void:
	var fails := 0
	for c in checks:
		if not c["pass"]:
			fails += 1
	var f := FileAccess.open(str(args.get("out", "")), FileAccess.WRITE)
	if f:
		f.store_string(JSON.stringify({"checks": checks, "failures": fails}))
		f.close()
	quit(1 if fails else 0)


## How far the mouth's blend shapes are from rest now: the largest change of any shape the expression table owns.
func _spread(ex) -> float:
	var m := 0.0
	for b in ex.owned:
		m = maxf(m, absf(b[0].get_blend_shape_value(b[1]) - b[2]))
	return m


func _rms_db(x: PackedFloat32Array) -> float:
	var sum := 0.0
	for v in x:
		sum += v * v
	return 10.0 * log(maxf(sum / maxf(x.size(), 1), 1e-20)) / log(10.0)


## The seeded fault: 10 ms frames whose RMS is under `db` are silenced.
func _gate(x: PackedFloat32Array, db: float) -> void:
	var i := 0
	while i + 160 <= x.size():
		var s := 0.0
		for k in range(160):
			s += x[i + k] * x[i + k]
		if 10.0 * log(maxf(s / 160.0, 1e-20)) / log(10.0) < db:
			for k in range(160):
				x[i + k] = 0.0
		i += 160


func _run() -> void:
	if not ClassDB.class_exists("PrimMouth"):
		_check("the native PrimMouth class is loaded", false)
		_finish()
		return
	var f := FileAccess.open(str(args.get("speech", "")), FileAccess.READ)
	if f == null:
		_check("the recorded speech fixture opens", false, {"path": str(args.get("speech", ""))})
		_finish()
		return
	var pcm := f.get_buffer(f.get_length()).to_float32_array()
	f.close()
	var tmp := str(args.get("out", "")).get_base_dir()
	var vfile := tmp.path_join("voice.visemes")

	var model := Loader.instantiate()
	root.add_child(model)
	var local := FakeLocal.new()
	root.add_child(local)
	local.body.model = model
	var node = MouthNode.new()
	root.add_child(node)
	node.setup(local, tmp.path_join("room.sock"))
	node.use_file(vfile)
	await process_frame
	await process_frame
	var ex = node.expr
	_check("Alicia's mouth shapes are bound (A/I/U/E/O on the face mesh)", ex.owned.size() > 0, {"owned": ex.owned.size()})
	var rest := _spread(ex)

	var pm = ClassDB.instantiate("PrimMouth")
	var flat: PackedFloat32Array = pm.test_evaluate(pcm, 16000)
	var hops := flat.size() / 15
	_check("the evaluator returns weights for the speech", hops > 100, {"hops": hops})

	# Play the speech back at 50 ms per step through the file, as the voice client publishes it.
	var peak := 0.0
	var open_steps := 0
	var seen := {}
	var seq := 1
	var h := 0
	var best_open := -1.0
	var best_hop := 0
	while h < hops:
		var w := flat.slice(h * 15, h * 15 + 15)
		pm.test_publish(vfile, w, true, seq)
		seq += 1
		await create_timer(0.03).timeout
		var s := _spread(ex)
		peak = maxf(peak, s)
		if s > 0.2:
			open_steps += 1
		seen[snappedf(s, 0.05)] = true
		if s > best_open:
			best_open = s
			best_hop = h
		h += 5
	_check("speech moves Alicia's mouth shapes", peak > 0.3, {"peak": peak, "rest": rest})
	_check("the mouth opens and closes with the words, not once", open_steps >= 5 and seen.size() >= 6, {"open_steps": open_steps, "levels": seen.size()})

	# Level independence: the same speech at -40, -25 and -10 dBFS RMS moves the mouth alike, and room tone / digital silence do not
	# move it at all. PRIM_FAULT=level-gate hides the quiet speech (frames under -35 dBFS read as silence) to show the oracle sees that.
	var body := pcm.slice(0, pcm.size() - 16000)
	var base_db := _rms_db(body)
	var fault: String = OS.get_environment("PRIM_FAULT") if OS.has_environment("PRIM_FAULT") else ""
	var peaks := {}
	var means := {}
	for lvl in [-50.0, -45.0, -40.0, -35.0, -25.0, -15.0, -10.0, -6.0]:
		var scaled := PackedFloat32Array()
		scaled.resize(pcm.size())
		var g := pow(10.0, (lvl - base_db) / 20.0)
		for k in range(pcm.size()):
			scaled[k] = clampf(pcm[k] * g, -1.0, 1.0)
		if fault == "level-gate":
			_gate(scaled, -35.0)
		var fl: PackedFloat32Array = pm.test_evaluate(scaled, 16000)
		var lpeak := 0.0
		var lsum := 0.0
		var lcount := 0
		var hh := 0
		while hh < fl.size() / 15 - 100:
			pm.test_publish(vfile, fl.slice(hh * 15, hh * 15 + 15), true, seq)
			seq += 1
			await create_timer(0.02).timeout
			lpeak = maxf(lpeak, _spread(ex))
			lsum += _spread(ex)
			lcount += 1
			hh += 4
		peaks[lvl] = lpeak
		means[lvl] = lsum / maxf(lcount, 1)
	var lo := minf(peaks[-40.0], minf(peaks[-25.0], peaks[-10.0]))
	var hi := maxf(peaks[-40.0], maxf(peaks[-25.0], peaks[-10.0]))
	_check("speech at -40, -25 and -10 dBFS opens the mouth alike (peak within 1.5x, above 0.3)", lo > 0.3 and hi / maxf(lo, 1e-6) <= 1.5, {"peaks": peaks, "means": means})
	var noise := PackedFloat32Array()
	noise.resize(16000 * 4)
	var st := 12345
	var b0 := 0.0
	var b1 := 0.0
	var b2 := 0.0
	for k in range(noise.size()):
		st = (st * 1103515245 + 12345) & 0x7fffffff
		var w := float(st) / 1073741824.0 - 1.0
		b0 = 0.99765 * b0 + w * 0.0990460
		b1 = 0.96300 * b1 + w * 0.2965164
		b2 = 0.57000 * b2 + w * 1.0526913
		noise[k] = b0 + b1 + b2 + w * 0.1848
	var ng := pow(10.0, (-50.0 - _rms_db(noise)) / 20.0) # exactly -50 dBFS RMS
	for k in range(noise.size()):
		noise[k] *= ng
	var nfl: PackedFloat32Array = pm.test_evaluate(noise, 16000)
	var npeak := 0.0
	var nh := 50
	while nh < nfl.size() / 15:
		pm.test_publish(vfile, nfl.slice(nh * 15, nh * 15 + 15), true, seq)
		seq += 1
		await create_timer(0.01).timeout
		npeak = maxf(npeak, _spread(ex))
		nh += 10
	_check("room noise at -50 dBFS keeps the mouth closed", npeak < 0.05, {"peak": npeak, "noise_db": _rms_db(noise)})

	# The microphone goes quiet (muted, or the voice client stopped): the mouth closes again.
	pm.test_publish(vfile, PackedFloat32Array(), false, seq)  # wrong size: refused, the file stays at the last speech reading
	pm.test_publish(vfile, PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), false, seq + 1)
	await create_timer(0.6).timeout
	_check("a silent microphone closes the mouth", _spread(ex) < 0.02, {"spread": _spread(ex)})
	DirAccess.remove_absolute(vfile)
	await create_timer(0.2).timeout
	_check("no voice client (no file) leaves the mouth closed", _spread(ex) < 0.02, {"spread": _spread(ex)})

	_finish()
