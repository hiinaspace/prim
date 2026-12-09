#!/usr/bin/env python3
"""Join the per-bone dumps of two avatar-binding implementations into a difference table.

    uv run tools/basis_diff/basis_diff.py --prim prim.json --other other.json --out diff   # writes diff.md, diff.json

Both dumps use the OpenXR/Godot frame (y up, -z forward) and the same scenario and pose names. Comparison is in
avatar-native units: the Prim dump (user-space metres of a rescaled model) is divided by its model_scale, the other
dump is already native. Per bone and pose this reports

  pos_mm       distance between the two world positions
  headrel_mm   the same after subtracting each side's Head position (removes a uniform offset of the whole body)
  dir_deg      angle between the bone-to-child directions (child = the next humanoid bone down the chain)
  rot_deg      angle between the two rotations-from-rest (pose * rest^-1), which cancels per-skeleton bone axes

Bones are sorted by worst pos_mm over all poses. Numbers and bone names only.
"""
import argparse
import json
import math

CHILD = {
    "Hips": "Spine", "Spine": "Chest", "Chest": "UpperChest", "UpperChest": "Neck", "Neck": "Head",
    "LeftShoulder": "LeftUpperArm", "LeftUpperArm": "LeftLowerArm", "LeftLowerArm": "LeftHand",
    "RightShoulder": "RightUpperArm", "RightUpperArm": "RightLowerArm", "RightLowerArm": "RightHand",
    "LeftUpperLeg": "LeftLowerLeg", "LeftLowerLeg": "LeftFoot", "LeftFoot": "LeftToes",
    "RightUpperLeg": "RightLowerLeg", "RightLowerLeg": "RightFoot", "RightFoot": "RightToes",
}


IDENT_BONES = ["Hips", "Spine", "Chest", "Neck", "Head", "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightUpperArm", "RightLowerArm", "RightHand",
               "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "RightUpperLeg", "RightFoot"]


def sub(a, b):
    return [x - y for x, y in zip(a, b)]


def norm(v):
    return math.sqrt(sum(x * x for x in v))


def qmul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return [aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz]


def qinv(q):
    n = sum(x * x for x in q)
    return [-q[0] / n, -q[1] / n, -q[2] / n, q[3] / n]


def qangle(a, b):
    d = qmul(a, qinv(b))
    n = math.sqrt(sum(x * x for x in d))
    w = min(1.0, abs(d[3]) / n)
    return math.degrees(2 * math.acos(w))


def vangle(a, b):
    na, nb = norm(a), norm(b)
    if na < 1e-9 or nb < 1e-9:
        return None
    c = max(-1.0, min(1.0, sum(x * y for x, y in zip(a, b)) / (na * nb)))
    return math.degrees(math.acos(c))


def scaled(bones, k):
    return {n: {"p": [x / k for x in b["p"]], "q": b["q"]} for n, b in bones.items()}


def bone_rows(pb, pr, ob, orest):
    rows = {}
    for n in pb:
        if n not in ob:
            continue
        row = {"pos_mm": norm(sub(pb[n]["p"], ob[n]["p"])) * 1000}
        if "Head" in pb and "Head" in ob:
            a = sub(pb[n]["p"], pb["Head"]["p"])
            b = sub(ob[n]["p"], ob["Head"]["p"])
            row["headrel_mm"] = norm(sub(a, b)) * 1000
        c = CHILD.get(n)
        if c and c in pb and c in ob:
            row["dir_deg"] = vangle(sub(pb[c]["p"], pb[n]["p"]), sub(ob[c]["p"], ob[n]["p"]))
        if n in pr and n in orest:
            dp = qmul(pb[n]["q"], qinv(pr[n]["q"]))
            do = qmul(ob[n]["q"], qinv(orest[n]["q"]))
            row["rot_deg"] = qangle(dp, do)
        rows[n] = row
    return rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--prim", required=True)
    ap.add_argument("--other", required=True)
    ap.add_argument("--out", required=True, help="output path without extension")
    ap.add_argument("--other-name", default="Basis")
    ap.add_argument("--top", type=int, default=12)
    a = ap.parse_args()
    prim = json.load(open(a.prim))
    other = json.load(open(a.other))
    osc = {s["user"]: s for s in other["scenarios"]}
    result = {"other": a.other_name, "scenarios": []}
    md = [f"# Prim vs {a.other_name}: per-bone difference\n"]
    for ps in prim["scenarios"]:
        os_ = osc.get(ps["user"])
        if not os_:
            continue
        k = ps["scale"]["model_scale"]
        prest = scaled(ps["rest"], k)
        orest = os_["rest"] if isinstance(os_["rest"], dict) else {}
        # the other harness may dump its rest pose under a different world yaw than its poses (a rigid offset of every
        # bone); remove it using the Hips, whose pose rotation in the first pose is the rest rotation up to a small tilt
        yaw = 0.0
        p0 = os_["poses"][0]["bones"]
        if "Hips" in orest and "Hips" in p0:
            r = qmul(orest["Hips"]["q"], qinv(p0["Hips"]["q"]))
            yaw = qangle(r, [0, 0, 0, 1])
            if yaw > 5:
                ri = qinv(r)
                orest = {n: {"p": b["p"], "q": qmul(ri, b["q"])} for n, b in orest.items()}
        sc_yaw = yaw
        sc = {"user": ps["user"], "prim_scale": ps["scale"], "other_scale": os_["scale"], "poses": [], "bones": {}, "other_rest_yaw_removed_deg": sc_yaw}
        md.append(f"\n## User {ps['user']}\n")
        md.append(f"Prim scale chain: model_scale {k:.4f}, fit_ref {ps['scale']['fit_ref']:.4f}, eye_height {ps['scale']['eye_height']:.4f}.  "
                  f"{a.other_name}: uniform {os_['scale'].get('uniform_scale')}, device {os_['scale'].get('device_scale')}, "
                  f"arm {os_['scale'].get('arm_scale')}, grounding {os_['scale'].get('grounding')}.\n")
        opos = {p["name"]: p for p in os_["poses"]}
        worst = {}
        md.append("| pose | hand target L/R (mm, native) | hand-bone to target Prim L/R (mm) | hand-bone to target other L/R (mm) | head bone diff (mm) |")
        md.append("|---|---|---|---|---|")
        for pp in ps["poses"]:
            op = opos.get(pp["name"])
            if not op:
                continue
            pb = scaled(pp["bones"], k)
            rows = bone_rows(pb, prest, op["bones"], orest)
            for n, r in rows.items():
                w = worst.setdefault(n, {"pos_mm": 0, "headrel_mm": 0, "dir_deg": 0, "rot_deg": 0, "at": ""})
                for m in ("pos_mm", "headrel_mm", "dir_deg", "rot_deg"):
                    v = r.get(m)
                    if v is not None and v > w[m]:
                        w[m] = v
                        if m == "pos_mm":
                            w["at"] = pp["name"]
            pt, ot = pp["targets"], op["targets"]
            tdiff = [norm(sub([x / k for x in pt[s]], ot[s])) * 1000 for s in ("left_hand", "right_hand")]
            pe = [norm(sub(pb[h]["p"], [x / k for x in pt[s]])) * 1000 for h, s in (("LeftHand", "left_hand"), ("RightHand", "right_hand")) if h in pb]
            oe = [norm(sub(op["bones"][h]["p"], ot[s])) * 1000 for h, s in (("LeftHand", "left_hand"), ("RightHand", "right_hand")) if h in op["bones"]]
            hd = rows.get("Head", {}).get("pos_mm", float("nan"))
            md.append(f"| {pp['name']} | {tdiff[0]:.0f} / {tdiff[1]:.0f} | {pe[0]:.0f} / {pe[1]:.0f} | {oe[0]:.0f} / {oe[1]:.0f} | {hd:.0f} |")
            sc["poses"].append({"name": pp["name"], "target_diff_mm": tdiff, "prim_hand_err_mm": pe, "other_hand_err_mm": oe, "bones": rows})
        sc["bones"] = worst
        # identity check: the "identity" pose puts the devices where each model's own rest T-pose has its eye and hands,
        # so a faithful harness reproduces that rest pose. The error here is the harness or solver's, not the input's.
        ip, io = [x for x in ps["poses"] if x["name"] == "identity"], opos.get("identity")
        if ip and io:
            chk = {}
            for n in IDENT_BONES:
                if n in ip[0]["bones"] and n in ps["rest"] and n in io["bones"] and n in os_["rest"]:
                    def rel(b, r, bone):  # offset of this bone from the head, in the posed and the rest skeleton
                        return norm(sub(sub(b[bone]["p"], b["Head"]["p"]), sub(r[bone]["p"], r["Head"]["p"]))) * 1000
                    chk[n] = {"prim_mm": norm(sub(ip[0]["bones"][n]["p"], ps["rest"][n]["p"])) * 1000,
                              "other_mm": norm(sub(io["bones"][n]["p"], os_["rest"][n]["p"])) * 1000,
                              "prim_headrel_mm": rel(ip[0]["bones"], ps["rest"], n), "other_headrel_mm": rel(io["bones"], os_["rest"], n)}
            sc["identity_check"] = chk
            md.append("\nIdentity check (each side's solved pose vs its own rest pose, mm):\n")
            md.append("Absolute, then relative to the head (a body may legitimately sit shifted under the eyes):\n")
            md.append("| bone | Prim | " + a.other_name + " | Prim head-rel | " + a.other_name + " head-rel |")
            md.append("|---|---|---|---|---|")
            for n, v in chk.items():
                md.append(f"| {n} | {v['prim_mm']:.0f} | {v['other_mm']:.0f} | {v['prim_headrel_mm']:.0f} | {v['other_headrel_mm']:.0f} |")
        order = sorted(worst.items(), key=lambda kv: -kv[1]["pos_mm"])
        md.append(f"\nWorst bones by position (top {a.top}); worst over this user's poses:\n")
        md.append("| bone | pos mm | head-relative mm | direction deg | rotation-from-rest deg | worst pose |")
        md.append("|---|---|---|---|---|---|")
        for n, w in order[:a.top]:
            md.append(f"| {n} | {w['pos_mm']:.0f} | {w['headrel_mm']:.0f} | {w['dir_deg']:.1f} | {w['rot_deg']:.1f} | {w['at']} |")
        result["scenarios"].append(sc)
    open(a.out + ".json", "w").write(json.dumps(result, indent=1))
    open(a.out + ".md", "w").write("\n".join(md) + "\n")
    print("wrote", a.out + ".md", a.out + ".json")


if __name__ == "__main__":
    main()
