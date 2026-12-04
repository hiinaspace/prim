extends RefCounted
## Scripted head-hands-fingers motions: a way to see an avatar driven without a headset. A client
## started with `--drive NAME` (or env PRIM_AVATAR_DEMO=NAME, or the F2 key) moves its own head
## and hands through one of these instead of reading the camera and controllers, so the body it
## publishes is a moving friend for anyone else in the room. Pure functions of time; the test
## harness (tools/test-avatar-body.py) recomputes the same ones independently.
##
## sample() returns what the tracking layer gives: {head, left, right (controller-grip transforms,
## room frame), flags (PrimPose.FLAG_*), curls (10 floats: left thumb..little, right thumb..little)}.
##
## Poses are kept inside Alicia's reach (about 0.45 m from the shoulder): the IK stops short of a target beyond it.
##
## Frames: positions are in the head's yaw frame (forward -Z, the person's right +X), like
## prim-bot. Hand transforms use the controller-grip convention: -Z forward along the fingers
## when the hand is held out flat, +Y out of the palm's back.
##
##   wave   stand; head turns slowly left and right; right hand up and waving, fingers rippling
##          open and closed; left hand forward at the chest height with a slow fist
##   reach  both hands out at chest height and sweeping, all fingers closing together (a
##          clean curl signal), head still
##   pose   a fixed, asymmetric pose (the IK oracle's: left forward and high, right out and low)

const TAU_ := TAU


static func names() -> Array:
	return ["wave", "reach", "pose", "roll"]


static func _yaw_basis(yaw: float) -> Basis:
	return Basis(Vector3.UP, yaw)


## The controller-grip rotation that a hand held in the flat orientation `flat` would produce, by the
## convention the avatar driver was tuned with (project/avatars/hand_pose.gd, 6 cm wrist shift along grip +Y):
## in the grip's frame the fingers point -Y and the palm faces +X (left hand) or -X (right hand). Not
## verified against a headset in this round.
static func grip_of_flat(flat: Basis, left: bool) -> Basis:
	var y := flat.z # fingers: grip -Y = flat -Z
	var x := -flat.y if left else flat.y # palm: grip (+X left, -X right) = flat -Y
	return Basis(x, y, x.cross(y))


## base: the head position (eye height included) to stand at; yaw0: its facing, radians about +Y.
static func sample(name: String, t: float, base: Vector3, yaw0: float) -> Dictionary:
	var curls := PackedFloat32Array([0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
	var yaw := yaw0
	var head_pos := base
	var lp := Vector3.ZERO # local to the head's yaw frame
	var rp := Vector3.ZERO
	var lrot := Basis.IDENTITY
	var rrot := Basis.IDENTITY
	match name:
		"wave":
			yaw = yaw0 + 0.5 * sin(t * 0.7)
			head_pos = base + Vector3(0, 0.02 * sin(t * 1.3), 0)
			var w := sin(t * 2.0 * TAU_ * 0.9)
			rp = Vector3(0.28 + 0.10 * w, 0.18, -0.32)
			rrot = Basis(Vector3.BACK, 0.0) * Basis(Vector3.FORWARD, -0.35 * w) * Basis(Vector3.RIGHT, deg_to_rad(-70))
			lp = Vector3(-0.22, -0.30, -0.40)
			lrot = Basis(Vector3.RIGHT, deg_to_rad(-15))
			for f in 5:
				curls[5 + f] = 0.5 + 0.5 * sin(TAU_ * 0.5 * t - f * 0.7) # right: a ripple
				curls[f] = 0.5 + 0.5 * sin(TAU_ * 0.25 * t) # left: slow fist
		"reach":
			lp = Vector3(-0.28 - 0.08 * sin(t * 1.1), -0.25 + 0.08 * sin(t * 0.9), -0.38)
			rp = Vector3(0.28 + 0.08 * sin(t * 1.1), -0.25 + 0.08 * sin(t * 0.9 + 1.0), -0.38)
			lrot = Basis(Vector3.RIGHT, deg_to_rad(-10))
			rrot = lrot
			var c := 0.5 + 0.5 * sin(TAU_ * 0.4 * t)
			for i in 10:
				curls[i] = c
		"roll": # hands in front of the chest, palms turned toward each other (a rolled wrist the IK must honour)
			lp = Vector3(-0.15, -0.25, -0.38)
			rp = Vector3(0.15, -0.25, -0.38)
			lrot = Basis(Vector3.FORWARD, deg_to_rad(90))
			rrot = Basis(Vector3.FORWARD, deg_to_rad(-90))
		"pose":
			lp = Vector3(-0.15, -0.05, -0.42)
			rp = Vector3(0.45, -0.45, -0.10)
			lrot = Basis(Vector3.RIGHT, deg_to_rad(-20))
			rrot = Basis(Vector3.FORWARD, deg_to_rad(20))
			for i in 10:
				curls[i] = 0.1 * float(i % 5) + (0.0 if i < 5 else 0.3)
	var yb := _yaw_basis(yaw)
	var head_basis := yb
	return {
		"head": Transform3D(head_basis, head_pos),
		"left": Transform3D(yb * grip_of_flat(lrot, true), head_pos + yb * lp),
		"right": Transform3D(yb * grip_of_flat(rrot, false), head_pos + yb * rp),
		# what the motion means, as a flat hand (fingers -Z, palm facing -Y at identity): the oracle compares the drawn hand to this
		"left_flat": Transform3D(yb * lrot, head_pos + yb * lp),
		"right_flat": Transform3D(yb * rrot, head_pos + yb * rp),
		"flags": 1 | 2 | 4, # PrimPose.FLAG_LEFT | FLAG_RIGHT | FLAG_VR (scripted hands are "tracked")
		"curls": curls,
	}
