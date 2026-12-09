#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Writes poses.json: the shared tracking input for the Basis-vs-Prim comparison.

Frame: OpenXR / Godot (right-handed, +Y up, -Z forward, +X right, floor at y=0, metres). Quaternions are [x, y, z, w].
Each pose is what a headset and two controllers report: the head (eye) pose and one palm pose per hand
(XR_EXT_palm_pose convention: origin at the palm centre, -Z along the fingers, +Y out of the back of the hand, +X = Y x Z).

The user is a simple human model scaled by body height h (proportions fixed here, restated so the file is reproducible):
eye 0.936 h, shoulder joint (+-0.10 h, 0.815 h), upper arm 0.17 h, forearm 0.143 h, eye 0.045 h in front of the spine axis.
Palm centre = wrist + 0.06 m along the forearm. Arm poses are given as bone directions (forward kinematics) or as a wrist
target plus an elbow direction (two-bone solve).
"""
import json, math, sys
from pathlib import Path

USERS = {"u150": 1.50, "u170": 1.70, "u180": 1.80}


def add(a, b): return [x + y for x, y in zip(a, b)]
def sub(a, b): return [x - y for x, y in zip(a, b)]
def mul(a, s): return [x * s for x in a]
def dot(a, b): return sum(x * y for x, y in zip(a, b))
def cross(a, b): return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
def norm(a):
    n = math.sqrt(dot(a, a))
    return [x / n for x in a]


def quat_from_cols(x, y, z):
    m = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]]
    t = m[0][0] + m[1][1] + m[2][2]
    if t > 0:
        s = math.sqrt(t + 1) * 2
        q = [(m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s, 0.25 * s]
    elif m[0][0] > m[1][1] and m[0][0] > m[2][2]:
        s = math.sqrt(1 + m[0][0] - m[1][1] - m[2][2]) * 2
        q = [0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s, (m[2][1] - m[1][2]) / s]
    elif m[1][1] > m[2][2]:
        s = math.sqrt(1 + m[1][1] - m[0][0] - m[2][2]) * 2
        q = [(m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s, (m[0][2] - m[2][0]) / s]
    else:
        s = math.sqrt(1 + m[2][2] - m[0][0] - m[1][1]) * 2
        q = [(m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s, (m[1][0] - m[0][1]) / s]
    n = math.sqrt(sum(v * v for v in q))
    return [v / n for v in q]


def palm_pose(wrist, fingers, dorsal_hint):
    f = norm(fingers)
    d = sub(dorsal_hint, mul(f, dot(dorsal_hint, f)))
    d = norm(d)
    z = mul(f, -1)
    x = cross(d, z)
    return {"p": add(wrist, mul(f, 0.06)), "q": quat_from_cols(x, d, z)}


def two_bone(shoulder, target, a, b, pole):
    """Elbow position for a two-bone chain reaching `target` (clamped to reach), bending toward `pole`."""
    d = sub(target, shoulder)
    dist = min(math.sqrt(dot(d, d)), (a + b) * 0.999)
    dn = norm(d)
    t = norm(sub(pole, mul(dn, dot(pole, dn))))
    along = (a * a - b * b + dist * dist) / (2 * dist)
    h = math.sqrt(max(a * a - along * along, 0))
    return add(add(shoulder, mul(dn, along)), mul(t, h))


def build(user, h):
    eye0 = 0.936 * h
    out = []

    def pose(name, eye_drop, arms, head_q=(0, 0, 0, 1), eye_y=None, lean=0.0):
        ey = eye0 - eye_drop if eye_y is None else eye_y
        drop = eye0 - ey
        spine_z = lean  # body shifts along -Z when leaning forward (negative = forward)
        head_p = [0.0, ey, -0.045 * h + spine_z]
        res = {"name": name, "user": user, "head_p": head_p, "head_q": list(head_q)}
        for side, sx in (("left", -1), ("right", 1)):
            sh = [sx * 0.10 * h, 0.815 * h - drop, spine_z]
            mode = arms[side]
            a, b = 0.17 * h, 0.143 * h
            if mode[0] == "fk":
                u, f = norm(mode[1]), norm(mode[2])
                elbow = add(sh, mul(u, a))
                wrist = add(elbow, mul(f, b))
                dorsal = mode[3]
            else:  # ("ik", wrist_target_relative_to_eye, elbow_pole, dorsal)
                wrist = add(head_p, mul(mode[1], h))
                elbow = two_bone(sh, wrist, a, b, mode[2])
                f = norm(sub(wrist, elbow))
                dorsal = mode[3]
            p = palm_pose(wrist, f, dorsal)
            res[side + "_p"] = [round(v, 6) for v in p["p"]]
            res[side + "_q"] = [round(v, 6) for v in p["q"]]
        res["head_p"] = [round(v, 6) for v in head_p]
        out.append(res)

    def mirrored(sx, v): return [v[0] * sx, v[1], v[2]]
    up = [0, 1, 0]
    # T-pose: arms straight out to the sides, palms down
    pose("tpose", 0.0, {s: ("fk", [sx, 0, 0], [sx, 0, 0], up) for s, sx in (("left", -1), ("right", 1))})
    # arms forward: straight, slightly apart, palms down
    pose("arms_forward", 0.0, {s: ("fk", [0.1 * sx, 0, -1], [0.1 * sx, 0, -1], up) for s, sx in (("left", -1), ("right", 1))})
    # hands at face: wrists 12 cm ahead of the eyes and 7 cm out, fingers up, palms toward the face; elbows down and out
    pose("hands_face", 0.0, {s: ("ik", [sx * 0.07 / h, -0.05 / h, -0.12 / h], [sx * 0.6, -1.0, 0.3], [0, 0, -1])
                              for s, sx in (("left", -1), ("right", 1))})
    # hands down at the sides: relaxed, forearm slightly forward, palms inward
    pose("hands_down", 0.0, {s: ("fk", [0.15 * sx, -1, -0.05], [0.12 * sx, -0.94, -0.33], [sx, 0, 0]) for s, sx in (("left", -1), ("right", 1))})
    # crouch: eye 0.30 h lower and 0.10 h forward, hands out front low
    pose("crouch", 0.30 * h, {s: ("fk", [0.15 * sx, -0.6, -0.6], [0.1 * sx, -0.2, -1], up) for s, sx in (("left", -1), ("right", 1))}, lean=-0.10 * h)
    # seated: eye at an absolute 1.2 m, hands resting forward on the lap
    pose("seated_1p2", 0, {s: ("fk", [0.10 * sx, -1, -0.1], [0.05 * sx, -0.25, -0.97], up) for s, sx in (("left", -1), ("right", 1))}, eye_y=1.2)
    return out


def main():
    poses = []
    for u, h in USERS.items():
        poses += build(u, h)
    doc = {"note": "Shared tracking input, OpenXR frame (y up, -z forward). See gen_poses.py.",
           "users": [{"name": u, "height": h} for u, h in USERS.items()], "poses": poses}
    dest = Path(__file__).with_name("poses.json")
    dest.write_text(json.dumps(doc, indent=1) + "\n")
    print(f"wrote {dest} ({len(poses)} poses)")


if __name__ == "__main__":
    main()
