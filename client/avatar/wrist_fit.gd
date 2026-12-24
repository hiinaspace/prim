extends RefCounted
## The wrist mapping: which tracked pose drives the avatar's wrist, and the per-controller, per-hand offset on it.
##
##   wrist target = Body.wrist_of( pose x SOURCE_FRAME x OFFSET )
##
## `pose` is the transform of the hand node (its `pose` is the chosen source: grip, aim or palm; "default" is the
## node's own pose, which the action map binds to aim and which has always been read as a grip).
## `wrist_of` is the one place that knows where the humanoid wrist sits on a grip frame (6 cm back along grip +Y,
## and the humanoid axes); everything here only builds the grip frame it is given.
##
## The grip frame (OpenXR 1.1, "Standard pose identifiers"): +X is the palm normal (away from the palm in the left
## hand, into the palm in the right: so the left palm faces +X and the right palm faces -X), -Z runs from the little
## finger to the thumb through the fist, +Y = Z x X. With the hand flat that puts the fingers along -Y, the thumb
## along -Z, and the wrist toward +Y. The palm pose (grip_surface / palm_ext): +X as for grip, -Z along the fingers,
## +Y toward the thumb. So palm = grip x Rx(-90 deg), the same for both hands: SOURCE_FRAME for palm is Rx(+90 deg).
## The aim pose (+Y up, -Z forward) is, in a handshake grip with a neutral wrist, the same frame as the palm pose
## (thumb up, fingers forward), so aim gets the palm's rotation, plus a shift back from the controller's tip to
## the palm (PROFILE_SOURCE_NUDGE_CM).
##
## OFFSET is in anatomical terms, the same numbers for both hands, so "mirror to the other hand" is a plain copy:
##   roll   degrees about the forearm axis; positive turns the palm up (supination), both hands
##   along  cm toward the fingertips, across  cm toward the thumb, out  cm out of the palm
## It is the profile's default for that source (the table below) plus what the person set, which is what is saved.
## Roll turns about the grip's Y axis, and the wrist lies on that axis, so a roll never moves the wrist.
##
## "default" (Old (aim)) reads the hand node's pose, which the action map binds to aim, as a grip. Its offsets still
## act on the anatomical axes: the offset is conjugated by the same Rx(+90) as aim's, so with nothing set the very
## transform it was given comes back, and with something set Forward is along the fingers whatever the source.
##
## Saved beside the profile's prim-menu.json and prim-world.json as prim-fit.json, keyed by the controller profile
## actually bound (the OpenXR interaction profile path) and the hand, together with the wrist source chosen for that
## profile (so offsets tuned on Grip are not applied to Today's after a restart). Nothing is saved, and the offsets
## cannot be edited, while a hand's profile is unbound ("" or /interaction_profiles/none): the Fit page asks the person
## to pick the controller up. Writes are atomic (a temp file in the same directory, then a rename), skipped when
## nothing changed, and made only on commit events (a slider released, a button, the client exiting: see flush), never
## while a slider is dragged and never on a timer. A file that does not parse gives the
## defaults; within a readable file a bad field is clamped (out of range) or dropped (not a number), never the whole hand.
##
## Per frame: LocalBody reads `active` (one cached boolean) and goes on with main's code when it is false (the source is
## Today's and the hand has no offset set); the cache is recomputed only on a profile change, a setting change or a load.

signal source_changed

const Body := preload("res://avatar/body.gd")
const FitScale := preload("res://avatar/fit_scale.gd")

## The one place the shipped wrist source is chosen: "grip", "aim", "palm" or "default" (the old mapping: the hand node's
## own pose, which the action map binds to aim, read as a grip; the Fit page calls it "Old (aim)"). Grip since the first
## headset pass: it felt close to other VR social apps, the old one did not.
const DEFAULT_SOURCE := "grip"
const SOURCES := ["default", "grip", "aim", "palm"]

const ROLL_MAX := 45.0 # degrees
const NUDGE_MAX := 5.0 # cm
const ROLL_STEP := 1.0
const NUDGE_STEP := 0.5
const FIELDS := ["roll", "along", "across", "out"]
const FILE_VERSION := 3
const UNBOUND := "/interaction_profiles/none" # what a runtime reports for a hand with no controller bound

## Interaction profile families by their exact paths. Anything else that is bound is "generic".
const FAMILIES := {
	"/interaction_profiles/valve/index_controller": "index",
	"/interaction_profiles/oculus/touch_controller": "touch",
	"/interaction_profiles/meta/touch_controller_plus": "touch",
	"/interaction_profiles/meta/touch_pro_controller": "touch",
	"/interaction_profiles/facebook/touch_controller_pro": "touch",
	"/interaction_profiles/valve/frame_controller_valve": "frame",
}
const FAMILY_NAMES := {"index": "Valve Index controller", "touch": "Oculus/Meta Touch controller", "frame": "Steam Frame controller", "generic": "Generic controller"}

## Starting values (cm of along/across/out and roll degrees) added to the person's offset, per family and source. They are
## geometry, not measurements: grip and palm are the spec's frames themselves (zero). The aim pose sits at the controller's
## front tip, not at the palm, so it is shifted back along the fingers by about the distance from palm centre to the tip
## (Touch about 7 cm, Index about 5 cm, generic 6 cm). "default" reads the node's own pose as a grip: zero, so it is today's
## mapping exactly. To be tuned in a headset.
## "frame" + "grip": measured against VRChat on 2026-12-16 (tools/test-fit-vrc-defaults.py pins these to the
## fixture). VRChat puts the avatar's wrist 2.0 cm per metre of avatar eye height above the tracked hand point (the back of the hand, palm
## down) and 2.8 cm per metre behind it; for a 171 cm person (the reference the numbers are in) that is 3.5 cm and 4.75 cm of real hand,
## against Prim's 6 cm back. So out -3.5 and along +1.25 (the 6 cm back is Body.wrist_of's and stays). The sideways component (about 3.6 cm per
## metre, both hands to the same side in the recording: not mirror-symmetric, so not trusted) and roll are NOT set. The recording's controller was
## labelled "Touch" and most likely was a Frame controller (S owns Index and Frame): Index and Touch stay at zero until measured.
const PROFILE_SOURCE_NUDGE_CM := {
	"frame": {"grip": {"roll": 0.0, "along": 1.25, "across": 0.0, "out": -3.5}},
	"index": {"aim": {"roll": 0.0, "along": -5.0, "across": 0.0, "out": 0.0}},
	"touch": {"aim": {"roll": 0.0, "along": -7.0, "across": 0.0, "out": 0.0}},
	"generic": {"aim": {"roll": 0.0, "along": -6.0, "across": 0.0, "out": 0.0}},
}

var source := DEFAULT_SOURCE
var height_cm := FitScale.DEFAULT_EYE_CM # the person's standing eye height (saved; the default until they set it)
var height_set := false # the person set it (so the file holds it)
var arm_fit := true # the arm fit (avatar/fit_scale.gd), saved
var scale_k := 1.0 # world scale (avatar space per real metre): the centimetre offsets below are on the person's real hand, so they act k times as far in avatar space
var link := true # an edit sets both hands
var edit_side := "left"
var path := "" # where it is saved ("" = beside prim-menu.json); tests point it elsewhere
var last_error := "" # why the last load fell back (for tests and the log)
var fault := "" # PRIM_FAULT as FitDebug read it (debug builds only): fit-roll-snap, fit-offset-noop, fit-no-mirror, fit-no-table, fit-default-axes,
# fit-load-fallback, fit-unbound-edit, fit-offset-unscaled, fit-height-unsaved, fit-height-noclamp, fit-idle-recompute, fit-unbound-save, fit-save-always, fit-save-follow, fit-load-whole, fit-source-unsaved, fit-no-commit-save, fit-fixed-tmp, fit-roll-moves-wrist, fit-unbound-mirror
var profile_override := {}: # test hook: side -> profile path, instead of asking the XRServer
	set(v):
		profile_override = v
		refresh()
var idle := true # the source is the grip frame itself (or the old mapping) and neither hand has an offset set: grip_for hands the pose back as it is, no arithmetic
var active := false # false: the source is Today's and neither hand has an offset set, so the pose goes to the body untouched
var writes := 0 # how many times the file was written (tests)
var computed := 0 # how many times grip_for did real work (tests: zero while idle)
var refreshes := 0 # how many times the cache was recomputed (tests)
var _user := {} # profile -> side -> {roll, along, across, out}: what the person set
var _src := {} # profile -> the wrist source chosen for it
var _profiles := {"left": "", "right": ""}
var _dirty := false
var _last_json := ""
var _warned := false
var _watching := {}


static func default_path() -> String:
	return preload("res://ui/voice_panel.gd").default_settings_path().get_base_dir().path_join("prim-fit.json")


func file_path() -> String:
	return path if path != "" else default_path()


# ---- profiles ---------------------------------------------------------------------------------

## Listen for controllers coming and going and for a profile being bound, so the cached profiles stay right.
func watch() -> void:
	if not XRServer.tracker_added.is_connected(_on_tracker_added):
		XRServer.tracker_added.connect(_on_tracker_added)
		XRServer.tracker_removed.connect(_on_tracker_removed)
	for side in ["left", "right"]:
		_watch_tracker(XRServer.get_tracker(StringName(side + "_hand")))
	refresh()


func _watch_tracker(t) -> void:
	if t is XRPositionalTracker and not _watching.has(t.get_instance_id()):
		_watching[t.get_instance_id()] = true
		t.profile_changed.connect(func(_p): refresh())


func _on_tracker_added(tracker_name: StringName, _type: int, _t = null) -> void:
	_watch_tracker(XRServer.get_tracker(tracker_name))
	refresh()


func _on_tracker_removed(_n: StringName, _type: int) -> void:
	refresh()


func _lookup(side: String) -> String:
	if profile_override.has(side):
		return str(profile_override[side])
	var t := XRServer.get_tracker(StringName(side + "_hand")) as XRPositionalTracker
	return t.profile if t != null else ""


## The interaction profile bound to a hand ("/interaction_profiles/valve/index_controller"), "" when none is known yet
## (cached; `refresh` re-reads it).
func profile_of(side: String) -> String:
	return _profiles[side]


static func is_bound_profile(profile: String) -> bool:
	return profile != "" and profile != UNBOUND


func is_bound(side: String) -> bool:
	return is_bound_profile(_profiles[side]) or fault == "fit-unbound-save"


static func family_of(profile: String) -> String:
	return FAMILIES.get(profile, "generic")


func profile_name(side: String) -> String:
	var p := profile_of(side)
	if not is_bound_profile(p):
		return ""
	var fam := family_of(p)
	if fam == "generic":
		return "generic (%s)" % p.trim_prefix("/interaction_profiles/")
	return FAMILY_NAMES[fam]


## Re-read the profiles and everything derived from them (the saved source, the `active` cache). Called on a
## profile-changed signal, a tracker coming or going, a setting change and a load: never per frame.
func refresh() -> void:
	refreshes += 1
	for side in ["left", "right"]:
		_profiles[side] = _lookup(side)
	var want := _derive_source()
	if want != source:
		source = want
		source_changed.emit()
	_recompute()


func _derive_source() -> String:
	for side in ["left", "right"]:
		if is_bound(side):
			var s: String = _src.get(_profiles[side], "")
			if s != "":
				return s
	return DEFAULT_SOURCE


func _recompute() -> void:
	var on := source != "default"
	for side in ["left", "right"]:
		if not on and not is_default(side):
			on = true
	for side in ["left", "right"]:
		if not on and not is_base_zero(side):
			on = true # a profile whose shipped start values for this source are not zero (the frame's grip)
	active = on or fault == "fit-idle-recompute"
	var quiet := source == "default" or source == "grip"
	for side in ["left", "right"]:
		if quiet and not (is_default(side) and is_base_zero(side)):
			quiet = false
	idle = quiet and fault != "fit-idle-recompute"


# ---- the source -------------------------------------------------------------------------------

func set_source(s: String) -> bool:
	if not SOURCES.has(s):
		return false
	if not is_bound(edit_side): # nothing to save it under: the choice would later attach to whichever controller binds first
		return false
	for side in ["left", "right"]:
		if is_bound(side):
			_src[_profiles[side]] = s
	var changed := source != s
	source = s
	_recompute()
	if changed:
		source_changed.emit()
	_mark_dirty()
	flush() # a button: saved now
	return true


# ---- offsets ----------------------------------------------------------------------------------

static func zero() -> Dictionary:
	return {"roll": 0.0, "along": 0.0, "across": 0.0, "out": 0.0}


## What the person set for this hand on its controller profile (zeros where nothing was set, or the hand is unbound).
func user_of(side: String) -> Dictionary:
	var out := zero()
	if not is_bound(side):
		return out
	var e: Dictionary = _user.get(_profiles[side], {}).get(side, {})
	for k in FIELDS:
		out[k] = float(e.get(k, 0.0))
	return out


## The starting values for this hand's profile and the wrist source in use.
func base_of(side: String, src: String = "") -> Dictionary:
	var s := src if src != "" else source
	var t: Dictionary = PROFILE_SOURCE_NUDGE_CM.get(family_of(profile_of(side)), {}).get(s, {})
	var out := zero()
	for k in FIELDS:
		out[k] = float(t.get(k, 0.0))
	return out


static func clamp_field(field: String, v: float) -> float:
	if field == "roll":
		return clampf(snappedf(v, ROLL_STEP), -ROLL_MAX, ROLL_MAX)
	return clampf(snappedf(v, NUDGE_STEP), -NUDGE_MAX, NUDGE_MAX)


## Returns whether the stored value changed.
func _put(side: String, field: String, v: float) -> bool:
	if not is_bound(side):
		return false
	var key: String = _profiles[side]
	var nv := clamp_field(field, v)
	var cur := float(_user.get(key, {}).get(side, {}).get(field, 0.0))
	if nv == cur:
		return false
	if not _user.has(key):
		_user[key] = {}
	if not _user[key].has(side):
		_user[key][side] = zero()
	_user[key][side][field] = nv
	return true


## Set one field on the edited hand (and the other when linked, with the same numbers: they are anatomical). Does nothing
## for a hand whose controller is not bound, and nothing is written when the value is the one already there.
func set_field(side: String, field: String, v: float) -> void:
	if not FIELDS.has(field) or not is_finite(v):
		return
	if not is_bound(side) and fault != "fit-unbound-edit":
		return # an edit from a hand with no controller bound must not reach the other hand through the link
	var changed := _put(side, field, v)
	if link:
		changed = _put(_other(side), field, v) or changed
	if fault == "fit-save-always":
		changed = true # the fault: every motion is a write
	if changed:
		_recompute()
		_mark_dirty()
		if fault == "fit-save-always":
			flush()


## Back to the defaults for this hand (and the other when linked): offsets and the saved wrist source.
func reset(side: String) -> void:
	if not is_bound(side) and fault != "fit-unbound-edit":
		return # the same: resetting an unbound hand must not erase a bound hand's calibration through the link
	for s in ([side, _other(side)] if link else [side]):
		if not is_bound(s):
			continue
		var key: String = _profiles[s]
		if _user.has(key):
			(_user[key] as Dictionary).erase(s)
			if (_user[key] as Dictionary).is_empty():
				_user.erase(key)
	for s in ["left", "right"]: # the source is one choice for both hands: it goes whichever hand was reset
		if is_bound(s):
			_src.erase(_profiles[s])
	var changed := source != DEFAULT_SOURCE
	source = DEFAULT_SOURCE
	_recompute()
	if changed:
		source_changed.emit()
	_mark_dirty()
	flush()


## Link on: the other hand takes this hand's numbers now (one edit sets both from here on).
## Refused (and nothing copied) when either hand has no bound controller: copying from an unbound hand would overwrite the
## other hand's calibration with zeros.
func set_link(on: bool, side: String) -> bool:
	if not is_bound(side) and fault != "fit-unbound-edit":
		return false
	if on and not (is_bound(side) and is_bound(_other(side))) and fault != "fit-unbound-mirror":
		return false
	link = on
	if on:
		var u := user_of(side)
		for k in FIELDS:
			_put(_other(side), k, u[k])
	_recompute()
	_mark_dirty()
	flush() # a button: saved now
	return true


func _other(side: String) -> String:
	return "right" if side == "left" else "left"


## The shipped start values for this hand's profile and the source in use are all zero.
func is_base_zero(side: String) -> bool:
	var b := base_of(side)
	for k in FIELDS:
		if absf(b[k]) > 1e-9:
			return false
	return true


func is_default(side: String) -> bool:
	var u := user_of(side)
	for k in FIELDS:
		if absf(u[k]) > 1e-9:
			return false
	return true


# ---- standing height and the arm fit ------------------------------------------------------------

## The person's standing eye height in cm. Clamped to the page's range (100 to 220) and whole centimetres; a value that is not a
## number is refused. Only saved on a commit (`flush`), like every other setting here. Returns whether it changed.
func set_height_cm(cm: float) -> bool:
	if not is_finite(cm):
		return false
	var v := cm if fault == "fit-height-noclamp" else FitScale.clamp_cm(cm)
	if height_set and v == height_cm:
		return false
	height_cm = v
	height_set = true
	_mark_dirty()
	return true


func set_arm_fit(on: bool) -> void:
	if on == arm_fit:
		return
	arm_fit = on
	_mark_dirty()
	flush() # a switch: saved now


# ---- the mapping ------------------------------------------------------------------------------

## Rotation from the pose's own frame to the grip frame (see the header): palm and aim are a grip turned -90 about X.
## Today's pose is the aim pose, so the offsets are expressed through it too (see grip_for).
static func source_rotation(src: String) -> Basis:
	if src == "palm" or src == "aim" or src == "default":
		return Basis(Vector3.RIGHT, PI / 2.0)
	return Basis.IDENTITY


## The grip frame for this hand: what `Body.wrist_of` is given. With the default source and nothing set, `pose` itself.
func grip_for(side: String, pose: Transform3D) -> Transform3D:
	if not active or idle:
		return pose
	computed += 1
	var b := base_of(side)
	var u := user_of(side)
	if fault == "fit-no-table":
		b = zero() # the profile's starting values are ignored
	if fault == "fit-offset-noop":
		u = zero() # the person's offsets never reach the body
	var rot := source_rotation(source)
	# the nudges are centimetres on the person's real hand: in avatar space (the tracked space is scaled by k) they are k times as far
	var kk := 1.0 if fault == "fit-offset-unscaled" else scale_k
	var roll: float = b["roll"] + u["roll"]
	var along: float = (b["along"] + u["along"]) * 0.01 * kk
	var across: float = (b["across"] + u["across"]) * 0.01 * kk
	var out: float = (b["out"] + u["out"]) * 0.01 * kk
	if source == "default" and roll == 0.0 and along == 0.0 and across == 0.0 and out == 0.0:
		return pose
	if fault == "fit-roll-snap":
		roll = snappedf(roll, 30.0) # a roll that jumps in 30 degree lumps
	var sx := 1.0 if side == "left" else -1.0 # the left palm faces the grip's +X, the right palm -X
	if fault == "fit-no-mirror":
		sx = 1.0 # the right hand rolls and nudges as if it were the left
	var g := Transform3D(rot, Vector3.ZERO)
	var offset := Transform3D(Basis(Vector3.UP, sx * deg_to_rad(roll)), Vector3(sx * out, -along, -across))
	if source == "default" and fault == "fit-default-axes":
		return pose * offset # the old behaviour: Today's offsets in the aim pose's own axes
	if source == "default":
		# The offset in the aim frame's anatomical axes, handed back as the grip Today's reads. The roll turns the hand about the
		# forearm axis through the wrist the nudges put it at, so the grip frame's origin is set from that wrist (Body.wrist_of
		# adds its offset along the turned frame's Y, which would otherwise swing the wrist about the aim origin).
		var rolled := pose * g * offset * g.affine_inverse()
		if fault == "fit-roll-moves-wrist":
			return rolled
		var left := side == "left"
		var untwisted := pose * g * Transform3D(Basis.IDENTITY, offset.origin) * g.affine_inverse()
		rolled.origin += Body.wrist_of(untwisted, left, kk).origin - Body.wrist_of(rolled, left, kk).origin
		return rolled
	return pose * g * offset


## The wrist target for a pose of this hand.
func wrist_for(side: String, pose: Transform3D) -> Transform3D:
	return Body.wrist_of(grip_for(side, pose), side == "left", 1.0 if fault == "fit-offset-unscaled" else scale_k)


# ---- saving ------------------------------------------------------------------------------------

func _serialize() -> String:
	var d := {"v": FILE_VERSION, "link": link, "offsets": _user, "sources": {} if fault == "fit-source-unsaved" else _src, "arm_fit": arm_fit}
	if height_set and fault != "fit-height-unsaved":
		d["height_cm"] = height_cm
	return JSON.stringify(d)


func _mark_dirty() -> void:
	_dirty = true


## Write now if anything changed since the last successful write. Called on commit events only: a slider released, every
## discrete button (the source, a step, mirror, reset) and the client exiting. Dirty stays set until the rename has
## succeeded, so a failed write is tried again at the next commit. There is no timer: nothing here runs per frame.
func flush() -> bool:
	if not _dirty:
		return true
	if _fault_no_commit():
		return true # the fault: a commit does not write
	if _write():
		_dirty = false
		return true
	return false


func _fault_no_commit() -> bool:
	return fault == "fit-no-commit-save"


## Save now whatever changed (it still skips an identical file).
func save() -> bool:
	_dirty = true
	return flush()


func _warn(why: String) -> bool:
	if not _warned:
		_warned = true
		push_warning("fit offsets not saved: %s" % why)
	return false


## Atomic: a temp file beside the destination, then a rename over it. Refuses a destination that is a directory or a symlink.
func _write() -> bool:
	var json := _serialize()
	if json == _last_json and fault != "fit-save-always":
		return true
	var p := file_path()
	var base := p.get_base_dir()
	var fname := p.get_file()
	if not p.begins_with("user://"):
		DirAccess.make_dir_recursive_absolute(base)
	var d := DirAccess.open(base)
	if d == null:
		return _warn("no directory " + base)
	if fault == "fit-save-follow": # the fault: write through whatever is at the destination
		var ff := FileAccess.open(p, FileAccess.WRITE)
		if ff != null:
			ff.store_string(json)
			ff.close()
		return ff != null
	if d.dir_exists(fname) or d.is_link(fname):
		return _warn("%s is a directory or a link" % p)
	# A temp name no other writer or earlier run shares (process id and random bytes), never one that already exists, and
	# removed again on any failure: an interrupted or concurrent write can neither clobber nor leave a shared file behind.
	var tmp := "%s.%d.%s.tmp" % [fname, OS.get_process_id(), Crypto.new().generate_random_bytes(8).hex_encode()]
	if fault == "fit-fixed-tmp":
		tmp = fname + ".tmp" # the fault: the fixed name
	if d.file_exists(tmp) or d.dir_exists(tmp) or d.is_link(tmp):
		return _warn("a temp file is in the way beside " + p)
	var f := FileAccess.open(base.path_join(tmp), FileAccess.WRITE)
	if f == null:
		return _warn(p)
	var ok := f.store_string(json)
	f.flush()
	f.close()
	if not ok or d.rename(tmp, fname) != OK:
		d.remove(tmp)
		return _warn("could not write " + p)
	_last_json = json
	writes += 1
	return true


## Read the file. Anything unusable gives the defaults for that part; this never fails.
func load_saved() -> void:
	_user = {}
	_src = {}
	height_cm = FitScale.DEFAULT_EYE_CM
	height_set = false
	arm_fit = true
	last_error = ""
	var p := file_path()
	if FileAccess.file_exists(p):
		var d = JSON.parse_string(FileAccess.get_file_as_string(p))
		if d is Dictionary:
			_load_dict(d)
		else:
			last_error = "not a JSON object"
	_last_json = _serialize()
	_dirty = false
	refresh()


func _load_dict(d: Dictionary) -> void:
	if d.get("link") is bool:
		link = d["link"]
	if d.get("arm_fit") is bool:
		arm_fit = d["arm_fit"]
	var h = d.get("height_cm")
	if h is float or h is int:
		if is_finite(float(h)) and (fault != "fit-load-fallback" or (float(h) >= FitScale.MIN_EYE_CM and float(h) <= FitScale.MAX_EYE_CM)): # the fault: the old behaviour, out of range falls back to the default
			height_cm = clampf(float(h), FitScale.MIN_EYE_CM, FitScale.MAX_EYE_CM) # out of range clamps into the page's range; it never falls back to the default
			height_set = true
			if height_cm != float(h):
				last_error = "height out of range, clamped"
		else:
			last_error = "height is not finite" # a value that is not a number at all is dropped: the default stays
	elif h != null:
		last_error = "bad height"
	var offs = d.get("offsets")
	if offs is Dictionary:
		for key in offs:
			if not key is String or not offs[key] is Dictionary:
				last_error = "bad entry"
				continue
			for side in ["left", "right"]:
				var e = offs[key].get(side)
				if e == null:
					continue
				var clean := _clean(e)
				if clean.is_empty():
					last_error = "bad values for %s" % key
					continue
				if not _user.has(key):
					_user[key] = {}
				_user[key][side] = clean
	elif d.has("offsets"):
		last_error = "offsets is not an object"
	var srcs = d.get("sources")
	if srcs is Dictionary:
		for key in srcs:
			if key is String and srcs[key] is String and SOURCES.has(srcs[key]):
				_src[key] = srcs[key]
			else:
				last_error = "bad source"


## One stored entry as clean numbers: a field that is not a finite number is dropped (zero), one out of range is clamped,
## the others stay. {} when the entry holds nothing but zeros (or is not an object).
func _clean(e) -> Dictionary:
	if not e is Dictionary:
		return {}
	var out := zero()
	var any := false
	for k in FIELDS:
		if not e.has(k):
			continue
		var v = e[k]
		if not (v is float or v is int) or not is_finite(float(v)):
			last_error = "bad field %s" % k
			if fault == "fit-load-whole":
				return {} # the fault: one bad field takes the whole hand with it
			continue
		var lim := ROLL_MAX if k == "roll" else NUDGE_MAX
		if absf(float(v)) > lim:
			last_error = "field %s out of range" % k
			if fault == "fit-load-whole":
				return {}
		out[k] = clampf(float(v), -lim, lim)
		any = any or out[k] != 0.0
	return out if any else {}
