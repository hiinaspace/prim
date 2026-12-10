extends Control
## The mute hint: a small microphone icon, not a text pill. It appears when you talk with the
## microphone muted (and for a moment when mute changes), holds, then fades: all of that is the
## tree's `hud` (visible, opacity, reason), copied here, so what the dump says is what is drawn.
##
## Two places it can sit, one icon:
##   - on the desktop (the default): a square in the window, centered 20% from the left and 15%
##     from the bottom, 6.7% of the window's height tall;
##   - in the headset (`setup_head`): a 5.1 cm quad on the camera, 17.5 cm left, 17 cm below the
##     view centre and 50 cm ahead, so it follows the head and stays in the same place in view.
## Both are drawn at alpha 0.67 times the tree's opacity, red while the microphone is muted (the
## hint's reasons "speaking_muted" and "muted") and white for the "Mic on" moment. A slash
## through the microphone says "muted"; no slash says "on". The sizes and the place are the
## ones Basis's own HUD is known to use;
## the picture is drawn in code below, nothing borrowed. In the headset the icon's place also
## drifts slowly (ui/hud_drift.gd, under 0.05 degrees a second) so that no OLED pixel is lit for
## hours; the desktop icon stays put.
##
## `dump_line()` reports what the Controls really are (visible, modulate alpha, the reason), in
## the format of prim-view's `hud_line`; the text is the tree's, kept for that line and as the
## icon's hover text, since nothing is drawn with it.

const ALPHA := 0.67
const SCREEN_X := 0.20 # of the window's width, from the left
const SCREEN_Y_UP := 0.15 # of the window's height, from the bottom
const SCREEN_HEIGHT := 0.067 # the icon's side, of the window's height
const HEAD_SIZE := 0.051 # metres
const HEAD_OFFSET := Vector3(-0.175, -0.17, -0.5) # camera-local, -Z is ahead
const RED := Color(0.95, 0.25, 0.22)
const WHITE := Color(1, 1, 1)
const TEX_PX := 128
const Drift := preload("res://ui/hud_drift.gd")
const Body := preload("res://avatar/body.gd")

static var _tex := {}
## The clocks the drift reads (seams for tests): the wall clock once, when the icon is put on the
## head, to start at a different place each launch; then only the steady tick counter, so a
## correction of the system clock cannot make the icon jump.
static var wall_clock: Callable = Callable(Time, "get_unix_time_from_system")
static var ticks_msec: Callable = Callable(Time, "get_ticks_msec")

var kind := "mute"
var reason := ""
var text := ""
var shown := false # the tree wants the icon on (before the menu hides it)
var suppressed := false: # the menu is open: the icon steps aside (headset; the desktop holder hides itself)
	set(v):
		suppressed = v
		_refresh()
var view_override := Vector2.ZERO # (tests: a headless window is 64 x 64)
## The clock (seconds) that the headset icon's slow drift reads (ui/hud_drift.gd); negative means
## the wall clock. Tests set it.
var drift_t := -1.0
var _drift_phase := 0.0
var _drift_start_ms := 0
var _icon: TextureRect
var _head: MeshInstance3D
var head_k := 1.0 # the world scale of the tracked space (set by the VR menu): the head icon is drawn that much nearer and smaller, so it is where it was to the person
var _head_mat: StandardMaterial3D
var _opacity := 0.0
var _slashed := true
var _tint := RED


func _init() -> void:
	name = "MuteHud"
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	set_anchors_preset(Control.PRESET_FULL_RECT)
	_icon = TextureRect.new()
	_icon.name = "Icon"
	_icon.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_icon.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	_icon.stretch_mode = TextureRect.STRETCH_SCALE
	_icon.texture_filter = CanvasItem.TEXTURE_FILTER_LINEAR_WITH_MIPMAPS
	_icon.texture = texture(true)
	add_child(_icon)
	visible = false
	modulate.a = 0.0


## The picture: a microphone, with a slash when `slashed`. White on transparent; the tint is the
## node's colour. Drawn once per variant from a distance field, so any size stays smooth.
static func texture(slashed: bool) -> ImageTexture:
	if _tex.has(slashed):
		return _tex[slashed]
	var img := Image.create(TEX_PX, TEX_PX, true, Image.FORMAT_RGBA8)
	for y in TEX_PX:
		for x in TEX_PX:
			var p := Vector2((x + 0.5) / TEX_PX, (y + 0.5) / TEX_PX)
			var a := _coverage(_mic_distance(p))
			if slashed:
				# the slash cuts a gap in the microphone along itself, then is drawn over the gap
				var s := _slash_distance(p)
				a = maxf(minf(a, _coverage(0.065 - s)), _coverage(s - 0.035))
			img.set_pixel(x, y, Color(1, 1, 1, a))
	img.generate_mipmaps()
	var t := ImageTexture.create_from_image(img)
	_tex[slashed] = t
	return t


## A signed distance (inside negative, in the unit square) as coverage: a pixel wide edge.
static func _coverage(d: float) -> float:
	return clampf(0.5 - d * TEX_PX, 0.0, 1.0)


static func _seg(p: Vector2, a: Vector2, b: Vector2) -> float:
	var pa := p - a
	var ba := b - a
	var h := clampf(pa.dot(ba) / ba.dot(ba), 0.0, 1.0)
	return (pa - ba * h).length()


## Negative inside the microphone: the capsule, the cradle under it, the stem and the foot.
static func _mic_distance(p: Vector2) -> float:
	var body := _seg(p, Vector2(0.5, 0.26), Vector2(0.5, 0.44)) - 0.13
	# the cradle: the lower half of a ring around the capsule's lower end
	var c := Vector2(0.5, 0.44)
	var ring := absf((p - c).length() - 0.23) - 0.032
	ring = maxf(ring, c.y - p.y) # only below the centre
	var stem := _seg(p, Vector2(0.5, 0.67), Vector2(0.5, 0.80)) - 0.03
	var foot := _seg(p, Vector2(0.37, 0.82), Vector2(0.63, 0.82)) - 0.03
	return minf(minf(body, ring), minf(stem, foot))


## Distance from the slash line (from the top left to the bottom right).
static func _slash_distance(p: Vector2) -> float:
	return _seg(p, Vector2(0.2, 0.14), Vector2(0.8, 0.88))


## Put the icon on the camera (the headset): a small unshaded quad, drawn over the world.
func setup_head(camera: Node3D) -> void:
	_drift_phase = float(wall_clock.call())
	_drift_start_ms = int(ticks_msec.call())
	_head = MeshInstance3D.new()
	_head.name = "MuteIcon"
	var q := QuadMesh.new()
	q.size = Vector2(HEAD_SIZE, HEAD_SIZE)
	_head.mesh = q
	_head_mat = StandardMaterial3D.new()
	_head_mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	_head_mat.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA
	_head_mat.no_depth_test = true # 0.5 m in front of the eyes: a wall must not cut it
	_head_mat.render_priority = 100
	_head_mat.albedo_texture = texture(true)
	_head_mat.albedo_color = Color(RED.r, RED.g, RED.b, 0.0)
	_head_mat.texture_filter = BaseMaterial3D.TEXTURE_FILTER_LINEAR_WITH_MIPMAPS
	_head.material_override = _head_mat
	_head.position = HEAD_OFFSET
	_head.visible = false
	_head.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	_head.layers = Body.NO_MIRROR # a hint for the player, not in a mirror
	camera.add_child(_head)
	_icon.visible = false
	# In the headset this node is not in the tree (only the icon is), so the drift rides the frame signal.
	_head.tree_entered.connect(func():
		if not _head.get_tree().process_frame.is_connected(_drift_frame):
			_head.get_tree().process_frame.connect(_drift_frame))
	if _head.is_inside_tree() and not _head.get_tree().process_frame.is_connected(_drift_frame):
		_head.get_tree().process_frame.connect(_drift_frame)


## Copy the tree's hud onto the Controls.
func apply(h: Dictionary) -> void:
	kind = str(h.get("kind", "mute"))
	reason = str(h.get("reason", ""))
	text = str(h.get("text", ""))
	_opacity = float(h.get("opacity", 0.0))
	modulate.a = _opacity
	shown = bool(h.get("visible", false)) and _opacity > 0.0
	# red while the room cannot hear you (muted), white for the moment the mic opens
	var on := reason == "unmuted"
	_slashed = not on
	_tint = WHITE if on else RED
	_refresh()


func _refresh() -> void:
	if _icon == null:
		return
	visible = shown
	tooltip_text = text
	_icon.texture = texture(_slashed)
	_icon.modulate = Color(_tint.r, _tint.g, _tint.b, ALPHA)
	_layout()
	if _head != null:
		_head.visible = shown and not suppressed
		_head_mat.albedo_texture = texture(_slashed)
		_head_mat.albedo_color = Color(_tint.r, _tint.g, _tint.b, ALPHA * _opacity)


## The window's size decides the icon's place (every frame: it is a few comparisons).
func _layout() -> void:
	if _head != null:
		return
	var vp := view_override
	if vp == Vector2.ZERO:
		if not is_inside_tree() or get_viewport() == null:
			return
		vp = get_viewport().get_visible_rect().size
	var side := roundf(vp.y * SCREEN_HEIGHT)
	_icon.size = Vector2(side, side)
	_icon.position = Vector2(vp.x * SCREEN_X, vp.y * (1.0 - SCREEN_Y_UP)) - _icon.size / 2.0


## Anti burn-in: the headset icon's place in view wanders by a degree or so, over minutes.
func _drift_frame() -> void:
	if _head == null or not is_instance_valid(_head):
		return
	var t := drift_t if drift_t >= 0.0 else _drift_phase + float(int(ticks_msec.call()) - _drift_start_ms) / 1000.0
	_head.position = Drift.shift(HEAD_OFFSET, t) * head_k
	_head.scale = Vector3.ONE * head_k


func _process(_dt: float) -> void:
	_layout()


## What the icon is drawn with, for tests: whether it is on screen (desktop: the Control is
## visible in the tree; headset: the quad), its side in pixels (desktop) or metres (headset),
## its centre (desktop), the alpha it is really drawn with and its colour.
func icon_visible() -> bool:
	if _head != null:
		return _head.visible
	return _icon.is_visible_in_tree()


func icon_side() -> float:
	return HEAD_SIZE if _head != null else _icon.size.x


func icon_center() -> Vector2:
	return _icon.position + _icon.size / 2.0


func icon_alpha() -> float:
	if _head != null:
		return _head_mat.albedo_color.a
	return _icon.modulate.a * modulate.a


func icon_color() -> Color:
	if _head != null:
		return _head_mat.albedo_color
	return _icon.modulate


func icon_slashed() -> bool:
	return _slashed


func head_icon() -> MeshInstance3D:
	return _head


## What the Controls are, in the dump's format: hud|kind|visible|opacity|reason|text.
func dump_line() -> String:
	var vis := 1 if shown else 0
	var a := modulate.a if shown else 0.0
	return "hud|%s|%d|%.2f|%s|%s" % [kind, vis, a, reason if shown else "", text if shown else ""]
