#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "pillow", "xatlas", "fast-simplification"]
# ///
"""Theater round 2: the R3 cave rock (S prefers it to the strata rock) with its smooth backing between blocks re-fractured, the
accepted theater-r1 floor and screen light, and growth over the WHOLE room (r1 grew only on a seat-visible patch of the left wall).

  uv run build_r2.py --rock theater_r3_cave.glb --direction A|B|C --out OUT_DIR [--res 4096]

Directions (all share the rock, floor and light):
  A  fractured backing + whole-room areolate lichen overlay + v4b mesh fronds spread over the room
  B  fractured backing + whole-room lichen + alpha-cut frond cards (cards.py)
  C  busier fracture + glowing seams grown along the fracture joints (mycelium in the cracks) + sparser lichen + cards

Rock fix ("sprayed concrete" gaps): the R3 field's backing surface (build_theater_r3.FullCaveRockField.backing_sdf) is found at every atlas
texel; there the baked normal, AO and albedo are replaced by a two-level 3D Voronoi fracture (tilted plates with V joints, step shadows,
per-plate tone), anisotropic along a 28 degree dip so the plates echo the bedding, smaller and busier toward the screen.

Lichen: an overlay copy of the rock faces (6 mm out) with box-projected UVs into one seamless 1024 tile (0.5 m, ~0.5 mm/texel) of areolate
crust colonies; vertex alpha (COLOR_0.a) carries a whole-room growth field and the cut is tile_alpha * growth > 0.5, so colonies thin out
along their own crust pattern instead of blurry blobs."""
import argparse, json, sys, time
from pathlib import Path
import numpy as np
from PIL import Image
from scipy.spatial import cKDTree

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "vines_r1"))
sys.path.insert(0, str(HERE.parent))
import vinelib as vl  # noqa: E402
import rock_bake as rb  # noqa: E402
from glb3_out import Glb3  # noqa: E402

SCREEN_C = np.array([0.0, 1.8, -5.95])


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def plane_noise(seed, n, kmin, kmax):
    rng = np.random.default_rng(seed)
    d = vl.norm(rng.normal(size=(n, 3)))
    k = rng.uniform(kmin, kmax, n)[:, None] * d
    ph = rng.uniform(0, 2 * np.pi, n)
    return lambda p: np.sin(np.asarray(p) @ k.T + ph).sum(1) / np.sqrt(n / 2.0)


# ------------------------------------------------------------------ backing detection
def backing_field():
    import build_theater_r3 as r3
    from build_theater_r2 import make_theater_chamber
    f = r3.FullCaveRockField.__new__(r3.FullCaveRockField)
    f.ch = make_theater_chamber()
    return f


def backing_weight(P):
    f = backing_field()
    out = np.empty(len(P), np.float32)
    for s in range(0, len(P), 500000):
        _, _, fb = f.backing_sdf(P[s:s + 500000].astype(np.float32))
        out[s:s + 500000] = fb
    # texels on the backing surface (the low-poly mesh sits within ~1-2 cm of it); a soft rim so the fracture runs into block feet
    return 1.0 - smoothstep(0.018, 0.040, np.abs(out))


# ------------------------------------------------------------------ fracture
def dip_frame():
    a = np.deg2rad(28.0)
    # bedding normal tilted 28 degrees from vertical toward +x/-z; compress across it so plates are elongated along the beds
    nb = vl.norm(np.array([np.sin(a) * 0.8, np.cos(a), -np.sin(a) * 0.6]))
    t1 = vl.norm(np.cross(nb, [0.0, 0.0, 1.0]))
    t2 = np.cross(nb, t1)
    return np.stack([t1, nb * 1.3, t2])  # rows: q = M p


def voronoi_layer(P, N, w_src, size_fn, rng, tilt=(0.25, 0.75), joint=0.012, ao_min=0.45, step=0.03, aniso=True):
    """One Voronoi fracture level over texel points P (n,3) with base normals N. Returns new normal, ao factor, tone factor, joint dist."""
    M = dip_frame() if aniso else np.eye(3)
    s = size_fn(P)
    # sites: Bernoulli over source texels with probability ~ texel_area / s^2 (texel area ~ uniform; scaled to a target count)
    src = np.nonzero(w_src > 0.3)[0]
    dens = 1.0 / s[src] ** 2
    area_per_texel = 1.0  # relative; fix the count from the mean size below
    target = int(np.clip(len(src) * TEXEL_AREA * dens.mean(), 200, 200000))
    pr = dens / dens.sum() * target
    pick = src[rng.random(len(src)) < pr]
    S = P[pick]
    Q, QS = P @ M.T, S @ M.T
    t = cKDTree(QS)
    d, ii = t.query(Q, k=2, workers=-1)
    i1, i2 = ii[:, 0], ii[:, 1]
    s1, s2 = S[i1], S[i2]
    q1, q2 = QS[i1], QS[i2]
    e = q2 - q1
    el = np.maximum(np.linalg.norm(e, axis=1, keepdims=True), 1e-9)
    dist = -np.sum((Q - (q1 + q2) * 0.5) * (e / el), 1)  # >= 0 on i1's side, in q-space ~ metres
    dist = np.maximum(dist, 0) / 1.3
    ns = len(S)
    tv = rng.normal(size=(ns, 3)) * rng.uniform(*tilt, size=(ns, 1))
    h = rng.uniform(-1, 1, ns) * step
    tone = rng.uniform(0.68, 1.28, ns)
    tt = tv[i1] - N * np.sum(tv[i1] * N, 1, keepdims=True)
    n1 = vl.norm(N + tt)
    w = joint * (s / 0.3) ** 0.5
    g = s2 - s1
    g = vl.norm(g - n1 * np.sum(g * n1, 1, keepdims=True))
    k = np.clip(1 - dist / w, 0, 1)
    n1 = vl.norm(n1 + g * (k * 1.1)[:, None])
    ao = ao_min + (1 - ao_min) * smoothstep(0, w * 1.4, dist)
    dh = np.clip((h[i2] - h[i1]) / max(step, 1e-6), 0, 1)
    ao = ao * (1 - 0.6 * dh * np.exp(-dist / (0.5 * s)))
    # the higher plate's broken lip catches light: a thin brighter band along joints where this plate stands above its neighbour
    lip = np.clip((h[i1] - h[i2]) / max(step, 1e-6), 0, 1) * np.exp(-((dist - w * 1.2) / (0.6 * w)) ** 2)
    ao = ao * (1 + 0.35 * lip)
    return n1, ao, tone[i1], dist, i1, i2


TEXEL_AREA = 1e-4


def fracture_atlas(alb, nrm, orm, P, N, wb, ys, xs, busy=1.0, seed=5):
    """Replace the backing texels' normal/AO/albedo by fracture. alb/nrm/orm (res,res,3) uint8 -> modified copies; returns joint info."""
    rng = np.random.default_rng(seed)
    dscr = np.linalg.norm(P - SCREEN_C, axis=1)
    tscr = smoothstep(1.5, 7.5, dscr)
    big = lambda p: (0.27 + 0.20 * smoothstep(1.5, 7.5, np.linalg.norm(p - SCREEN_C, axis=1))) / busy
    small = lambda p: big(p) * 0.33
    n1, ao1, tone1, dist1, a1, a2 = voronoi_layer(P, N, wb, big, rng)
    n2, ao2, tone2, _, _, _ = voronoi_layer(P, n1, wb, small, rng, tilt=(0.06, 0.22), joint=0.007, ao_min=0.82, step=0.01, aniso=False)
    w = wb[:, None]
    nn = vl.norm(N * (1 - w) + n2 * w)
    ao = 1 - wb * (1 - ao1 * ao2)
    tone = 1 - wb * (1 - tone1 * (0.92 + 0.08 * tone2) * (0.72 + 0.28 * ao1) * 0.9)
    alb = alb.copy(); nrm = nrm.copy(); orm = orm.copy()
    a = alb[ys, xs].astype(np.float32) * tone[:, None]
    alb[ys, xs] = np.clip(a, 0, 255).astype(np.uint8)
    nrm[ys, xs] = np.clip((nn * 0.5 + 0.5) * 255 + 0.5, 0, 255).astype(np.uint8)
    o = orm[ys, xs].astype(np.float32)
    o[:, 0] *= ao
    orm[ys, xs] = np.clip(o, 0, 255).astype(np.uint8)
    return alb, nrm, orm, dict(dist=dist1, cell=a1, cell2=a2, tscr=tscr)


# ------------------------------------------------------------------ lichen tile
def lichen_tile(res=2048, tile_m=1.0, seed=9, base=(0.15, 0.19, 0.15)):
    """Seamless areolate crust: polygonal areolae (4-9 mm) inside lobed colonies (2.5-9 cm). Returns albedo RGBA (alpha = growth density),
    emissive RGB, tangent-space normal RGB (all uint8)."""
    rng = np.random.default_rng(seed)
    px = tile_m / res
    yy, xx = np.mgrid[0:res, 0:res].astype(np.float32) + 0.5
    G = np.stack([xx.ravel(), yy.ravel()], 1)
    # areolae
    na = int((tile_m / 0.0065) ** 2)
    A = rng.random((na, 2)) * res
    offs = np.array([[i, j] for i in (-1, 0, 1) for j in (-1, 0, 1)], np.float32) * res
    AA = (A[None] + offs[:, None]).reshape(-1, 2)
    d, ii = cKDTree(AA).query(G, k=2, workers=-1)
    crack = (d[:, 1] - d[:, 0])  # px, ~2x distance to the border
    cell = ii[:, 0] % na
    csize = np.sqrt(res * res / na)
    dome = np.clip(1 - d[:, 0] / (0.75 * csize), 0, 1) ** 0.6
    # crust thickness: periodic low-frequency field (6-25 cm features); the room-scale patches come from the vertex growth field
    T = np.zeros(len(G), np.float32)
    for kx, ky in [(2, 1), (1, 3), (3, -2), (4, 1), (-2, 5), (6, 3), (5, -6), (8, 2)]:
        T += np.sin(2 * np.pi * (kx * G[:, 0] + ky * G[:, 1]) / res + rng.uniform(0, 2 * np.pi)) / np.hypot(kx, ky) ** 0.6
    T = T / T.std()
    crk = smoothstep(0.8, 2.4, crack)
    crand = rng.random(na)[cell]
    thick = smoothstep(-0.9, 0.9, T)
    dens = (0.70 + 0.30 * thick) * (0.82 + 0.18 * crand) * (0.30 + 0.70 * crk)
    col = thick
    base = np.array(base)
    tone = (0.80 + 0.30 * crand) * (0.45 + 0.55 * crk) * (0.85 + 0.15 * dome) * (0.85 + 0.25 * thick)
    rgb = np.clip(base[None] * tone[:, None], 0, 1)
    # emission: a luminous network in the cracks of the thick crust and a few glowing areolae (fruiting bodies)
    dots = (rng.random(na)[cell] < 0.015) & (d[:, 0] < 0.30 * csize)
    glow = 0.22 * crk * (0.6 + 0.4 * thick) * (0.7 + 0.3 * crand) + 0.25 * (1 - crk) * smoothstep(0.35, 0.95, thick) + 1.0 * dots * thick
    em = np.clip(glow[:, None] * np.array([0.25, 0.95, 0.80])[None], 0, 1)
    inside = dens > 0.5
    # height -> normal
    hgt = (0.6 * dome * crk + 0.8 * thick).reshape(res, res)
    gx = (np.roll(hgt, -1, 1) - np.roll(hgt, 1, 1)) * 0.5
    gy = (np.roll(hgt, -1, 0) - np.roll(hgt, 1, 0)) * 0.5
    n = vl.norm(np.stack([-gx * 2.5, gy * 2.5, np.ones_like(gx)], -1))
    sh = (res, res)
    albedo = np.concatenate([(rgb ** (1 / 2.2)).reshape(*sh, 3), dens.reshape(*sh, 1)], -1)
    return ((albedo * 255 + 0.5).astype(np.uint8), ((em ** (1 / 2.2)).reshape(*sh, 3) * 255 + 0.5).astype(np.uint8),
            ((n * 0.5 + 0.5) * 255 + 0.5).astype(np.uint8), float(inside.mean()))


def growth_field(P, Nrm, ao, seed=3, amount=1.0, crevice=False):
    """Whole-room lichen growth 0..1: low-frequency patches over every wall and the vault, preferring crevices and down/side-facing rock,
    kept off the screen rectangle and the floor line."""
    n1 = plane_noise(seed, 9, 0.8, 2.2)(P)
    n2 = plane_noise(seed + 1, 9, 3.0, 7.0)(P)
    raw = 0.40 * n1 + 0.12 * n2 + 1.20 * (0.55 - ao) + 0.08 * (-Nrm[:, 1])
    if crevice:  # B2: crevices and joints only, no broad sheets: AO dominates, a sharper ramp
        raw = 0.12 * n1 + 2.5 * (0.55 - ao)
    scr = (np.abs(P[:, 0]) < 3.2) & (P[:, 1] > 0.2) & (P[:, 1] < 4.8) & (P[:, 2] < -4.6)
    raw = np.where(scr | (P[:, 1] < 0.12), raw - 5.0, raw)
    # `amount` = fraction of the rock (by vertex) that is inside a colony area at full growth; the rest falls off over ~0.25 of raw
    thr = np.percentile(raw, 100 * (1 - amount))
    return np.clip(0.78 + (raw - thr) * 1.0, 0, 1.1)


def lichen_overlay(rock, ao_img, amount=1.0, tile_m=1.0, lift=0.006, crevice=False):
    P, N, UV, F = rock["pos"].astype(np.float64), vl.norm(rock["nrm"].astype(np.float64)), rock["uv"], rock["idx"]
    res = ao_img.shape[0]
    ao = ao_img[np.clip((UV[:, 1] * res).astype(int), 0, res - 1), np.clip((UV[:, 0] * res).astype(int), 0, res - 1), 0] / 255.0
    g = growth_field(P, N, ao, amount=amount, crevice=crevice)
    keep = g[F].max(1) > 0.48
    Fk = F[keep]
    tri = P[Fk]
    fn = vl.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]))
    ax = np.argmax(np.abs(fn), 1)
    # unwelded: each triangle its own projection (box mapping by the face's dominant axis)
    pos = (P[Fk] + N[Fk] * lift).reshape(-1, 3)
    nrm = N[Fk].reshape(-1, 3)
    axv = np.repeat(ax, 3)
    sgn = np.repeat(np.sign(fn[np.arange(len(fn)), ax]), 3)
    U = np.where(axv == 0, pos[:, 2] * -sgn, np.where(axv == 1, pos[:, 0], pos[:, 0] * sgn))
    V = np.where(axv == 1, pos[:, 2] * sgn, -pos[:, 1])
    uv = np.stack([U, V], 1) / tile_m
    # exact tangent of the planar projection: d(pos)/dU
    tan = np.zeros((len(pos), 4))
    tan[:, 3] = 1.0
    t3 = np.where((axv == 0)[:, None], np.array([0, 0, -1.0])[None] * sgn[:, None], np.array([1.0, 0, 0])[None] * np.where(axv == 2, sgn, 1)[:, None])
    t3 = vl.norm(t3 - nrm * np.sum(t3 * nrm, 1, keepdims=True))
    tan[:, :3] = t3
    bit = np.where((axv == 1)[:, None], np.array([0, 0, 1.0])[None] * sgn[:, None], np.array([0, -1.0, 0])[None])
    tan[:, 3] = np.sign(np.sum(np.cross(nrm, t3) * bit, 1) + 1e-9)
    col = np.ones((len(pos), 4))
    col[:, 3] = np.clip(g[Fk].reshape(-1), 0, 1)
    idx = np.arange(len(pos)).reshape(-1, 3)
    return dict(pos=pos, nrm=nrm, uv=uv, tan=tan, col=col, idx=idx, g_vert=g)


# ------------------------------------------------------------------ main
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rock", required=True)
    ap.add_argument("--direction", required=True, choices=["A", "B", "C", "B2", "D"])
    ap.add_argument("--out", required=True)
    ap.add_argument("--res", type=int, default=4096)
    ap.add_argument("--energy", type=float, default=14.0)
    ap.add_argument("--no-plants", action="store_true")
    ap.add_argument("--no-lichen", action="store_true")
    ap.add_argument("--no-fracture", action="store_true", help="the R3 rock as it was (for before/after)")
    a = ap.parse_args()
    global TEXEL_AREA
    t0 = time.time()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    D = a.direction
    if D == "D":  # another rock (theater-workbench's diagonal shelf rock): the R3 backing field does not apply
        a.no_fracture = True
    rock = vl.load_rock(a.rock)
    P, Nv, UV, F = rock["pos"], rock["nrm"], rock["uv"], rock["idx"]
    res = a.res
    up = lambda k, m="RGB": np.asarray(Image.fromarray(vl.img(rock["tex"][k], m)).resize((res, res), Image.BICUBIC))
    alb, nrm, orm = up("alb"), up("nrm"), up("orm")
    # neutral dark grey rock as in the vine worlds S looked at
    lum = alb.astype(np.float32) @ np.array([0.3, 0.59, 0.11], np.float32)
    alb = np.clip(np.stack([lum * 0.80, lum * 0.82, lum * 0.86], -1), 0, 255).astype(np.uint8)
    tan = np.zeros((len(P), 4), np.float32); tan[:, 0] = 1; tan[:, 3] = 1
    rast = rb.rasterize_uv_attributes(P, Nv, tan, UV, F.astype(np.int32), res=res)
    mask = rast["mask"]
    ys, xs = np.nonzero(mask)
    TP = rast["pos"][ys, xs].astype(np.float64)
    TN = vl.norm(nrm[ys, xs].astype(np.float64) / 255.0 * 2 - 1)
    tri = P[F]
    area = float(0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1).sum())
    TEXEL_AREA = area / len(TP)
    print(f"rock {len(F)} tris {area:.0f} m2, {len(TP)} texels at {res}: {np.sqrt(TEXEL_AREA) * 1000:.1f} mm/texel ({time.time() - t0:.0f}s)")
    wb = backing_weight(TP)
    strip = (np.abs(TP[:, 0]) < 3.4) & (TP[:, 1] > 3.0) & (TP[:, 1] < 5.2) & (TP[:, 2] < -4.2)
    wb = np.where(strip, np.maximum(wb, 0.9), wb)  # the calm screen surround above the screen read as the last sprayed-concrete strip
    print(f"backing texels: {(wb > 0.5).mean() * 100:.1f}% of rock area ({time.time() - t0:.0f}s)")
    if a.no_fracture:
        wb = wb * 0
        jt = None
    else:
        alb, nrm, orm, jt = fracture_atlas(alb, nrm, orm, TP, TN, wb, ys, xs, busy=1.25 if D == "C" else 1.0)
    print(f"fracture done ({time.time() - t0:.0f}s)")
    emis = np.zeros((res, res, 3), np.float32)
    # ---- plants
    surf = None
    parts = []
    emit = [np.zeros((0, 3))] * 3
    stats = {"direction": D, "rock_tris": int(len(F)), "rock_m2": round(area, 1), "rock_mm_per_texel": round(float(np.sqrt(TEXEL_AREA) * 1000), 2),
             "backing_pct": round(float((wb > 0.5).mean() * 100), 1)}
    ao_img = orm
    amount = {"C": 0.16, "B2": 0.13}.get(D, 0.26)
    lo = lichen_overlay(rock, ao_img, amount=amount, crevice=(D == "B2"))
    la, le, ln, lcov = lichen_tile(base=(0.06, 0.07, 0.06) if D == "B2" else (0.08, 0.10, 0.08))
    if not a.no_lichen:
      parts.append(dict(name="Lichen", pos=lo["pos"], nrm=lo["nrm"], uv=lo["uv"], tan=lo["tan"], col=lo["col"], idx=lo["idx"],
                      tex=dict(albedo=la, emis=le, normal=ln), alpha=0.5, rough=0.85, emis_factor=(0.75, 0.75, 0.75), double=False))
    stats["lichen_tris"] = int(len(lo["idx"]))
    stats["lichen_tile"] = "2048 px over 1.0 m (0.49 mm/texel), crust fill at full growth %.2f" % lcov
    # lichen emitters for the halo: sample vertices weighted by growth
    rng = np.random.default_rng(4)
    gv = lo["col"][:, 3]
    sel = np.nonzero((gv > 0.6) & (rng.random(len(gv)) < 0.25))[0]
    if not a.no_lichen:
        emit = [lo["pos"][sel], lo["nrm"][sel], np.tile(np.array([0.10, 0.45, 0.38]), (len(sel), 1)) * gv[sel, None]]
    if not a.no_plants:
        sec = dict(pos=P.astype(np.float32), nrm=Nv.astype(np.float32), uv=UV.astype(np.float32), idx=F)
        surf = vl.Surface(sec, orm, spacing=0.03)
        region = (surf.pos[:, 1] > 0.25) & ~((np.abs(surf.pos[:, 0]) < 3.6) & (surf.pos[:, 1] > 1.2) & (surf.pos[:, 2] < -3.6))  # clear margin around the screen
        if D == "A":
            import v4b_fronds as v4
            P_, N_, U_, I_ = [], [], [], []
            em = [[], [], []]
            walls = [surf.pos[:, 0] < -3.0, surf.pos[:, 0] > 4.4, surf.pos[:, 2] > 4.8, surf.pos[:, 2] < -4.6, surf.pos[:, 1] > 3.6]
            for k, wm in enumerate(walls):
                r = v4.build(surf, seed=51 + k, n_fronds=5, region=region & wm)
                p = r["part"]
                off = sum(len(x) for x in P_)
                P_.append(p["pos"]); N_.append(p["nrm"]); U_.append(p["uv"]); I_.append(p["idx"] + off)
                for j in range(3):
                    em[j].append(r["emit"][j])
            parts.append(dict(name="Vines_fronds", pos=np.concatenate(P_), nrm=np.concatenate(N_), uv=np.concatenate(U_), idx=np.concatenate(I_),
                              pal=v4.PAL, emis_factor=(3.0, 3.0, 3.0), rough=0.55, double=True))
            emit = [np.concatenate([emit[j]] + em[j]) for j in range(3)]
            stats["frond_tris"] = int(sum(len(i) for i in I_))
        else:
            import cards
            r = cards.build_cards(surf, region=region, n_clusters=34 if D == "C" else 46)
            p = r["part"]
            parts.append(p)
            emit = [np.concatenate([emit[j], np.asarray(r["emit"][j])]) for j in range(3)]
            stats["card_tris"] = int(len(p["idx"])); stats.update({"cards_" + k: v for k, v in r["stats"].items() if k != "tris"})
    print(f"plants done ({time.time() - t0:.0f}s)")
    # ---- glow on the rock: bake at 2048 (low frequency) and upsample
    sec = dict(pos=P, nrm=Nv, uv=UV, idx=F)
    small = {k: np.asarray(Image.fromarray(v).resize((2048, 2048), Image.BILINEAR)) for k, v in (("alb", alb), ("nrm", nrm), ("orm", orm))}
    if len(emit[0]) == 0:
        emit = [np.array([[0, -10.0, 0]]), np.array([[0, 1.0, 0]]), np.zeros((1, 3))]
    e, m2 = vl.bake_light(sec, emit, tex=small, res=2048, R=0.22)
    e = vl.tonemap_bake(e, m2, peak=0.22 if D != "A" else 0.28, gain=1.0)
    emis = np.asarray(Image.fromarray((np.clip(e, 0, 1) ** (1 / 2.2) * 255 + 0.5).astype(np.uint8)).resize((res, res), Image.BILINEAR)).astype(np.float32) / 255.0
    emis = emis ** 2.2
    print(f"glow bake {len(emit[0])} emitters ({time.time() - t0:.0f}s)")
    if D == "C":
        # glowing seams: a subset of the big-plate joints (chosen per cell pair) carry a thin luminous filament, beaded, fading by a growth field
        dist = jt["dist"]
        pair = (jt["cell"] * 7919 + jt["cell2"] * 104729) % 1000
        pair = np.minimum(pair, (jt["cell2"] * 7919 + jt["cell"] * 104729) % 1000)
        on = (pair < 250) & (wb > 0.5)
        gf = smoothstep(0.1, 0.6, plane_noise(21, 9, 0.6, 1.8)(TP) * 0.6 + 0.35)
        along = np.sin(TP @ np.array([31.0, 23.0, 37.0])) * 0.5 + 0.5
        fil = np.exp(-(dist / 0.0035) ** 2) * on * gf * smoothstep(0.55, 0.9, along)  # beaded, broken runs, not continuous lines
        seam = np.zeros((res, res, 3), np.float32)
        seam[ys, xs] = fil[:, None] * np.array([0.20, 0.70, 0.62])[None] * 0.35
        emis = np.maximum(emis, seam)
        stats["seam_texels_pct"] = round(float((fil > 0.2).mean() * 100), 2)
    emis_u8 = (np.clip(emis, 0, 1) ** (1 / 2.2) * 255 + 0.5).astype(np.uint8)
    dil = lambda arr: np.clip(rb.dilate_uv_image(arr.astype(np.float32), mask, radius_px=8), 0, 255).astype(np.uint8)
    alb, nrm, orm, emis_u8 = dil(alb), dil(nrm), dil(orm), dil(emis_u8)
    # ---- write
    import build_theater_r1 as r1
    g = Glb3(generator=f"prim-theater-r2-{D}")
    fl_alb, fl_nrm, fl_orm, period = r1.make_tile_floor(seed=2026 + 7)
    m_floor = g.material("Floor", base_tex=g.texture(fl_alb, "jpg", 92), normal_tex=g.texture(fl_nrm, "jpg", 93), normal_scale=1.0,
                         orm_tex=g.texture(fl_orm, "jpg", 92), rough=1.0, metal=0.0)
    X0f, X1f, Z0f, Z1f = -6.5, 7.5, -6.3, 6.9
    fpos = np.array([[X0f, 0, Z0f], [X0f, 0, Z1f], [X1f, 0, Z1f], [X1f, 0, Z0f]], np.float32)
    fuv = np.stack([(fpos[:, 0] - X0f) / period, (fpos[:, 2] - Z0f) / period], 1).astype(np.float32)
    m_rock = g.material("TheaterRock", base_tex=g.texture(alb, "jpg", 90), normal_tex=g.texture(nrm, "jpg", 95), orm_tex=g.texture(orm, "jpg", 90),
                        rough=1.0, metal=0.0, emis_tex=g.texture(emis_u8, "jpg", 92), emis_factor=(1, 1, 1))
    g.markup = {"TheaterRock": {"shader": "rock_fracture", "normal_space": "object", "macro_normal_scale": 1.0, "micro_normal_strength": 0.30,
                                "micro_scale": 14.0, "ao_strength": 0.92, "ao_light_affect": 0.80, "edge_sheen": 0.10, "baked_light_strength": 1.0}}
    meshes = [("TheaterRock", g.mesh("TheaterRock", P, Nv, F.astype(np.int32), m_rock, uv=UV)),
              ("Floor", g.mesh("Floor", fpos, np.array([[0, 1, 0]] * 4, np.float32), np.array([[0, 1, 2], [0, 2, 3]], np.int32), m_floor, uv=fuv))]
    g.build(meshes, screen_light={"energy": a.energy, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.16)
    for p in parts:
        if "tex" in p:
            t = p["tex"]
            mat = g.material(p["name"], base_tex=g.texture(t["albedo"], "png"), normal_tex=g.texture(t["normal"], "png"), rough=p["rough"],
                             metal=0.0, emis_tex=g.texture(t["emis"], "png"), emis_factor=p["emis_factor"], double=p.get("double", False))
        else:
            a_arr, e_arr = p["pal"]
            mat = g.material(p["name"], base_tex=g.texture(a_arr, "png"), rough=p.get("rough", 0.6), metal=0.0, emis_tex=g.texture(e_arr, "png"),
                             emis_factor=p.get("emis_factor", (1, 1, 1)), double=p.get("double", True))
            if p.get("extra"):
                ex = p["extra"]
                pbr = g.mats[mat]["pbrMetallicRoughness"]
                if "albedo" in ex:
                    pbr["baseColorTexture"] = {"index": g.texture(ex["albedo"], "png")}
                if "emis" in ex:
                    g.mats[mat]["emissiveTexture"] = {"index": g.texture(ex["emis"], "png")}
        if p.get("alpha"):
            g.mats[mat]["alphaMode"] = "MASK"; g.mats[mat]["alphaCutoff"] = p["alpha"]
        mi = g.mesh(p["name"], p["pos"], p["nrm"], np.asarray(p["idx"], np.int32), mat, uv=p["uv"], tan=p.get("tan"))
        if "col" in p:  # COLOR_0 as VEC4 (alpha = growth): the writer's col= is RGB only
            c8 = np.clip(np.asarray(p["col"]) * 255 + 0.5, 0, 255).astype(np.uint8)
            g.meshes[mi]["primitives"][0]["attributes"]["COLOR_0"] = g._acc(c8, 5121, "VEC4", 34962, norm=True)
        g.root.append(g.node(p["name"], mesh=mi))
    tag = D + ("-nofrac" if a.no_fracture else "") + ("-bare" if a.no_lichen and a.no_plants else "")
    path = out / f"theater_r2_{tag}.glb"
    total = g.write(path, f"TheaterR2{D}")
    stats.update(glb_mb=round(total / 2 ** 20, 1), seconds=round(time.time() - t0, 1),
                 total_tris=int(len(F) + sum(len(np.asarray(p["idx"])) for p in parts)))
    (out / f"theater_r2_{tag}.json").write_text(json.dumps(stats, indent=1))
    print(json.dumps(stats))


if __name__ == "__main__":
    main()
