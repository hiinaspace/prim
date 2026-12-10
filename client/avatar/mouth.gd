extends Node
## My own avatar's mouth. The voice client (`prim voice`) analyses the microphone and publishes
## 15 viseme weights beside the room socket; this reads them each frame (native PrimMouth) and
## drives the worn avatar's mouth blend shapes through expressions.gd. A muted, absent or stale
## microphone reads as zeros: the mouth closes.

const Expressions := preload("res://avatar/expressions.gd")

var mouth: RefCounted # PrimMouth, null without the native library
var expr: RefCounted = Expressions.new()
var local_body
var _bound: Node = null


func setup(lb, socket_path: String) -> void:
	local_body = lb
	if not ClassDB.class_exists("PrimMouth"):
		set_process(false)
		return
	mouth = ClassDB.instantiate("PrimMouth")
	mouth.set_socket(socket_path)
	local_body.body_replaced.connect(func(): _bound = null)
	process_priority = 1100 # after the body's own update


## The oracle reads a file it wrote instead of the voice client's.
func use_file(path: String) -> void:
	if mouth != null:
		mouth.set_file(path)


func _process(delta: float) -> void:
	if mouth == null or local_body == null or local_body.body == null:
		return
	var model = local_body.body.model
	if model == null or not is_instance_valid(model):
		return
	if model != _bound:
		_bound = model
		expr.configure(model)
	expr.apply(mouth.weights(), delta)
