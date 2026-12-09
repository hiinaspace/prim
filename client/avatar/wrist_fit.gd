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
## Saved beside the profile's prim-menu.json and prim-world.json as prim-fit.json, keyed by the controller profile
## actually bound (the OpenXR interaction profile path) and the hand. A file that does not parse, or a value that is
## missing, not a number or out of range, gives the defaults for that entry and never an error.

const Body := preload("res://avatar/body.gd")

## The one place the shipped wrist source is chosen: "default" (today's), "grip", "aim" or "palm".
const DEFAULT_SOURCE := "default"
const SOURCES := ["default", "grip", "aim", "palm"]

const ROLL_MAX := 45.0 # degrees
const NUDGE_MAX := 5.0 # cm
const ROLL_STEP := 1.0
const NUDGE_STEP := 0.5
const FIELDS := ["roll", "along", "across", "out"]
const FILE_VERSION := 1

## Profile families by what the bound interaction profile path contains, with the words the page shows.
const FAMILY_NAMES := {"index": "Valve Index controller", "touch": "Oculus/Meta Touch controller", "generic": "Generic controller"}

## Starting values (cm of along/across/out and roll degrees) added to the person's offset, per family and source. They are
## geometry, not measurements: grip and palm are the spec's frames themselves (zero). The aim pose sits at the controller's
## front tip, not at the palm, so it is shifted back along the fingers by about the distance from palm centre to the tip
## (Touch about 7 cm, Index about 5 cm, generic 6 cm). "default" reads the node's own pose as a grip: zero, so it is today's
## mapping exactly. To be tuned in a headset.
const PROFILE_SOURCE_NUDGE_CM := {
	"index": {"aim": {"roll": 0.0, "along": -5.0, "across": 0.0, "out": 0.0}},
	"touch": {"aim": {"roll": 0.0, "along": -7.0, "across": 0.0, "out": 0.0}},
	"generic": {"aim": {"roll": 0.0, "along": -6.0, "across": 0.0, "out": 0.0}},
}

var source := DEFAULT_SOURCE
var link := true # an edit sets both hands
var edit_side := "left"
var path := "" # where it is saved ("" = beside prim-menu.json); tests point it elsewhere
var last_error := "" # why the last load fell back (for tests and the log)
var fault := "" # PRIM_FAULT as FitDebug read it (debug builds only): fit-roll-snap, fit-offset-noop, fit-no-mirror, fit-no-table
var profile_override := {} # test hook: side -> profile path, instead of asking the XRServer
var _user := {} # profile -> side -> {roll, along, across, out}: what the person set


static func default_path() -> String:
	return preload("res://ui/voice_panel.gd").default_settings_path().get_base_dir().path_join("prim-fit.json")


func file_path() -> String:
	return path if path != "" else default_path()


# ---- profiles ---------------------------------------------------------------------------------

## The interaction profile bound to a hand ("/interaction_profiles/valve/index_controller"), "" when none is known yet.
func profile_of(side: String) -> String:
	if profile_override.has(side):
		return str(profile_override[side])
	var t := XRServer.get_tracker(StringName(side + "_hand")) as XRPositionalTracker
	return t.profile if t != null else ""


static func family_of(profile: String) -> String:
	if profile.contains("valve/index"):
		return "index"
	if profile.contains("touch"): # oculus/touch_controller, meta/touch_controller_plus, meta/touch_pro_controller, facebook/touch_controller_pro
		return "touch"
	return "generic"


static func key_of(profile: String) -> String:
	return profile if profile != "" else "generic"


func profile_name(side: String) -> String:
	var p := profile_of(side)
	var fam := family_of(p)
	if p == "":
		return "unknown (generic values)"
	if fam == "generic":
		return "generic (%s)" % p.trim_prefix("/interaction_profiles/")
	return FAMILY_NAMES[fam]


# ---- offsets ----------------------------------------------------------------------------------

static func zero() -> Dictionary:
	return {"roll": 0.0, "along": 0.0, "across": 0.0, "out": 0.0}


## What the person set for this hand on its controller profile (zeros where nothing was set).
func user_of(side: String) -> Dictionary:
	var e: Dictionary = _user.get(key_of(profile_of(side)), {}).get(side, {})
	var out := zero()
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


func _put(side: String, field: String, v: float) -> void:
	var key := key_of(profile_of(side))
	if not _user.has(key):
		_user[key] = {}
	if not _user[key].has(side):
		_user[key][side] = zero()
	_user[key][side][field] = clamp_field(field, v)


## Set one field on the edited hand (and the other when linked, with the same numbers: they are anatomical), and save.
func set_field(side: String, field: String, v: float) -> void:
	if not FIELDS.has(field) or not is_finite(v):
		return
	_put(side, field, v)
	if link:
		_put(_other(side), field, v)
	save()


## Back to the defaults for this hand (and the other when linked), and save.
func reset(side: String) -> void:
	for s in ([side, _other(side)] if link else [side]):
		var key := key_of(profile_of(s))
		if _user.has(key):
			(_user[key] as Dictionary).erase(s)
			if (_user[key] as Dictionary).is_empty():
				_user.erase(key)
	save()


## Link on: the other hand takes this hand's numbers now (one edit sets both from here on).
func set_link(on: bool, side: String) -> void:
	link = on
	if on:
		var u := user_of(side)
		for k in FIELDS:
			_put(_other(side), k, u[k])
	save()


func _other(side: String) -> String:
	return "right" if side == "left" else "left"


func is_default(side: String) -> bool:
	var u := user_of(side)
	for k in FIELDS:
		if absf(u[k]) > 1e-9:
			return false
	return true


# ---- the mapping ------------------------------------------------------------------------------

## Rotation from the pose's own frame to the grip frame (see the header): palm and aim are a grip turned -90 about X.
static func source_rotation(src: String) -> Basis:
	if src == "palm" or src == "aim":
		return Basis(Vector3.RIGHT, PI / 2.0)
	return Basis.IDENTITY


## The grip frame for this hand: what `Body.wrist_of` is given. With the default source and nothing set, `pose` itself.
func grip_for(side: String, pose: Transform3D) -> Transform3D:
	var b := base_of(side)
	var u := user_of(side)
	if fault == "fit-no-table":
		b = zero() # the profile's starting values are ignored
	if fault == "fit-offset-noop":
		u = zero() # the person's offsets never reach the body
	var rot := source_rotation(source)
	var roll: float = b["roll"] + u["roll"]
	var along: float = (b["along"] + u["along"]) * 0.01
	var across: float = (b["across"] + u["across"]) * 0.01
	var out: float = (b["out"] + u["out"]) * 0.01
	if rot == Basis.IDENTITY and roll == 0.0 and along == 0.0 and across == 0.0 and out == 0.0:
		return pose
	if fault == "fit-roll-snap":
		roll = snappedf(roll, 30.0) # a roll that jumps in 30 degree lumps
	var sx := 1.0 if side == "left" else -1.0 # the left palm faces the grip's +X, the right palm -X
	if fault == "fit-no-mirror":
		sx = 1.0 # the right hand rolls and nudges as if it were the left
	var g := Transform3D(rot, Vector3.ZERO)
	var offset := Transform3D(Basis(Vector3.UP, sx * deg_to_rad(roll)), Vector3(sx * out, -along, -across))
	return pose * g * offset


## The wrist target for a pose of this hand.
func wrist_for(side: String, pose: Transform3D) -> Transform3D:
	return Body.wrist_of(grip_for(side, pose), side == "left")


# ---- saving ------------------------------------------------------------------------------------

func save() -> bool:
	var p := file_path()
	if not p.begins_with("user://"):
		DirAccess.make_dir_recursive_absolute(p.get_base_dir())
	var f := FileAccess.open(p, FileAccess.WRITE)
	if f == null:
		push_warning("fit offsets not saved: %s" % p)
		return false
	f.store_string(JSON.stringify({"v": FILE_VERSION, "link": link, "offsets": _user}))
	f.close()
	return true


## Read the file. Anything unusable gives the defaults for that part; this never fails.
func load_saved() -> void:
	_user = {}
	last_error = ""
	var p := file_path()
	if not FileAccess.file_exists(p):
		return
	var d = JSON.parse_string(FileAccess.get_file_as_string(p))
	if not d is Dictionary:
		last_error = "not a JSON object"
		return
	if d.get("link") is bool:
		link = d["link"]
	var offs = d.get("offsets")
	if not offs is Dictionary:
		if d.has("offsets"):
			last_error = "offsets is not an object"
		return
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


## One stored entry as clean numbers, or {} when any value is not a finite number inside its range.
static func _clean(e) -> Dictionary:
	if not e is Dictionary:
		return {}
	var out := zero()
	for k in FIELDS:
		if not e.has(k):
			continue
		var v = e[k]
		if not (v is float or v is int) or not is_finite(float(v)):
			return {}
		var lim := ROLL_MAX if k == "roll" else NUDGE_MAX
		if absf(float(v)) > lim:
			return {}
		out[k] = float(v)
	return out
