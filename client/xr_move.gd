extends Node
## Movement in the headset: the left stick walks relative to where the head faces (at the desktop's
## walking speed), the right stick turns in 30 degree steps (snap turn) about the head, so you turn
## where you stand and not around the middle of the play space. Both move the XR origin, and
## everything that reads the head and hands (the pose publisher, the body) reads them through it,
## so what others see follows.
##
## The menu being open does not stop either (ui/vr_menu.gd only keeps its own buttons apart from a
## laser). No comfort vignette yet.
##
## Reads `primary`, the thumbstick action of each controller (openxr_action_map.tres), as
## XRController3D.get_vector2 does, so a test that replaces the controller tracker drives it through
## the same path a headset does.

const SPEED := 1.6 # metres per second: DesktopMove.SPEED, the desktop walk
const DEADZONE := 0.2 # of the stick's travel: below it nothing moves
const SNAP_DEG := 30.0
const SNAP_ON := 0.7 # the right stick's sideways travel that makes one turn ...
const SNAP_OFF := 0.3 # ... and the travel it must fall back under before the next

var rig # main.gd: xr_origin, xr_camera, hand_nodes
var turns := 0 # snap turns made (tests)
var _armed := true


const TestHook := preload("res://avatar/test_hook.gd")
const FitScale := preload("res://avatar/fit_scale.gd")

var debug_gate: bool = TestHook.native_debug() # tests: say the build is not a debug one (avatar/test_hook.gd)
var _fault := "" # PRIM_FAULT, debug builds only: loco-unscaled


func setup(r) -> void:
	rig = r
	_fault = TestHook.get_hook("PRIM_FAULT", debug_gate)
	name = "XrMove"


func stick(side: String) -> Vector2:
	var node: XRController3D = rig.hand_nodes.get(side)
	if node == null:
		return Vector2.ZERO
	return node.get_vector2("primary")


## A stick's travel with the dead centre cut out and the rest stretched to the full range.
static func shaped(v: Vector2) -> Vector2:
	var n := v.length()
	if n <= DEADZONE:
		return Vector2.ZERO
	return v / n * minf((n - DEADZONE) / (1.0 - DEADZONE), 1.0)


func _process(dt: float) -> void:
	if rig == null or rig.xr_origin == null or rig.xr_camera == null:
		return
	_walk(dt)
	_turn()


func _walk(dt: float) -> void:
	var s := shaped(stick("left"))
	if s == Vector2.ZERO:
		return
	var cam: Node3D = rig.xr_camera
	var fwd := -cam.global_basis.z
	fwd.y = 0.0
	if fwd.length() < 0.05: # looking straight up or down: the head's up is where "ahead" is
		fwd = cam.global_basis.y * (1.0 if cam.global_basis.z.y > 0.0 else -1.0)
		fwd.y = 0.0
	fwd = fwd.normalized()
	var right := fwd.cross(Vector3.UP)
	# The tracked space is scaled by k (avatar space per real metre): the same real walking pace is k world metres a second
	rig.xr_origin.global_position += (fwd * s.y + right * s.x) * SPEED * world_k() * dt


## The origin's world scale (1 where there is none: a test's stand-in).
func world_k() -> float:
	var o: Node3D = rig.xr_origin
	if _fault == "loco-unscaled":
		return 1.0
	if not o is XROrigin3D:
		return 1.0
	return maxf((o as XROrigin3D).world_scale, 0.05) if _fault == "k-floor-old" else FitScale.scene_k((o as XROrigin3D).world_scale) # one limit, fit_scale.gd's


func _turn() -> void:
	var x := stick("right").x
	if _armed and absf(x) >= SNAP_ON:
		_armed = false
		snap(-signf(x) * SNAP_DEG) # the stick to the right turns you to the right: a negative yaw
	elif not _armed and absf(x) <= SNAP_OFF:
		_armed = true


## Turn the play space by `deg` (counter-clockwise from above is positive) about the head.
func snap(deg: float) -> void:
	var pivot: Vector3 = rig.xr_camera.global_position
	var o: Node3D = rig.xr_origin
	var about := Transform3D(Basis(Vector3.UP, deg_to_rad(deg)), Vector3.ZERO)
	o.global_transform = Transform3D(Basis.IDENTITY, pivot) * about * Transform3D(Basis.IDENTITY, -pivot) * o.global_transform
	turns += 1
