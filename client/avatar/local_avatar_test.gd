extends SceneTree
## AV2 hardening oracle: a local avatar folder is the owner's disk, not trusted. Headless, no window, no network.
##
##   godot --headless --path client -s res://avatar/local_avatar_test.gd -- --dir <empty scratch dir> --out FILE
##   (tools/test-avatar-local.py drives it)
##
## Fixtures are generated here: the in-tree sample avatar copied under a scratch folder, sidecars and images written
## byte by byte, rigs mutated in code. No real avatar is read.

const Loader := preload("res://avatar/alicia_loader.gd")
const LocalAvatar := preload("res://avatar/local_avatar.gd")
const Guard := preload("res://avatar/avatar_guard.gd")
const Body := preload("res://avatar/body.gd")
const Limb := preload("res://addons/renik/renik_limb.gd")
const TestHook := preload("res://avatar/test_hook.gd")
const SidecarMaterials := preload("res://avatar/sidecar_materials.gd")

var checks: Array = []
var args := {}
var dir := ""


func _check(n: String, ok: bool, detail := {}) -> void:
	checks.append({"name": n, "pass": ok, "detail": detail})
	print("avatar-local: %s %s %s" % ["PASS" if ok else "FAIL", n, JSON.stringify(detail) if not ok else ""])


func _initialize() -> void:
	var a := OS.get_cmdline_user_args()
	var i := 0
	while i < a.size():
		args[a[i].substr(2)] = a[i + 1] if i + 1 < a.size() else ""
		i += 2
	dir = str(args.get("dir", ""))
	_run.call_deferred()


func _folder(name: String) -> String:
	var d := dir.path_join(name)
	DirAccess.make_dir_recursive_absolute(d)
	return d


func _write(path: String, bytes: PackedByteArray) -> void:
	var f := FileAccess.open(path, FileAccess.WRITE)
	f.store_buffer(bytes)
	f.close()


func _sample_in(d: String, file := "a.vrm") -> void:
	_write(d.path_join(file), FileAccess.get_file_as_bytes(Loader.ALICIA))


func _sidecar(mats: Array, extra := {}) -> PackedByteArray:
	var j := {"materials": mats}
	j.merge(extra)
	return JSON.stringify(j).to_utf8_buffer()


func _mat(key: String, tex_file: String) -> Dictionary:
	return {"key": key, "shader": "Hidden/lilToon", "floats": {}, "colors": {}, "vectors": {},
		"textures": {"_MainTex": {"scale": [1, 1], "offset": [0, 0], "texture": {"file": tex_file}}}}


## Alicia with every bone offset scaled by `all` and the legs (hips height, shins, feet) by `legs`.
func _synthetic(all: float, legs: float) -> Node3D:
	var m := Loader.instantiate()
	var sk := Loader.find_skeleton(m)
	var leg_bones := ["Hips", "LeftLowerLeg", "RightLowerLeg", "LeftFoot", "RightFoot", "LeftToes", "RightToes"]
	for bi in sk.get_bone_count():
		var rest := sk.get_bone_rest(bi)
		var o := rest.origin * all
		if sk.get_bone_name(bi) in leg_bones:
			o.y *= legs
		sk.set_bone_rest(bi, Transform3D(rest.basis, o))
		sk.set_bone_pose_position(bi, o)
	return m


func _tga(w: int, h: int) -> PackedByteArray:
	var b := PackedByteArray([0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, w, 0, h, 0, 32, 8])
	for i in w * h:
		b.append_array(PackedByteArray([200, 120, 40, 255]))
	return b


func _bmp(w: int, h: int) -> PackedByteArray:
	var row := (w * 3 + 3) / 4 * 4
	var b := PackedByteArray()
	b.resize(54 + row * h)
	b[0] = 0x42
	b[1] = 0x4D
	b.encode_u32(2, b.size())
	b.encode_u32(10, 54)
	b.encode_u32(14, 40)
	b.encode_u32(18, w)
	b.encode_u32(22, h)
	b.encode_u16(26, 1)
	b.encode_u16(28, 24)
	b.encode_u32(34, row * h)
	for i in row * h:
		b[54 + i] = 100
	return b


func _png(w: int, h: int) -> PackedByteArray:
	var img := Image.create(w, h, false, Image.FORMAT_RGBA8)
	return img.save_png_to_buffer()


## A choice as the client would resolve it, then the body the client would build for it.
func _wear(d: String) -> Dictionary:
	LocalAvatar.reset()
	var c := LocalAvatar.resolve(d, "")
	LocalAvatar._choice = c
	LocalAvatar._resolved = true
	var b := LocalAvatar.body_for(true, 1.6, true)
	var notice := LocalAvatar.notice
	var have := b != null
	if have:
		b.free()
	return {"body": have, "notice": notice, "resolved_ok": c["ok"]}


func _run() -> void:
	if dir == "":
		_check("a scratch dir was given", false)
		_finish()
		return
	var priv := "PrivateCostume"
	# ---- fallback and privacy of notices
	var d1 := _folder("only-fbx")
	_write(d1.path_join(priv + ".fbx"), PackedByteArray([1, 2, 3]))
	var r := _wear(d1)
	_check("a folder without a .vrm: falls back to the default with a notice", r["body"] and not r["resolved_ok"] and r["notice"] != "", r)
	_check("notice names neither the folder nor the file", not (r["notice"] as String).contains(priv) and not (r["notice"] as String).contains(dir) and not (r["notice"] as String).contains("only-fbx"), r)
	r = _wear(dir.path_join("does-not-exist-xyz"))
	_check("a missing path: default with a notice that does not echo the path", r["body"] and r["notice"] != "" and not (r["notice"] as String).contains("does-not-exist-xyz"), r)

	var good := _folder("good")
	_sample_in(good, "Secret Name.vrm")
	r = _wear(good)
	_check("a plain folder with a .vrm loads (no notice)", r["body"] and r["resolved_ok"] and r["notice"] == "", r)

	# ---- sidecar bounds and validity: all fall back with a notice, none crash or hang
	var cases := {
		"huge sidecar": PackedByteArray(),
		"invalid json": "{ not json".to_utf8_buffer(),
		"wrong shape": "[1,2,3]".to_utf8_buffer(),
	}
	var huge := PackedByteArray()
	huge.resize(Guard.MAX_SIDECAR_BYTES + 1)
	huge.fill(0x20)
	cases["huge sidecar"] = huge
	for label in cases:
		var d := _folder("sc-" + str(label).replace(" ", "-"))
		_sample_in(d)
		_write(d.path_join("prim.json"), cases[label])
		r = _wear(d)
		var n: String = r["notice"]
		_check("sidecar: %s -> default avatar with a notice" % label, r["body"] and n != "" and n.contains("sidecar"), r)
		_check("sidecar: %s -> notice leaks no names" % label, not n.contains("SecretMatKey") and not n.contains(dir), {"notice": n})

	# one malformed material (or surplus ones) skips that material, counted, and the avatar is still worn
	var good_mat := _mat("Fine", "")
	good_mat["textures"] = {}
	var dm := _folder("sc-bad-material")
	_sample_in(dm)
	_write(dm.path_join("prim.json"), _sidecar([{"key": "SecretMatKey", "shader": 5}, {"key": "SecretMatKey2", "shader": "x", "floats": {}, "colors": {"_Color": [1]}, "vectors": {}, "textures": {}}, good_mat]))
	var cm := Guard.clean_sidecar(JSON.parse_string(FileAccess.get_file_as_string(dm.path_join("prim.json"))))
	_check("clean_sidecar keeps the good material and counts the malformed ones", cm["skipped"] == 2 and (cm["sidecar"]["materials"] as Array).size() == 1, {"skipped": cm["skipped"]})
	var many: Array = []
	for k in Guard.MAX_MATERIALS + 3:
		many.append(good_mat)
	var cmany := Guard.clean_sidecar({"materials": many})
	_check("materials over the cap are dropped and counted", (cmany["sidecar"]["materials"] as Array).size() == Guard.MAX_MATERIALS and cmany["skipped"] == 3)
	LocalAvatar.reset()
	var cres := LocalAvatar.resolve(dm, "")
	LocalAvatar._choice = cres
	LocalAvatar._resolved = true
	var bm := LocalAvatar.body_for(true, 1.6, true)
	var have_custom: bool = bm != null and bm.model.has_meta("prim_materials")
	_check("a sidecar with malformed materials still wears the avatar, with a counted notice and no names",
		have_custom and LocalAvatar.notice.contains("2 material(s)") and not LocalAvatar.notice.contains("SecretMatKey"), {"notice": LocalAvatar.notice, "custom": have_custom})
	if bm != null:
		bm.free()

	# a sidecar that is a symlink, and a .vrm that is a symlink (skipped when the platform cannot make one)
	var dl := _folder("link-sidecar")
	_sample_in(dl)
	_write(dir.path_join("real-sidecar.json"), _sidecar([]))
	if OS.execute("ln", ["-s", dir.path_join("real-sidecar.json"), dl.path_join("prim.json")]) == 0:
		var c := LocalAvatar.resolve(dl, "")
		_check("a symlinked sidecar is not used", c["ok"] and c["sidecar"] == "", {"sidecar": c["sidecar"] != ""})
		var dv := _folder("link-vrm")
		if OS.execute("ln", ["-s", good.path_join("Secret Name.vrm"), dv.path_join("x.vrm")]) == 0:
			var c2 := LocalAvatar.resolve(dv, "")
			_check("a symlinked .vrm is refused with a notice", not c2["ok"] and LocalAvatar.notice != "", {"notice": LocalAvatar.notice})

	# ---- eye height that makes the fit divisor zero (sidecar) and a degenerate rig: default avatar, notice
	var m0 := Loader.instantiate()
	var sk0 := Loader.find_skeleton(m0)
	var head_y := sk0.get_bone_global_rest(sk0.find_bone("Head")).origin.y
	m0.free()
	var de := _folder("eye-zero")
	_sample_in(de)
	_write(de.path_join("prim.json"), _sidecar([], {"avatar": {"view_position_root_local": [0, 0, 0], "head_bone_world": [0, head_y, 0]}}))
	r = _wear(de)
	_check("a sidecar eye offset that zeroes the eye height -> default avatar with a notice", r["body"] and r["notice"] != "", r)

	var mut := Loader.instantiate()
	var msk := Loader.find_skeleton(mut)
	_check("the default avatar's rig validates", Guard.rig_problem(msk, Loader.REQUIRED, Body.VIEW_OFFSET) == "")
	var lower := msk.find_bone("LeftLowerArm")
	var saved := msk.get_bone_rest(lower)
	msk.set_bone_rest(lower, Transform3D(saved.basis, Vector3.ZERO))
	_check("a zero-length upper arm is rejected", Guard.rig_problem(msk, Loader.REQUIRED, Body.VIEW_OFFSET) != "")
	msk.set_bone_rest(lower, saved)
	var foot := msk.find_bone("RightFoot")
	var fsaved := msk.get_bone_rest(foot)
	msk.set_bone_rest(foot, Transform3D(Basis.from_scale(Vector3(1, 0, 1)), fsaved.origin))
	_check("a singular rest basis is rejected", Guard.rig_problem(msk, Loader.REQUIRED, Body.VIEW_OFFSET) != "")
	msk.set_bone_rest(foot, Transform3D(fsaved.basis, Vector3(NAN, 0, 0)))
	_check("a non-finite rest transform is rejected", Guard.rig_problem(msk, Loader.REQUIRED, Body.VIEW_OFFSET) != "")
	msk.set_bone_rest(foot, fsaved)
	var kn := msk.find_bone("RightLowerLeg")
	var ksaved := msk.get_bone_rest(kn)
	msk.set_bone_rest(kn, Transform3D(ksaved.basis, Vector3.ZERO))
	_check("a zero-length thigh (coincident hip and knee) is rejected", Guard.rig_problem(msk, Loader.REQUIRED, Body.VIEW_OFFSET) != "")
	msk.set_bone_rest(kn, ksaved)
	_check("an eye offset cancelling the head height is rejected", Guard.rig_problem(msk, Loader.REQUIRED, Vector3(0, -head_y, 0)) != "")
	var bb := Body.new()
	var vo := Vector3(0, -head_y, 0)
	mut.set_meta("prim_view_offset", vo)
	var ok: bool = bb.adopt_model(mut, true, 1.6, false)
	_check("Body.adopt_model refuses a zero eye-height divisor (no NaN scale)", not ok, {"error": Loader.last_error})
	bb.free()
	# bypass: the divisions themselves stay finite
	var limb := Limb.new()
	var t := limb.trig_angles(Vector3.ZERO, Vector3(0, 0.3, 0), Vector3(0, 0.3, 0))
	var t2 := limb.trig_angles(Vector3(0, 0.3, 0), Vector3(0, 0.3, 0), Vector3.ZERO)
	_check("the limb solve gives finite angles for zero-length segments or target", is_finite(t.x) and is_finite(t.y) and is_finite(t2.x) and is_finite(t2.y), {"t": [t.x, t.y], "t2": [t2.x, t2.y]})
	limb.free()
	var rb := Body.new()
	var rm := Loader.instantiate()
	rb.adopt_model(rm, true, 1.6, true)
	var before := rb.model_scale
	rb.fit_ref = 1.0
	rb.refit(NAN)
	rb.refit(-1.0)
	_check("refit ignores a non-finite or non-positive height", rb.model_scale == before, {"scale": rb.model_scale})
	rb.free()

	# ---- textures: containment, size, dimensions, aggregate
	var td := _folder("tex")
	DirAccess.make_dir_recursive_absolute(td.path_join("tex"))
	_write(td.path_join("tex/ok.png"), _png(4, 4))
	_write(dir.path_join("outside.png"), _png(4, 4))
	# one fixture per accepted format (header bounded, then decoded), and the same format with a header claiming 60000 px
	var tiny := Image.create(4, 4, false, Image.FORMAT_RGBA8)
	tiny.fill(Color(0.2, 0.5, 0.8, 1.0))
	var fx := {
		"png": _png(4, 4),
		"jpg": tiny.save_jpg_to_buffer(),
		"webp-lossy": tiny.save_webp_to_buffer(true, 0.8),
		"webp-lossless": tiny.save_webp_to_buffer(false),
		"tga": _tga(2, 2),
	}
	var skipped_fmt := {"bmp": _bmp(2, 2), "dds": tiny.save_dds_to_buffer()}
	for f in fx:
		_write(td.path_join("tex/fx-%s.%s" % [f, str(f).get_slice("-", 0)]), fx[f])
	var big_dims := _png(4, 4)
	for k in 4:
		big_dims[16 + k] = [0, 0, 0xEA, 0x60][k]
		big_dims[20 + k] = [0, 0, 0xEA, 0x60][k]
	_write(td.path_join("tex/huge-dims.png"), big_dims)
	var fat := PackedByteArray()
	fat.resize(2000)
	_write(td.path_join("tex/fat.png"), fat)
	_write(td.path_join("tex/garbage.png"), "not an image".to_utf8_buffer())
	var linked := false
	if OS.execute("ln", ["-s", dir.path_join("outside.png"), td.path_join("tex/link.png")]) == 0:
		linked = true
	var sm := SidecarMaterials.new({"materials": []}, td)
	_check("a texture inside the folder loads", sm._load_tex("tex/ok.png") != null)
	for f in fx:
		var ext := str(f).get_slice("-", 0)
		_check("format %s: header bounded and decoded" % f, sm._load_tex("tex/fx-%s.%s" % [f, ext]) != null, {"info": Guard.image_info(fx[f], ext)})
	for f in ["tga"]:
		var bigb: PackedByteArray = fx[f].duplicate()
		var off: int = {"tga": 12, "bmp": 18, "dds": 16}[f]
		bigb[off] = 0x60
		bigb[off + 1] = 0xEA # 60000, little endian, 16 bits (the high bytes are already 0)
		bigb[off + 2] = 0
		bigb[off + 3] = 0
		if f == "tga":
			bigb[off + 2] = 2
			bigb[off + 3] = 0
		_write(td.path_join("tex/big-%s.%s" % [f, f]), bigb)
		_check("format %s: a header claiming 60000 px is refused before decoding" % f, sm._load_tex("tex/big-%s.%s" % [f, f]) == null)
	for f in skipped_fmt:
		_write(td.path_join("tex/skip.%s" % f), skipped_fmt[f])
		_check("format %s is not accepted (skipped, counted)" % f, sm._load_tex("tex/skip.%s" % f) == null)
	_write(td.path_join("tex/x.exr"), PackedByteArray([0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0]))
	_write(td.path_join("tex/x.svg"), "<svg xmlns='http://www.w3.org/2000/svg' width='999999' height='999999'/>".to_utf8_buffer())
	_check("EXR and SVG (headers not cheaply bounded) are skipped, counted by reason", sm._load_tex("tex/x.exr") == null and sm._load_tex("tex/x.svg") == null and int(sm.report["skipped_by_reason"].get("format not supported", 0)) == 4, sm.report["skipped_by_reason"])
	_check("'..' out of the folder is refused", sm._load_tex("../outside.png") == null)
	_check("'tex/../../outside.png' is refused", sm._load_tex("tex/../../outside.png") == null)
	_check("an absolute path is refused", sm._load_tex(dir.path_join("outside.png")) == null)
	_check("a backslash escape is refused", sm._load_tex("..\\outside.png") == null)
	if linked:
		_check("a symlink to a file outside is refused", sm._load_tex("tex/link.png") == null)
	_check("a PNG declaring 60000x60000 is refused before decoding", sm._load_tex("tex/huge-dims.png") == null)
	_check("a file over a size cap is refused (cap argument)", Guard.file_problem(td.path_join("tex/fat.png"), 1000) == "too large" and Guard.file_problem(td.path_join("tex/fat.png"), 5000) == "")
	_check("an undecodable file is skipped", sm._load_tex("tex/garbage.png") == null)
	var sm2 := SidecarMaterials.new({"materials": []}, td)
	sm2.decoded_total = Guard.MAX_DECODED_TOTAL - 10
	_check("the aggregate decoded-size cap stops further textures", sm2._load_tex("tex/ok.png") == null)
	var sm3 := SidecarMaterials.new({"materials": []}, td)
	for k in Guard.MAX_TEXTURES:
		sm3.tex_cache["n%d" % k] = null
	_check("the texture count cap stops further textures", sm3._load_tex("tex/ok.png") == null)
	_check("the skip warnings carry counts, not names", sm.report["skipped_textures"] >= 6)

	# a whole load with hostile texture names still wears the avatar (the textures are skipped)
	var dh := _folder("hostile-tex")
	_sample_in(dh)
	_write(dir.path_join("outside2.png"), _png(4, 4))
	_write(dh.path_join("prim.json"), _sidecar([_mat("Body", "../outside2.png")]))
	r = _wear(dh)
	_check("a sidecar naming a texture outside the folder still loads the avatar", r["body"] and r["resolved_ok"], r)

	# the owner-visible notice counts skipped textures by reason and names none
	var dn := _folder("skip-notice")
	_sample_in(dn)
	_write(dn.path_join("x.exr"), PackedByteArray([1, 2, 3]))
	_write(dn.path_join("prim.json"), _sidecar([_mat("SecretMatKey", "x.exr"), _mat("Other", "../outside2.png")]))
	var sn := SidecarMaterials.new(JSON.parse_string(FileAccess.get_file_as_string(dn.path_join("prim.json"))), dn)
	sn._load_tex("x.exr")
	sn._load_tex("../outside2.png")
	var fake := Node3D.new()
	fake.set_meta("prim_materials", {"report": sn.report})
	var note := LocalAvatar.skipped_notice(fake)
	_check("skipped-texture notice: counts by reason, no names", note.contains("2 texture") and note.contains("format not supported") and note.contains("outside the avatar folder") and not note.contains("x.exr") and not note.contains("SecretMatKey"), {"note": note})
	fake.free()

	# ---- what peers receive: rig-independent scale and hips (rigs of different rest height and leg length)
	var ref_body := Body.new()
	ref_body.adopt_model(Loader.instantiate(), true, 1.6, true)
	root.add_child(ref_body)
	var a_hips := Body.alicia_hips_rest()
	var rigs := {"alicia": [1.0, 1.0], "tall x2": [2.0, 1.0], "long legs": [1.0, 1.5], "short legs": [1.0, 0.7]}
	var snaps := {}
	for rn in rigs:
		var rb2 := _synthetic(rigs[rn][0], rigs[rn][1])
		var bd := Body.new()
		var okb: bool = bd.adopt_model(rb2, true, 1.6, false)
		_check("rig '%s' fits" % rn, okb)
		root.add_child(bd)
		var up := bd.read_snapshot(1)
		_check("rig '%s': sent scale is the default rig's for the same eye height" % rn, absf(up["scale"] - ref_body.read_snapshot(1)["scale"]) < 1e-5, {"scale": up["scale"]})
		_check("rig '%s': standing upright sends the default rig's standing hips (feet on the floor there)" % rn, (up["hips_pos"] - a_hips).length() < 1e-4, {"hips": up["hips_pos"], "want": a_hips})
		var rv := Body.new()
		rv.adopt_model(Loader.instantiate(), false, 1.6, true)
		root.add_child(rv)
		rv.apply_snapshot(up)
		var foot_y := rv.skeleton.get_bone_pose(rv.skeleton.find_bone("Hips")).origin.y
		_check("rig '%s': a default-avatar receiver stands at her own hip height, at the right size" % rn, absf(foot_y - a_hips.y) < 1e-4 and absf(rv.model_scale - ref_body.model_scale) < 1e-5, {"hips_y": foot_y, "scale": rv.model_scale})
		# a crouch to 80% of the sender's own standing hip height
		var hi := bd.skeleton.find_bone("Hips")
		bd.skeleton.set_bone_pose_position(hi, bd.hips_rest * Vector3(1, 0.8, 1))
		bd._cache_poses() # the local body reads the poses the modifiers left; refresh them by hand here
		var cr := bd.read_snapshot(2)
		_check("rig '%s': a 20%% crouch shows as a 20%% crouch" % rn, absf(cr["hips_pos"].y / a_hips.y - 0.8) < 1e-3, {"ratio": cr["hips_pos"].y / a_hips.y})
		rv.apply_snapshot(cr)
		_check("rig '%s': and the receiver's hips drop by the same 20%%" % rn, absf(rv.skeleton.get_bone_pose(rv.skeleton.find_bone("Hips")).origin.y / a_hips.y - 0.8) < 1e-3)
		snaps[rn] = up
		bd.free()
		rv.free()
	# a receiver wearing a different rig (PRIM_AVATAR_REMOTE=same) converts back to its own units
	var recv_long := Body.new()
	recv_long.adopt_model(_synthetic(1.0, 1.5), false, 1.6, false)
	root.add_child(recv_long)
	recv_long.apply_snapshot(snaps["alicia"])
	_check("a same-rig receiver stands at its own standing hips and its own scale", (recv_long.skeleton.get_bone_pose(recv_long.skeleton.find_bone("Hips")).origin - recv_long.hips_rest).length() < 1e-4 and recv_long.model_scale > 0.0, {"scale": recv_long.model_scale})
	ref_body.apply_snapshot({"scale": NAN, "root_rot": Quaternion.IDENTITY, "root_pos": Vector3.ZERO, "rots": snaps["alicia"]["rots"], "hips_pos": Vector3.ZERO})
	_check("a non-finite received scale is ignored", is_finite(ref_body.model_scale))
	ref_body.free()
	recv_long.free()

	# ---- eye and head numbers: every component finite and sane, with or without a sidecar
	for bone in ["LeftEye", "RightEye", "Head"]:
		for bad in [Vector3(INF, 0.1, 0), Vector3(0, 0.1, INF), Vector3(1e20, 0.1, 0), Vector3(0, 0.1, -1e20), Vector3(NAN, 0, 0)]:
			var em := Loader.instantiate()
			var esk := Loader.find_skeleton(em)
			var ei := esk.find_bone(bone)
			if ei < 0:
				_check("Alicia has a %s bone (fixture)" % bone, false)
				em.free()
				break
			esk.set_bone_rest(ei, Transform3D(esk.get_bone_rest(ei).basis, bad))
			var pr := Guard.rig_problem(esk, Loader.REQUIRED, Vector3.ZERO)
			var ok2: bool = Body.new().adopt_model(em, true, 1.6, false) if pr == "" else false
			_check("%s rest origin %s is refused (rig check or fit)" % [bone, bad], pr != "" or not ok2, {"problem": pr})
			if pr != "":
				em.free()
	var hv := Guard.view_problem(Vector3(INF, 0, 0), 1.0)
	_check("an infinite eye offset is refused", hv != "")
	_check("a huge eye offset in z is refused", Guard.view_problem(Vector3(0, 0, 1e20), 1.0) != "")

	# ---- the test-hook gate is the native library, not the engine build
	_check("the native library exposes is_debug_build (wiring)", ClassDB.class_exists("PrimRt") and (ClassDB.instantiate("PrimRt") as Object).has_method("is_debug_build"))
	var nat: bool = (ClassDB.instantiate("PrimRt") as Object).call("is_debug_build") if ClassDB.class_exists("PrimRt") else false
	_check("TestHook follows the native answer", TestHook.native_debug() == nat and (TestHook.get_hook("PATH") != "") == nat, {"native": nat})

	# ---- switches are inert outside a debug build
	_check("a test switch reads as empty when the build is not a debug build", TestHook.get_hook("PATH", false) == "")
	_check("and is honoured in a debug build", TestHook.get_hook("PATH", true) != "")
	_finish()


func _finish() -> void:
	var fails := 0
	for c in checks:
		if not c["pass"]:
			fails += 1
	var f := FileAccess.open(args.get("out", "/tmp/avatar-local.json"), FileAccess.WRITE)
	f.store_string(JSON.stringify({"checks": checks, "failures": fails}, "\t"))
	f.close()
	print("avatar-local: %d checks, %d failed" % [checks.size(), fails])
	quit(1 if fails > 0 else 0)
