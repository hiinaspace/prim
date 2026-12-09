extends RefCounted
## Device (world) scaling and the arm fit: the pure numbers, and the height sampler behind the Fit page's "Measure now".
##
## The avatar keeps its own size. The player's tracked space is scaled instead: with E_a the avatar's standing eye height
## (its head bone's height plus the eye offset, at scale 1) and E_u the person's saved standing eye height,
##
##     k = E_a / E_u
##
## and XROrigin3D.world_scale is k, so the tracked head and hands (and the stereo eye separation) live in avatar space: a person
## whose eyes are at E_u real metres has eyes at E_a world metres, and their feet, if they stand, are on the floor. A short avatar
## (k < 1) shrinks the person into the room, so the room looks big; the avatar never has to be stretched to the person.
## Seated or standing, at any start, the live head height only moves the avatar; it never decides the scale.
##
## Arm fit (from the idea of Basis's arm fit; the code is Prim's own): the person's half arm span is estimated, not measured,
## as ARM_HALF_SPAN_PER_EYE x their eye height (0.45: the arm-versus-height ratio both VRChat (0.4537) and Basis (0.45) default to);
## in avatar space that is ARM_HALF_SPAN_PER_EYE x E_a (the person is scaled by k). Their arm, shoulder to wrist, is that minus half
## the avatar's own shoulder width. The avatar's arm is its upper arm plus forearm bones. The arm scale is the ratio, clamped to
## 1 +- ARM_FIT_MAX, so the hands reach the controllers when the person's arms are longer or shorter in proportion than the
## avatar's. Estimated rather than measured because a measured span needs a T-pose nothing can check (Basis's own comment), and the
## clamp bounds what a wrong estimate can do.

const DEFAULT_EYE_CM := 160.0 # an untouched install's standing eye height
const MIN_EYE_CM := 100.0 # the range the page and "Measure now" accept
const MAX_EYE_CM := 220.0
const STEP_CM := 1.0
const Guard := preload("res://avatar/avatar_guard.gd")
## World scale limits: exactly what the avatar guard lets through (a rig's eye height 0.05 m to 10 m) over the page's range (1.0 m to 2.2 m),
## so no avatar the loader accepts is silently given a different scale than its size asks for.
const K_MIN := Guard.MIN_EYE_HEIGHT / (MAX_EYE_CM * 0.01)
const K_MAX := Guard.MAX_EYE_HEIGHT / (MIN_EYE_CM * 0.01)
const ARM_HALF_SPAN_PER_EYE := 0.45
const ARM_FIT_MAX := 0.10
const NEAR_PLANE := 0.05 # the XR camera's near plane at world scale 1: k x this, so 0.25 m at k = 5 and 0.5 m at the limit of 10
const NEAR_MIN := 0.001 # the smallest near plane the camera takes
const NEAR_MAX := 1.0

## The world scale as the scene takes it (the pointer's cutoff and the menu's stub, walking speed): the one limit, never a second floor.
static func scene_k(world_scale_now: float) -> float:
	if not is_finite(world_scale_now):
		return 1.0
	return clampf(world_scale_now, K_MIN, K_MAX)


static func near_plane(k: float) -> float:
	return clampf(NEAR_PLANE * k, NEAR_MIN, NEAR_MAX)

## Measure now: a one second average, only while a headset is on and tracking the head every frame of it, only while the head is steady,
## only when it lands in range.
const MEASURE_SECONDS := 1.0
const MIN_SAMPLES := 30 # a window needs this many frames as well as the time: one long frame is not a window
const MAX_FRAME := 0.1 # a frame longer than this (a hitch) throws the window away and starts it over
const STEADY_SPEED := 0.25 # m/s of the head, in real metres
const STEADY_SPREAD := 0.03 # m: the height samples of the window stay within this of each other


static func clamp_cm(cm: float) -> float:
	return clampf(snappedf(cm, STEP_CM), MIN_EYE_CM, MAX_EYE_CM)


## The world scale for an avatar of eye height `avatar_eye` (m) and a person of `user_eye_cm`.
static func world_scale(avatar_eye: float, user_eye_cm: float) -> float:
	if not is_finite(avatar_eye) or avatar_eye <= 0.0 or not is_finite(user_eye_cm) or user_eye_cm <= 0.0:
		return 1.0
	return clampf(avatar_eye / (user_eye_cm * 0.01), K_MIN, K_MAX)


## The arm scale for an avatar: `avatar_eye` standing eye height (m), `shoulder_w` the distance between its two upper arm bones,
## `arm_len` its upper arm plus forearm length (all at scale 1). 1.0 when anything is not usable.
static func arm_scale(avatar_eye: float, shoulder_w: float, arm_len: float) -> float:
	if not (is_finite(avatar_eye) and is_finite(shoulder_w) and is_finite(arm_len)) or avatar_eye <= 0.0 or arm_len <= 0.001:
		return 1.0
	var user_arm := ARM_HALF_SPAN_PER_EYE * avatar_eye - 0.5 * maxf(shoulder_w, 0.0)
	return clampf(user_arm / arm_len, 1.0 - ARM_FIT_MAX, 1.0 + ARM_FIT_MAX)


## One "Measure now" run. Feed it each frame with the head's real position (metres, the person's own scale: the camera's origin-local
## position divided by the world scale) and whether the head is tracked this frame; it says when it is done. `result` is then "ok" (cm
## holds the answer), "unsteady", "range" or "untracked".
class Measure extends RefCounted:
	var running := false
	var result := ""
	var cm := 0.0
	var note := "" # a plain line for the page
	var _t := 0.0
	var _ys: Array = []
	var _last := Vector3.ZERO
	var _have_last := false
	var _fast := false
	var fault := "" # PRIM_FAULT (debug builds only): measure-norange, measure-nosteady, measure-shortwindow

	func start() -> void:
		running = true
		result = ""
		cm = 0.0
		_t = 0.0
		_ys = []
		_have_last = false
		_fast = false
		note = "Stand upright and look ahead. Hold still."

	func cancel() -> void:
		running = false
		note = ""

	## Returns true on the frame the run finishes.
	func tick(dt: float, head: Vector3, tracked := true) -> bool:
		if not running or dt <= 0.0:
			return false
		if not tracked and fault != "measure-untracked":
			return _finish("untracked", 0.0)
		if not head.is_finite():
			return _finish("unsteady", 0.0)
		if dt > MAX_FRAME and fault != "measure-longframe": # a hitch: what came before is not one steady second
			_ys = []
			_t = 0.0
			_have_last = false
			_fast = false
			return false
		if _have_last and head.distance_to(_last) / dt > STEADY_SPEED:
			_fast = true
		_last = head
		_have_last = true
		_ys.append(head.y)
		_t += dt
		if _t < (MEASURE_SECONDS * 0.1 if fault == "measure-shortwindow" else MEASURE_SECONDS) or (_ys.size() < MIN_SAMPLES and fault != "measure-longframe"):
			return false
		var lo := INF
		var hi := -INF
		var sum := 0.0
		for y in _ys:
			lo = minf(lo, y)
			hi = maxf(hi, y)
			sum += y
		if (_fast or hi - lo > STEADY_SPREAD) and fault != "measure-nosteady":
			return _finish("unsteady", 0.0)
		var mean_cm: float = sum / _ys.size() * 100.0
		if (mean_cm < MIN_EYE_CM or mean_cm > MAX_EYE_CM) and fault != "measure-norange":
			return _finish("range", mean_cm)
		return _finish("ok", clampf(snappedf(mean_cm, STEP_CM), MIN_EYE_CM, MAX_EYE_CM))

	func _finish(r: String, v: float) -> bool:
		running = false
		result = r
		cm = v
		match r:
			"ok":
				note = "Standing eye height set to %d cm." % roundi(v)
			"unsteady":
				note = "Your head moved too much. Hold still and try again."
			"untracked":
				note = "Your headset lost tracking during the measurement. Nothing was changed."
			_:
				note = "That reads %d cm, outside %d to %d cm. Nothing was changed." % [roundi(v), roundi(MIN_EYE_CM), roundi(MAX_EYE_CM)]
		return true
