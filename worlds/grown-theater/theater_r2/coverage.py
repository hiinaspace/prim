#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "pillow", "matplotlib"]
# ///
"""Where does the growth land? Per-wall coverage of a theater world glb (lichen overlay and frond/card meshes) as numbers and an
unwrapped map.

  uv run coverage.py WORLD.glb [WORLD2.glb ...] --out DIR [--labels a,b]

Each rock triangle is assigned to a wall of the cave by its centroid: ceiling above 3.4 m, otherwise the nearest of the four side planes
(left = -x, right = +x, screen = -z, back = +z) of the rock's bounding box. Lichen area counts only texels whose alpha passes the material's
alphaCutoff (sampled on a 1 cm grid of points on the overlay). Frond and card meshes count by triangle area attributed to the nearest rock
triangle. Writes DIR/coverage.json and DIR/coverage-<label>.png (left wall, screen wall, right wall, back wall as elevations; ceiling as a
plan; grey = rock, green = lichen, blue = fronds/cards)."""
import argparse, io, json, sys
from pathlib import Path
import numpy as np
from PIL import Image
from scipy.spatial import cKDTree

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "vines_r1"))
from glbread import read_glb, accessor, image_bytes  # noqa: E402

WALLS = ["left", "screen", "right", "back", "ceiling"]


def meshes(js, b):
    out = {}
    for n in js["nodes"]:
        if "mesh" not in n:
            continue
        m = js["meshes"][n["mesh"]]
        for p in m["primitives"]:
            at = p["attributes"]
            d = dict(pos=accessor(js, b, at["POSITION"]).astype(np.float64), idx=accessor(js, b, p["indices"]).astype(np.int64).reshape(-1, 3),
                     uv=accessor(js, b, at["TEXCOORD_0"]) if "TEXCOORD_0" in at else None, mat=js["materials"][p["material"]])
            if "COLOR_0" in at:
                c = accessor(js, b, at["COLOR_0"])
                d["col"] = c.astype(np.float64) / (255.0 if c.dtype == np.uint8 else 65535.0 if c.dtype == np.uint16 else 1.0)
            t = np.asarray(n.get("translation", [0, 0, 0]), np.float64)
            d["pos"] = d["pos"] + t
            out.setdefault(n.get("name", m["name"]), []).append(d)
    return out


def sample_tris(P, F, spacing, rng):
    tri = P[F]
    area = 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
    n = np.floor(area / spacing ** 2 + rng.random(len(F))).astype(int)
    ti = np.repeat(np.arange(len(F)), n)
    r1, r2 = rng.random(len(ti)), rng.random(len(ti))
    s = np.sqrt(r1)
    w = np.stack([1 - s, s * (1 - r2), s * r2], 1)
    return ti, w, area


def wall_of(c, lo, hi):
    d = np.stack([c[:, 0] - lo[0], c[:, 2] - lo[2], hi[0] - c[:, 0], hi[2] - c[:, 2]], 1)
    w = np.argmin(d, 1)
    w[c[:, 1] > 3.4] = 4
    return w


def analyse(path, label, out):
    js, b = read_glb(path)
    ms = meshes(js, b)
    rock = ms["TheaterRock"][0]
    rng = np.random.default_rng(1)
    P, F = rock["pos"], rock["idx"]
    lo, hi = P.min(0), P.max(0)
    cen = P[F].mean(1)
    rw = wall_of(cen, lo, hi)
    tri = P[F]
    rarea = 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
    rock_area = {WALLS[k]: float(rarea[rw == k].sum()) for k in range(5)}
    tree = cKDTree(cen)
    res = {"rock_m2": {k: round(v, 1) for k, v in rock_area.items()}, "lichen_m2": {k: 0.0 for k in WALLS}, "fronds_m2": {k: 0.0 for k in WALLS},
           "frond_tris": {k: 0 for k in WALLS}}
    pts = {"rock": cen[rng.random(len(cen)) < 0.5], "lichen": [], "fronds": []}
    for name, prims in ms.items():
        kind = "lichen" if "lichen" in name.lower() else ("fronds" if any(s in name.lower() for s in ("frond", "card", "vine")) else None)
        if kind is None:
            continue
        for pr in prims:
            ti, w, area = sample_tris(pr["pos"], pr["idx"], 0.01, rng)
            sp = np.einsum("ij,ijk->ik", w, pr["pos"][pr["idx"][ti]])
            keep = np.ones(len(sp), bool)
            mat = pr["mat"]
            if kind == "lichen" and mat.get("alphaMode") == "MASK" and pr["uv"] is not None:
                tex = mat["pbrMetallicRoughness"]["baseColorTexture"]["index"]
                im = np.asarray(Image.open(io.BytesIO(image_bytes(js, b, js["textures"][tex]["source"]))).convert("RGBA"))
                uv = np.einsum("ij,ijk->ik", w, pr["uv"][pr["idx"][ti]].astype(np.float64))
                h, wd = im.shape[:2]
                x = np.mod(uv[:, 0], 1.0) * wd
                y = np.mod(uv[:, 1], 1.0) * h
                a = im[np.clip(y.astype(int), 0, h - 1), np.clip(x.astype(int), 0, wd - 1), 3] / 255.0
                if "col" in pr and pr["col"].shape[1] == 4:
                    a = a * np.einsum("ij,ij->i", w, pr["col"][pr["idx"][ti], 3])
                keep = a >= mat.get("alphaCutoff", 0.5)
            sp = sp[keep]
            _, j = tree.query(sp)
            ww = rw[j]
            for k in range(5):
                res[f"{kind}_m2"][WALLS[k]] += float((ww == k).sum()) * 1e-4
            if kind == "fronds":
                tc = pr["pos"][pr["idx"]].mean(1)
                _, jt = tree.query(tc)
                for k in range(5):
                    res["frond_tris"][WALLS[k]] += int((rw[jt] == k).sum())
            pts[kind].append(sp[rng.random(len(sp)) < min(1.0, 60000 / max(len(sp), 1))])
    for kind in ("lichen", "fronds"):
        res[f"{kind}_m2"] = {k: round(v, 2) for k, v in res[f"{kind}_m2"].items()}
        res[f"{kind}_pct"] = {k: round(100 * res[f"{kind}_m2"][k] / max(rock_area[k], 1e-6), 1) for k in WALLS}
        pts[kind] = np.concatenate(pts[kind]) if pts[kind] else np.zeros((0, 3))
    plot(pts, lo, hi, label, out / f"coverage-{label}.png", res)
    return res


def plot(pts, lo, hi, label, path, res):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    fig, ax = plt.subplots(1, 5, figsize=(16, 3.6), gridspec_kw={"width_ratios": [hi[2] - lo[2], hi[0] - lo[0], hi[2] - lo[2], hi[0] - lo[0], hi[0] - lo[0]]})
    views = [("left wall (from inside, screen at left)", lambda p: (p[:, 2], p[:, 1]), 0, (lo[2], hi[2])),
             ("screen wall", lambda p: (p[:, 0], p[:, 1]), 1, (lo[0], hi[0])),
             ("right wall (screen at right)", lambda p: (-p[:, 2], p[:, 1]), 2, (-hi[2], -lo[2])),
             ("back wall", lambda p: (-p[:, 0], p[:, 1]), 3, (-hi[0], -lo[0])),
             ("ceiling (plan, screen at top)", lambda p: (p[:, 0], -p[:, 2]), 4, (lo[0], hi[0]))]
    for a, (t, f, k, xl) in zip(ax, views):
        for kind, col, s in (("rock", "#888888", 0.15), ("lichen", "#3ec07a", 0.3), ("fronds", "#3f7fff", 0.6)):
            p = pts[kind]
            if len(p) == 0:
                continue
            c = p if kind != "rock" else p
            hi_y = 3.4
            if kind == "rock":
                c = p
            # which wall: recompute for the points shown
            d = np.stack([c[:, 0] - lo[0], c[:, 2] - lo[2], hi[0] - c[:, 0], hi[2] - c[:, 2]], 1)
            w = np.argmin(d, 1)
            w[c[:, 1] > hi_y] = 4
            q = c[w == k]
            x, y = f(q)
            a.scatter(x, y, s=s, c=col, linewidths=0)
        a.set_title(f"{t}\nlichen {res['lichen_pct'][WALLS[k]]}%  fronds {res['fronds_m2'][WALLS[k]]} m2", fontsize=8)
        a.set_xlim(*xl)
        a.set_aspect("equal")
        a.set_xticks([]); a.set_yticks([])
        a.set_facecolor("#111111")
    fig.suptitle(label, fontsize=10)
    fig.tight_layout()
    fig.savefig(path, dpi=90, facecolor="white")
    plt.close(fig)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("worlds", nargs="+")
    ap.add_argument("--out", required=True)
    ap.add_argument("--labels")
    a = ap.parse_args()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    labels = a.labels.split(",") if a.labels else [Path(w).stem for w in a.worlds]
    allr = {}
    for w, l in zip(a.worlds, labels):
        allr[l] = analyse(w, l, out)
        r = allr[l]
        print(l)
        print("  wall      rock m2  lichen %  fronds m2  frond tris")
        for k in WALLS:
            print(f"  {k:8s} {r['rock_m2'][k]:8.1f} {r['lichen_pct'][k]:8.1f} {r['fronds_m2'][k]:10.2f} {r['frond_tris'][k]:10d}")
    (out / "coverage.json").write_text(json.dumps(allr, indent=1))


if __name__ == "__main__":
    main()
