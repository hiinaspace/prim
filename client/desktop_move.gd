extends Node
const TestHook := preload("res://avatar/test_hook.gd")
## Desktop movement for the flat-screen view: WASD or arrows walk on the floor, Q/E or
## Space/C go down/up, Shift is faster. Hold the right mouse button and drag to look; the
## left button stays free for the menu. Keys are ignored while a text field has focus.
## The pose publisher reads the camera, so moving here is what other members see.
##
## Test hook: walk(secs) strafes left/right in 1 s legs for that long (headless --walk).
## PRIM_FAULT=nomove turns all movement off (negative control for the pair check).

const SPEED := 1.6
const FAST := 4.0
const LOOK := 0.004 # radians per pixel

var camera: Camera3D
var yaw := 0.0
var pitch := 0.0
var _looking := false
var _walk_left := 0.0
var _walk_t := 0.0
var disabled := TestHook.get_hook("PRIM_FAULT") == "nomove"


func setup(cam: Camera3D) -> void:
	camera = cam
	name = "DesktopMove"
	var e := camera.global_transform.basis.get_euler()
	pitch = e.x
	yaw = e.y


func walk(secs: float) -> void:
	_walk_left = secs


## The game menu is open: it owns the keys and the mouse (see ui/room_menu.gd).
func _menu_open() -> bool:
	return get_tree().get_nodes_in_group("menu_open").size() > 0


func _typing() -> bool:
	var f := get_viewport().gui_get_focus_owner()
	return f is LineEdit or f is TextEdit


func _unhandled_input(ev: InputEvent) -> void:
	if disabled:
		return
	if _menu_open():
		_looking = false
		return
	if ev is InputEventMouseButton and ev.button_index == MOUSE_BUTTON_RIGHT:
		_looking = ev.pressed
		Input.mouse_mode = Input.MOUSE_MODE_CAPTURED if _looking else Input.MOUSE_MODE_VISIBLE
	elif ev is InputEventMouseMotion and _looking:
		yaw -= ev.relative.x * LOOK
		pitch = clampf(pitch - ev.relative.y * LOOK, -1.45, 1.45)


func _process(dt: float) -> void:
	if disabled or camera == null:
		return
	var d := Vector3.ZERO
	if _walk_left > 0.0:
		_walk_left -= dt
		_walk_t += dt
		d.x = 1.0 if fmod(_walk_t, 2.0) < 1.0 else -1.0
	elif not _typing() and not _menu_open() and get_window().has_focus():
		d.x = _axis([KEY_D, KEY_RIGHT], [KEY_A, KEY_LEFT])
		d.z = _axis([KEY_S, KEY_DOWN], [KEY_W, KEY_UP])
		d.y = _axis([KEY_E, KEY_SPACE], [KEY_Q, KEY_C])
	var basis := Basis(Vector3.UP, yaw)
	var v := basis * d
	if v.length() > 1.0:
		v = v.normalized()
	if _menu_open() and _looking:
		_looking = false
		Input.mouse_mode = Input.MOUSE_MODE_VISIBLE
	var fast := Input.is_key_pressed(KEY_SHIFT) and _walk_left <= 0.0
	camera.position += v * (FAST if fast else SPEED) * dt
	camera.position.y = clampf(camera.position.y, 0.3, 4.0)
	camera.basis = Basis.from_euler(Vector3(pitch, yaw, 0.0))


func _axis(pos: Array, neg: Array) -> float:
	var s := 0.0
	for k in pos:
		if Input.is_key_pressed(k):
			s += 1.0
			break
	for k in neg:
		if Input.is_key_pressed(k):
			s -= 1.0
			break
	return s
