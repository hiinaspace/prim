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
	print("lipsync: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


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

	# The microphone goes quiet (muted, or the voice client stopped): the mouth closes again.
	pm.test_publish(vfile, PackedFloat32Array(), false, seq)  # wrong size: refused, the file stays at the last speech reading
	pm.test_publish(vfile, PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), false, seq + 1)
	await create_timer(0.6).timeout
	_check("a silent microphone closes the mouth", _spread(ex) < 0.02, {"spread": _spread(ex)})
	DirAccess.remove_absolute(vfile)
	await create_timer(0.2).timeout
	_check("no voice client (no file) leaves the mouth closed", _spread(ex) < 0.02, {"spread": _spread(ex)})

	_finish()
