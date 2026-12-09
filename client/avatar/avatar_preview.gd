extends Node
## The turntable beside the menu: one avatar on a slowly turning pedestal, drawn by a camera of its own into a SubViewport
## with a World3D of its own (nothing of the room is in it, nothing of it is in the room), under neutral light, framed
## full-body by the avatar's own bounds. The menu shows `texture()`: a panel beside the menu on the desktop, a quad next to
## the menu panel in the headset (ui/room_menu.gd, ui/vr_menu.gd). It is an ordinary quad in the room, not a composition layer.
##
## The preview exists only while the Avatars page is open (avatar_picker.gd frees this node when it closes) and holds one model
## at a time: `clear()` frees it. The model is the avatar as the loader made it, in its rest pose with the arms let down, on
## layer 1 (the third-person variant: the head is drawn). The spring bones do not run. `prepare()` is the part that costs time
## and runs on the loader's thread (it only touches nodes that are not in a tree).

## Holds the arms down: a skeleton's pose is rewritten by its modifiers every frame, so the pose goes in as one.
class ArmsDown:
	extends SkeletonModifier3D
	var poses := {} # bone index -> local rotation

	func _process_modification_with_delta(_delta: float) -> void:
		var sk := get_skeleton()
		if sk == null:
			return
		for b in poses:
			sk.set_bone_pose_rotation(b, poses[b])


const TestHook := preload("res://avatar/test_hook.gd")
const SIZE := Vector2i(480, 640)
const FOV := 28.0 # vertical, degrees
const TURN := 0.6 # radians a second: one turn in about 10.5 s; the model starts facing the camera (yaw 0), so the front is what first shows
const MARGIN := 1.25 # of the avatar's height
const SIDE_PAD := 0.12 # metres around the bones' extent: hair, sleeves, a skirt
const BACKGROUND := Color(0.16, 0.17, 0.20)

var viewport: SubViewport
var camera: Camera3D
var pivot: Node3D # turns about the pedestal's axis
var pedestal: MeshInstance3D
var model: Node3D
var bounds := {}
var turned := 0.0 # radians turned since the model was shown (tests)


func _init() -> void:
	name = "AvatarPreview"
	viewport = SubViewport.new()
	viewport.name = "PreviewViewport"
	viewport.size = SIZE
	viewport.own_world_3d = true
	viewport.transparent_bg = false
	viewport.handle_input_locally = false
	viewport.gui_disable_input = true
	viewport.render_target_update_mode = SubViewport.UPDATE_ONCE # an empty pedestal-less picture, never stale memory
	add_child(viewport)
	var env := Environment.new()
	env.background_mode = Environment.BG_COLOR
	env.background_color = BACKGROUND
	env.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
	env.ambient_light_color = Color(0.92, 0.92, 0.95)
	env.ambient_light_energy = 0.55
	env.tonemap_mode = Environment.TONE_MAPPER_LINEAR
	var we := WorldEnvironment.new()
	we.environment = env
	viewport.add_child(we)
	var key := DirectionalLight3D.new() # one soft key from the front and above, no shadows
	key.rotation = Vector3(deg_to_rad(-30.0), deg_to_rad(20.0), 0.0)
	key.light_energy = 0.9
	key.light_color = Color(1.0, 0.98, 0.96)
	key.shadow_enabled = false
	viewport.add_child(key)
	var fill := DirectionalLight3D.new()
	fill.rotation = Vector3(deg_to_rad(-10.0), deg_to_rad(-140.0), 0.0)
	fill.light_energy = 0.35
	fill.light_color = Color(0.9, 0.93, 1.0)
	fill.shadow_enabled = false
	viewport.add_child(fill)
	camera = Camera3D.new()
	camera.name = "PreviewCamera"
	camera.fov = FOV
	camera.near = 0.05
	camera.far = 40.0
	camera.current = true
	viewport.add_child(camera)
	pivot = Node3D.new()
	pivot.name = "Turntable"
	viewport.add_child(pivot)
	pedestal = MeshInstance3D.new()
	pedestal.name = "Pedestal"
	var cyl := CylinderMesh.new()
	cyl.top_radius = 0.5
	cyl.bottom_radius = 0.5
	cyl.height = 0.06
	cyl.radial_segments = 48
	cyl.rings = 1
	pedestal.mesh = cyl
	var pm := StandardMaterial3D.new()
	pm.albedo_color = Color(0.40, 0.42, 0.48)
	pm.roughness = 0.9
	pedestal.material_override = pm
	pedestal.visible = false
	pivot.add_child(pedestal)
	set_process(false)


func texture() -> Texture2D:
	return viewport.get_texture()


## Put a prepared model (see `prepare`) on the pedestal and frame it; the one before it is freed.
func show_model(m: Node3D, b: Dictionary) -> void:
	clear()
	model = m
	bounds = b
	pivot.add_child(model)
	pivot.rotation = Vector3.ZERO
	turned = 0.0
	var half_h: float = b["height"] * 0.5 * MARGIN
	var half_w: float = b["half_width"]
	var aspect := float(SIZE.x) / float(SIZE.y)
	var t := tan(deg_to_rad(FOV) * 0.5)
	var dist: float = maxf(half_h / t, half_w / (t * aspect)) + b["half_depth"]
	var c: Vector3 = b["center"]
	camera.position = Vector3(c.x, c.y, c.z + dist)
	camera.rotation = Vector3.ZERO
	var r := clampf(maxf(b["half_width"], b["half_depth"]) * 0.9, 0.3, 2.0)
	(pedestal.mesh as CylinderMesh).top_radius = r
	(pedestal.mesh as CylinderMesh).bottom_radius = r
	pedestal.position = Vector3(c.x, b["floor"] - 0.03, c.z)
	pedestal.visible = true
	# the avatar turns about its own vertical axis through the middle of the pedestal: the pivot stays at the origin (where the
	# camera looks) and the model is moved so its own centre is there, however far off the origin its meshes sit
	pivot.position = Vector3(c.x, 0.0, c.z) if TestHook.get_hook("PRIM_FAULT") == "avatar-frame-origin" else Vector3.ZERO # fault: the pivot follows the model
	model.position -= Vector3(c.x, 0.0, c.z)
	pedestal.position = Vector3(0.0, b["floor"] - 0.03, 0.0)
	camera.position = Vector3(0.0, c.y, dist)
	viewport.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	set_process(true)


func clear() -> void:
	if model != null:
		pivot.remove_child(model)
		model.free()
		model = null
	bounds = {}
	pedestal.visible = false
	viewport.render_target_update_mode = SubViewport.UPDATE_ONCE
	set_process(false)


func has_model() -> bool:
	return model != null


func _process(dt: float) -> void:
	pivot.rotation.y += TURN * dt
	turned += TURN * dt


# ---- preparing a model: runs on the loader's thread, touches only nodes outside any tree ----------

## Make a freshly duplicated avatar ready to show: only its third-person variant drawn (layer 1), spring bones off, the arms
## let down from the T-pose, and its bounds: {center, floor, height, half_width, half_depth} in the model's own frame
## (the model faces +Z, which is where the camera is).
static func prepare(m: Node3D) -> Dictionary:
	_layers(m)
	var sk := _skeleton(m)
	if sk != null:
		_relax_arms(sk)
	return _bounds(m, sk)


static func _skeleton(n: Node) -> Skeleton3D:
	if n is Skeleton3D and (n as Skeleton3D).find_bone("Hips") >= 0:
		return n
	for c in n.get_children():
		var f := _skeleton(c)
		if f != null:
			return f
	return null


static func _layers(n: Node) -> void:
	if n is VRMSecondary:
		n.process_mode = Node.PROCESS_MODE_DISABLED
	if n is MeshInstance3D:
		var mi := n as MeshInstance3D
		mi.layers = 1 if mi.layers & 4 != 0 else 0 # as Body does for a remote copy: the variant with the head
		mi.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	for c in n.get_children():
		_layers(c)


## Swing each upper arm from where the T-pose has it to hanging a little away from the body. The rest pose is read from the
## skeleton (arms are along the X axis in a normalised humanoid); nothing about the rig is assumed beyond that.
static func _relax_arms(sk: Skeleton3D) -> void:
	if TestHook.get_hook("PRIM_FAULT") == "avatar-arms-out": # oracle fault: the arms stay in the T-pose
		return
	var mod := ArmsDown.new()
	mod.name = "ArmsDown"
	for side in ["Left", "Right"]:
		var up := sk.find_bone(side + "UpperArm")
		var lo := sk.find_bone(side + "LowerArm")
		if up < 0 or lo < 0:
			continue
		var a := sk.get_bone_global_rest(up)
		var b := sk.get_bone_global_rest(lo)
		var d := b.origin - a.origin
		if not d.is_finite() or d.length() < 0.01:
			continue
		d = d.normalized()
		if d.y < -0.8:
			continue # already hanging
		var away := 1.0 if d.x >= 0.0 else -1.0
		var q := Quaternion(d, Vector3(away * 0.22, -1.0, 0.0).normalized())
		var parent := sk.get_bone_parent(up)
		var pg := sk.get_bone_global_rest(parent).basis if parent >= 0 else Basis.IDENTITY
		var local := pg.inverse() * (Basis(q) * a.basis)
		var rq := local.orthonormalized().get_rotation_quaternion()
		if rq.is_finite():
			mod.poses[up] = rq
	if not mod.poses.is_empty():
		sk.add_child(mod)
	else:
		mod.free()


static func _bounds(m: Node3D, sk: Skeleton3D) -> Dictionary:
	var lo := Vector3(INF, INF, INF)
	var hi := Vector3(-INF, -INF, -INF)
	var meshes := []
	_collect_meshes(m, Transform3D.IDENTITY, meshes)
	for e in meshes:
		var box := (e[0] as MeshInstance3D).get_aabb()
		if box.size.length() <= 0.0 or not box.size.is_finite():
			continue
		var xf: Transform3D = e[1]
		for i in 8:
			var p := xf * box.get_endpoint(i)
			lo = lo.min(p)
			hi = hi.max(p)
	if not lo.is_finite() or not hi.is_finite():
		lo = Vector3(-0.4, 0.0, -0.2)
		hi = Vector3(0.4, 1.7, 0.2)
	# Sideways, the bones say where the body is once the arms are down (the T-pose's mesh box is twice as wide): the bones
	# outside the arms, and the arms hanging a little way out from the shoulder.
	if sk != null:
		var skx := _chain(m, sk)
		var cx := (lo.x + hi.x) * 0.5 # the meshes' middle: the bones are measured from it, so an avatar off the origin keeps its width
		var half := 0.0
		for side in ["Left", "Right"]:
			var up := sk.find_bone(side + "UpperArm")
			var hand := sk.find_bone(side + "Hand")
			if up >= 0 and hand >= 0:
				var o: Vector3 = sk.get_bone_global_rest(up).origin
				var len := o.distance_to(sk.get_bone_global_rest(hand).origin)
				half = maxf(half, absf((skx * o).x - cx) + len * 0.25)
		for i in sk.get_bone_count():
			var n := sk.get_bone_name(i)
			if n.contains("Arm") or n.contains("Hand") or n.contains("Thumb") or n.contains("Index") or n.contains("Middle") or n.contains("Ring") or n.contains("Little"):
				continue
			var p := skx * sk.get_bone_global_rest(i).origin
			if p.is_finite():
				half = maxf(half, absf(p.x - cx))
		lo.x = cx - half - SIDE_PAD
		hi.x = cx + half + SIDE_PAD
	var size := hi - lo
	return {"center": (lo + hi) * 0.5, "floor": lo.y, "height": maxf(size.y, 0.3), "half_width": maxf(size.x * 0.5, 0.2),
		"half_depth": maxf(size.z * 0.5, 0.1)}


## The skeleton's transform in the model's frame, from the nodes between them.
static func _chain(root: Node3D, sk: Node3D) -> Transform3D:
	var xf := Transform3D.IDENTITY
	var n: Node = sk
	while n != null and n != root:
		if n is Node3D:
			xf = (n as Node3D).transform * xf
		n = n.get_parent()
	return xf


static func _collect_meshes(n: Node, xf: Transform3D, out: Array) -> void:
	var here := xf
	if n is Node3D and n != null:
		var skinned := n is MeshInstance3D and (n as MeshInstance3D).skin != null
		if not skinned:
			here = xf * (n as Node3D).transform
		if n is MeshInstance3D and (n as MeshInstance3D).layers != 0 and (n as MeshInstance3D).mesh != null:
			out.append([n, here])
	for c in n.get_children():
		_collect_meshes(c, here, out)
