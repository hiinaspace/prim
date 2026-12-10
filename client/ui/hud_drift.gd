extends RefCounted
## Anti burn-in for anything that is locked to the head in the headset: a very slow drift of its
## place in view along a closed Lissajous path, so the same OLED pixels are not lit for hours.
##
## Use: `node.position = HudDrift.shift(base_position, clock_seconds)` each frame, where
## `base_position` is the node's camera-local place and the clock is any steadily running seconds
## value (the wall clock keeps the phase across restarts). The shift moves the node on the sphere
## around the eyes, so its distance and its size in view do not change. The function is pure, so
## tests can sample it for any time. On the desktop (`vr` false) the offset is exactly zero.
##
## The numbers: the path is 2 cycles across by 3 cycles up and down per period (a closed figure
## that fills its box rather than retracing one curve), amplitude 1 degree of visual angle
## each way (at most 1.41 degrees from the middle, at the corners), period 8 minutes. Fastest speed
## is amplitude * 2 pi / period * sqrt(2^2 + 3^2) = 0.047 degrees per second (2.8 arc minutes per
## second), under the 0.1 stated below. VRChat's
## own "Use Pixel Shifting HUD" does the same job; its wiki gives no figures, so these are ours.

const AMPLITUDE_DEG := 1.0 # each axis, peak, in degrees of visual angle
const PERIOD_S := 480.0 # the whole figure repeats after this
const FREQ_X := 2 # cycles of the horizontal motion per period
const FREQ_Y := 3 # cycles of the vertical motion per period
const PHASE_Y := PI / 4.0 # so the figure is a filled loop, not a line
const BOUND_DEG := 1.5 # the path never leaves this (the corners of the box reach 1.41)
const MAX_SPEED_DEG_S := 0.1 # the stated ceiling; the path's own peak is 0.047


## The offset in degrees (x: to the right, y: up) at clock time `t` seconds.
static func angles(t: float, vr := true) -> Vector2:
	if not vr:
		return Vector2.ZERO
	var u := fposmod(t, PERIOD_S) / PERIOD_S * TAU
	return Vector2(sin(u * FREQ_X), sin(u * FREQ_Y + PHASE_Y)) * AMPLITUDE_DEG


## `base` (a camera-local position) moved by the drift, at the same distance from the eyes.
static func shift(base: Vector3, t: float, vr := true) -> Vector3:
	if not vr:
		return base
	var a := angles(t, vr)
	var r := base.length()
	var fwd := base / r
	var right := fwd.cross(Vector3.UP)
	if right.length() < 0.001:
		right = fwd.cross(Vector3.RIGHT)
	right = right.normalized()
	var up := right.cross(fwd)
	var d := fwd + right * tan(deg_to_rad(a.x)) + up * tan(deg_to_rad(a.y))
	return d.normalized() * r
