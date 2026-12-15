#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 5. Same rock/rib geometry as iteration 4 (geo.npz from `grow4.py --stage geometry`); new textures:
  - rock detail: two granite-like tiles by face orientation (detail5.py); stronger strata contrast
  - glow: a luminescent stratum (thin bands that follow the bedding, offset at joints), not creases
  - floor: fracture-like calcite veins (en-echelon runs, offshoots) on the slab floor at 4096 px

  uv run worlds/grown-theater/grow5.py --stage bake --out OUT   # needs OUT/geo.npz, OUT/field.npz
  uv run worlds/grown-theater/grow5.py --stage glb --out OUT
"""
import argparse, json, sys, time
from pathlib import Path
import numpy as np
from scipy import ndimage

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import grow2
import grow3 as g3
import grow4 as g4
import textures3 as tx
import detail4 as d4
import detail5 as d5

log = g4.log
sstep = g3.sstep
FLOOR_ATLAS = 4096
FLOOR_BOX = g4.FLOOR_BOX


def hash01(i, salt=0):
    x = (np.asarray(i, np.int64) * 2654435761 + salt * 40503) & 0xFFFFFFFF
    x = (x ^ (x >> 15)) * 2246822519 & 0xFFFFFFFF
    x ^= x >> 13
    return (x & 0xFFFFFF) / float(0x1000000)


OFFSHOOT_RATE = 3.0
BAND_P = 1.15  # metres between luminescent strata along the bedding normal


def strata_glow(rf, ch, p, Ns, zg):
    """Emissive intensity (0..1) and a hue mix for points p: thin mineral bands that follow the bedding (same warped coordinate as the strata tone),
    offset by a few cm across joint cells so joints break them, with width and brightness varying along the band, plus sparse glowing crystals
    near a band. Density: zg (0 in the screen third) widens the dropout threshold so the front of the lit zone is patchy and the back near-continuous."""
    F0 = rf.fb.value(p, 0.25, 3.0)
    t = p @ rf.nb + 0.12 * F0
    q = p - 0.02 * Ns
    tq = q @ ch.N.T
    i1 = np.searchsorted(ch.bounds[1], tq[:, 1])
    i2 = np.searchsorted(ch.bounds[2], tq[:, 2])
    off = (hash01(i1 * 1009 + i2, 3) - 0.5) * 0.16
    tt = t + off
    kb = np.floor(tt / BAND_P).astype(np.int64)
    ctr = (kb + 0.5) * BAND_P + (hash01(kb, 5) - 0.5) * 0.5 * BAND_P
    d1 = tt - ctr
    # a thinner companion band on some of them
    comp = hash01(kb, 7) < 0.45
    d2 = tt - (ctr + 0.11 + 0.1 * hash01(kb, 9))
    wn = 0.5 + 0.5 * rf.fb.value(p, 0.6, 19.0)
    w = 0.009 + 0.013 * np.clip(wn, 0, 1)
    prof = np.exp(-(d1 / w) ** 2) + 0.22 * np.exp(-(d1 / (3.2 * w)) ** 2)
    prof2 = np.where(comp, 0.6 * np.exp(-(d2 / (0.55 * w)) ** 2), 0.0)
    band_on = (hash01(kb, 11) < 0.85)
    along = rf.fb.value(p, 0.9, 61.0)
    keep = sstep(0.50 - 0.95 * zg, 0.72 - 0.95 * zg, along * 0.5 + 0.5 + 0.2 * rf.fb.value(p, 2.2, 67.0))
    bright = 0.45 + 0.55 * sstep(-0.6, 0.8, rf.fb.value(p, 1.4, 71.0))
    line = (prof + prof2) * keep * bright * band_on
    sp = sstep(0.50, 0.78, rf.fb.value(p, 2.0, 43.0)) * np.exp(-(d1 / 0.10) ** 2) * band_on * (0.5 + 0.5 * keep)
    inten = np.clip(line + 1.1 * sp, 0, 1) * zg
    hue = sstep(0.2, 0.8, 0.5 + 0.5 * rf.fb.value(p, 0.5, 29.0))
    return inten, hue


def bake_rock5(ch, rock, log=log):
    t0 = time.time()
    S = g4.ROCK_ATLAS
    tid, bary = g3.raster(rock["uv"], rock["idx"], S)
    valid = tid >= 0
    iy, ix = np.nonzero(valid)
    f = tid[iy, ix]
    b = bary[iy, ix].astype(np.float64)
    tri = rock["idx"][f]
    interp = lambda a: np.einsum("nk,nkc->nc", b, a[tri])
    p, N = interp(rock["pos"]), interp(rock["nrm"])
    N /= np.linalg.norm(N, axis=1)[:, None]
    rf = g3.RockField(ch, log=log)
    albedo = np.zeros((S, S, 3), np.float32); orm = np.zeros((S, S, 3), np.float32); emis = np.zeros((S, S, 3), np.float32)
    n = len(p)
    TEAL, BLUE = g4.TEAL, np.array([0.25, 0.75, 1.0])
    for s0 in range(0, n, 300000):
        sl = slice(s0, s0 + 300000)
        c = rf.components(p[sl], N[sl])
        pp = p[sl]
        g = c["pg"]
        lum = 50.0 + g * (52.0 * (0.66 * c["tone"] + 0.10 * c["F2"]) + 22.0 * c["vein"] * (0.8 + 0.3 * c["tone"]) + 9.0 * c["vein2"] - 12.0 * c["seam"] + 4.0 * c["F1"])
        tint = g * 0.22 * c["tint"]
        rgb = np.stack([lum * (0.97 + 0.5 * tint), lum * 0.985, lum * (1.025 - 0.5 * tint)], 1).clip(4, 235)
        xb = rf.st.at(pp @ rf.nb)["xtal"]
        rough = np.clip(0.80 - 0.18 * g * c["hard"] - 0.08 * g * c["vein"] - 0.28 * g * xb, 0.22, 0.95)
        albedo[iy[sl], ix[sl]] = rgb
        orm[iy[sl], ix[sl]] = np.stack([np.clip(c["ao"], 0, 1) * 255, rough * 255, np.zeros_like(rough)], 1)
        zg = g4.zgate(pp[:, 2]) * (g > 0.5)
        inten, hue = strata_glow(rf, ch, pp, N[sl], zg)
        col = TEAL[None] * (1 - hue[:, None]) + BLUE[None] * hue[:, None]
        emis[iy[sl], ix[sl]] = inten[:, None] * col * 255
        log(f"    baked {min(s0 + 300000, n)}/{n} ({time.time() - t0:.0f}s)")
    alb = g3.dilate(albedo, valid).clip(0, 255).astype(np.uint8)
    om = g3.dilate(orm, valid).clip(0, 255).astype(np.uint8)
    em = np.where(valid[..., None], emis, 0).clip(0, 255).astype(np.uint8)
    return dict(albedo=alb, orm=om, emissive=em, emissive_texel_frac=float((em.max(2) > 40)[valid].mean()))


# ---- floor veins ------------------------------------------------------------------------------------------------------------------------
def vein_geometry(rng):
    """Lists of (p0, p1, width_m, strength) segments in the strike frame (s along strike, c across), metres."""
    segs = []

    def seg(a, b, w, k):
        segs.append((a, b, w, k))

    def offshoot(p, ang, length, w, k, depth):
        n = max(2, int(length / 0.025))
        d = np.array([np.cos(ang), np.sin(ang)])
        cur = np.array(p, float)
        for i in range(n):
            ang += rng.normal(0, 0.10)
            d = np.array([np.cos(ang), np.sin(ang)])
            nxt = cur + d * (length / n)
            seg(cur, nxt, w * (1 - 0.8 * i / n), k)
            cur = nxt
            if depth < 2 and rng.random() < 0.10:
                offshoot(cur, ang + rng.choice([-1, 1]) * np.radians(rng.uniform(25, 60)), length * rng.uniform(0.25, 0.5), w * 0.6, k, depth + 1)

    def main_vein(c0, ang0, w0, k, s0=-9.0, s1=9.0, jogs=0.7):
        s, c, ang = s0, c0, ang0
        while s < s1:
            L = rng.uniform(0.5, 2.2)
            s2 = s + L
            c2 = c + np.tan(ang) * L
            n = max(2, int(L / 0.03))
            for i in range(n):
                t0, t1 = i / n, (i + 1) / n
                wob = lambda t: 0.004 * np.sin(2 * np.pi * (t * L / 0.9 + c0))
                a = (s + (s2 - s) * t0, c + (c2 - c) * t0 + wob(t0)); bb = (s + (s2 - s) * t1, c + (c2 - c) * t1 + wob(t1))
                taper = 0.45 + 0.55 * np.sin(np.pi * (0.1 + 0.8 * (t0 + t1) / 2))
                seg(a, bb, w0 * taper * (0.8 + 0.4 * rng.random()), k)
            # fine offshoots along the run
            for _ in range(rng.poisson(L * OFFSHOOT_RATE)):
                t = rng.random()
                pt = (s + (s2 - s) * t, c + (c2 - c) * t)
                offshoot(pt, ang + rng.choice([-1, 1]) * np.radians(rng.uniform(22, 62)), rng.uniform(0.06, 0.45), w0 * rng.uniform(0.25, 0.5), k, 0)
            # en-echelon step: next run starts a little back and to the side, joined by a short oblique bridge
            if rng.random() < jogs:
                jog = rng.choice([-1, 1]) * rng.uniform(0.012, 0.04)
                ov = rng.uniform(0.03, 0.09)
                nxt = (s2 - ov, c2 + jog)
                seg((s2 - 0.01, c2), nxt, w0 * 0.35, k)
                s, c = nxt
            else:
                s, c = s2, c2
            ang += rng.normal(0, 0.006)
    for _ in range(15):
        main_vein(rng.uniform(-7.5, 7.5), rng.normal(0, 0.03), rng.uniform(0.003, 0.011), rng.uniform(0.55, 1.0))
    for _ in range(5):  # cross fractures, shorter, thinner
        s0 = rng.uniform(-6, 6)
        a = np.radians(rng.choice([-1, 1]) * rng.uniform(62, 80))
        main_vein(rng.uniform(-5, 5), a, rng.uniform(0.002, 0.005), rng.uniform(0.4, 0.8), s0=s0, s1=s0 + rng.uniform(1.5, 4.0))
    return segs


def rasterize_veins(segs, hb, S):
    from PIL import Image, ImageDraw
    x0, x1, z0, z1 = FLOOR_BOX
    sx_, sz_ = -hb[1], hb[0]  # strike unit vector
    ppm_x, ppm_z = S / (x1 - x0), S / (z1 - z0)
    img = Image.new("L", (S, S), 0)
    dr = ImageDraw.Draw(img)

    def px(p):
        s, c = p
        x = s * sx_ + c * hb[0]; z = s * sz_ + c * hb[1]
        return ((x - x0) * ppm_x, (z - z0) * ppm_z)
    ppm = 0.5 * (ppm_x + ppm_z)
    for a, b, w, k in segs:
        pa, pb = px(a), px(b)
        if max(pa[0], pb[0]) < -4 or min(pa[0], pb[0]) > S + 4 or max(pa[1], pb[1]) < -4 or min(pa[1], pb[1]) > S + 4:
            continue
        wp = max(w * 1.8 * ppm, 0.5)
        wi = max(1, int(round(wp)))
        val = int(255 * k * min(1.0, wp / wi))
        dr.line([pa, pb], fill=val, width=wi)
    a = np.asarray(img, np.float32) / 255.0
    return ndimage.gaussian_filter(a, 0.55)


def bake_floor5(ch, log=log):
    S = FLOOR_ATLAS
    x0, x1, z0, z1 = FLOOR_BOX
    xs = x0 + (np.arange(S) + 0.5) / S * (x1 - x0)
    zs = z0 + (np.arange(S) + 0.5) / S * (z1 - z0)
    X, Z = np.meshgrid(xs.astype(np.float32), zs.astype(np.float32))
    rng = np.random.default_rng(31)
    SL, SW = 1.2, 0.6
    row = np.floor((Z - z0) / SW).astype(np.int32)
    off = (rng.random(64) * SL).astype(np.float32)[row % 64]
    col = np.floor((X - x0 + off) / SL).astype(np.int32)
    sid = (row * 131 + col * 17) % 1021
    tone_s = np.random.default_rng(5).normal(size=1024).astype(np.float32)[sid]
    rgh_s = np.random.default_rng(6).random(1024).astype(np.float32)[sid]
    uu = (X - x0 + off) / SL % 1.0
    vv = (Z - z0) / SW % 1.0
    ed = np.minimum(np.minimum(uu * SL, (1 - uu) * SL), np.minimum(vv * SW, (1 - vv) * SW))
    joint = np.exp(-(ed / 0.0035) ** 2)
    nb = ch.N[0] / np.linalg.norm(ch.N[0])
    hb = np.array([nb[0], nb[2]]); hb /= max(np.linalg.norm(hb), 1e-6)
    fb = tx.Solid(tx.band_noise_3d(128, 8.0, 40.0, seed=91), vox=0.0125)
    m = 512
    gx, gz = np.meshgrid(np.linspace(x0, x1, m), np.linspace(z0, z1, m))
    lowf = fb.value(np.stack([gx.ravel(), np.zeros(m * m), gz.ravel()], 1), 3.0, 29.0).reshape(m, m)
    lowf = ndimage.zoom(lowf, S / m, order=1)[:S, :S].astype(np.float32)
    segs = vein_geometry(np.random.default_rng(77))
    vein = rasterize_veins(segs, hb, S)
    vk = np.clip(vein, 0, 1)
    base = 27 + 3.0 * tone_s + 2.0 * lowf - 11 * joint
    lumv = 40 + 90 * vk  # calcite fill, lighter and warmer
    cool = np.stack([base * 0.97, base * 1.0, base * 1.08], 2)
    warm = np.stack([lumv * 1.0, lumv * 0.97, lumv * 0.90], 2)
    rgb = (cool * (1 - vk[..., None]) + warm * vk[..., None]).clip(0, 255).astype(np.uint8)
    rough = 0.05 + 0.06 * rgh_s + 0.03 * vk + 0.25 * joint
    orm = np.stack([np.full_like(rough, 255), np.clip(rough, 0.02, 1) * 255, np.zeros_like(rough)], 2).astype(np.uint8)
    return dict(albedo=rgb, orm=orm, strike=[float(-hb[1]), float(hb[0])], rough_mean=float(rough.mean()), vein_frac=float((vk > 0.3).mean()), vein_segments=len(segs))


def bake(out):
    from PIL import Image
    t0 = time.time()
    (out / "tex").mkdir(exist_ok=True); (out / "prev").mkdir(exist_ok=True)
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    P = dict(grow2.BASE); P.update(grow2.VARIANTS[g3.VARIANT])
    C = dict(chm.CHAMBERS[P["chamber"]]); C["ramp_rise"] = 0.0
    ch = chm.Chamber(C)
    ch.fd = np.load(out / "field.npz")["fd"].astype(np.float32)
    meta = {}
    tiles = {}
    for name, fn in (("steep08", d5.steep_tile), ("bed08", d5.bed_tile)):
        t = fn(1024, 0.8)
        Image.fromarray(t["normal"]).save(out / "tex" / f"detail_{name}_normal.png", compress_level=3)
        Image.fromarray(t["albedo"]).save(out / "tex" / f"detail_{name}_albedo.png", compress_level=3)
        tiles[name] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
        s = d4.shade(t["normal"], (0.55, 0.45, 0.7))
        lit = (np.clip((0.1 + s[..., None] * 0.9) * t["albedo"] / 255.0, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8)
        Image.fromarray(np.vstack([np.hstack([lit[:512, :512], lit[512:, 512:]]), np.hstack([np.asarray(Image.fromarray(lit).resize((512, 512))), np.asarray(Image.fromarray(t["normal"]).resize((512, 512)))])])).save(out / "prev" / f"tile_{name}.png")
    t = d4.floor_tile(n=1024, size_m=1.0)
    Image.fromarray(t["normal"]).save(out / "tex" / "detail_floor_normal.png", compress_level=3)
    Image.fromarray(t["albedo"]).save(out / "tex" / "detail_floor_albedo.png", compress_level=3)
    tiles["floor"] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
    meta["tiles"] = tiles
    r = bake_rock5(ch, rock, log)
    for nm in ("albedo", "orm", "emissive"):
        Image.fromarray(r[nm]).save(out / "tex" / f"rock_{nm}.png", compress_level=3)
    meta["rock_emissive_texel_frac"] = r["emissive_texel_frac"]
    # previews: atlas crops at 1:1 (the 1.6 cm texel is what the client samples)
    Image.fromarray(np.hstack([r["albedo"][700:1212, 400:912], np.minimum(r["emissive"][700:1212, 400:912].astype(int) * 2, 255).astype(np.uint8)])).save(out / "prev" / "rock_crop.png")
    Image.fromarray(r["emissive"]).resize((1024, 1024)).save(out / "prev" / "rock_emissive_full.png")
    log(f"rock baked ({time.time() - t0:.0f}s)")
    fl = bake_floor5(ch, log)
    for nm in ("albedo", "orm"):
        Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png", compress_level=1)
    Image.fromarray(fl["albedo"][1200:2000, 1200:2400]).save(out / "prev" / "floor_crop_1to1.png")
    Image.fromarray(fl["albedo"][::4, ::4]).save(out / "prev" / "floor_full.png")
    meta.update(floor_strike=fl["strike"], floor_rough_mean=fl["rough_mean"], floor_vein_frac=fl["vein_frac"], floor_vein_segments=fl["vein_segments"])
    rib = g4.bake_ribs4(log)
    for nm in ("albedo", "normal", "orm", "emissive"):
        Image.fromarray(rib[nm]).save(out / "tex" / f"rib_{nm}.png")
    meta["rib_emissive_frac"] = rib["emissive_frac"]
    (out / "tex" / "bake.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"bake done ({time.time() - t0:.0f}s) {meta}")


# ---- glb -------------------------------------------------------------------------------------------------------------------------
STEEP_IDS = {2, 3, 4, 5, 6, 7, 10, 11}  # joint sets 1 and 2 (both signs), and world-axis x/z faces; the rest (bedding set 0, world y) take the bed tile


def make_glb5(path, name, geo, tex, tile_m=0.8, emissive=0.9, viewer=False):
    from glb4_out import Glb4
    rock, floor, tube, blob = geo["rock"], geo["floor"], geo["tube"], geo["blob"]
    g = Glb4("worlds/grown-theater/grow5.py")
    big = not viewer
    rk, rb, orm_r = (2048, 1024, 1024) if big else (1024, 512, 512)
    fa, fo = (4096, 2048) if big else (2048, 1024)
    qa, qn = (90, 92) if big else (82, 74)
    R = g4._resize
    t_ralb = g.texture(R(tex["rock_albedo"], rk), "jpg", qa)
    t_rorm = g.texture(R(tex["rock_orm"], orm_r), "jpg", 86)
    t_remi = g.texture(R(tex["rock_emissive"], rk), "png" if big else "jpg", 92 if big else 80)
    tsz = 1024 if big else 768
    t_sn = g.texture(R(tex["detail_steep08_normal"], tsz), "jpg", qn)
    t_bn = g.texture(R(tex["detail_bed08_normal"], tsz), "jpg", qn)
    t_falb = g.texture(R(tex["floor_albedo"], fa), "jpg", 90 if big else 84)
    t_form = g.texture(R(tex["floor_orm"], fo), "jpg", 90)
    t_fdn = g.texture(tex["detail_floor_normal"] if big else R(tex["detail_floor_normal"], 512), "jpg", qn if big else 82)
    t_balb = g.texture(R(tex["rib_albedo"], rb), "jpg", qa)
    t_bnrm = g.texture(R(tex["rib_normal"], rb), "jpg", 90 if big else 84)
    t_borm = g.texture(R(tex["rib_orm"], rb), "jpg", 86)
    t_bemi = g.texture(R(tex["rib_emissive"], rb), "png")
    mk = {"RockSteep": {"detail": {"uv": 1, "normal": "normalTexture"}}, "RockBed": {"detail": {"uv": 1, "normal": "normalTexture"}},
          "Floor": {"detail": {"uv": 1, "normal": "normalTexture"}, "clearcoat": 1.0, "clearcoat_roughness": 0.03}}
    if big:
        for nm, key in (("RockSteep", "detail_steep08_albedo"), ("RockBed", "detail_bed08_albedo"), ("Floor", "detail_floor_albedo")):
            ta = g.texture(tex[key], "jpg", 90)
            mk[nm]["detail"]["albedo"] = ta
            mk[nm]["albedo_gain"] = round(1.0 / g4._srgb_mean_linear(tex[key]), 3)
    g.markup = mk
    e = float(emissive)
    mat_kw = dict(base_tex=t_ralb, normal_texcoord=1, orm_tex=t_rorm, rough=1.0, emis_tex=t_remi, emis_factor=(e, e, e))
    m_steep = g.material("RockSteep", normal_tex=t_sn, **mat_kw)
    m_bed = g.material("RockBed", normal_tex=t_bn, **mat_kw)
    m_floor = g.material("Floor", base_tex=t_falb, normal_tex=t_fdn, normal_texcoord=1, orm_tex=t_form, rough=1.0)
    m_ribs = []
    for i, (lo, hi, rel) in enumerate(g4.RIB_BANDS):
        if rel == 0:
            m_ribs.append(g.material("Rib", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0))
        else:
            m_ribs.append(g.material(f"RibGlow{i}", base_tex=t_balb, normal_tex=t_bnrm, orm_tex=t_borm, rough=1.0, emis_tex=t_bemi, emis_factor=(e * rel,) * 3))
    TL = tile_m
    r = float(np.median((rock["pos"] * rock["tan"][:, :3]).sum(1)[np.abs(rock["uv1"][:, 0]) > 0.5] / rock["uv1"][np.abs(rock["uv1"][:, 0]) > 0.5, 0]))
    r = min((0.8, 1.0), key=lambda x: abs(x - r))
    rock_uv1 = rock["uv1"] * (r / TL)
    sx, sz = tex["floor_strike"]
    Tn = np.array([sx, 0, sz]); Bn = np.cross([0, 1, 0], Tn)
    fp = floor["pos"]
    floor_uv1 = np.stack([fp @ Tn, -(fp @ Bn)], 1)
    floor_tan = np.tile([sx, 0.0, sz, 1.0], (len(fp), 1))
    tn = None if viewer else True
    nodes = [("Floor", g.mesh("Floor", floor["pos"], floor["nrm"], floor["idx"], m_floor, uv=floor["uv"], tan=floor_tan if tn else None, uv1=floor_uv1))]
    rk_all = dict(pos=rock["pos"], nrm=rock["nrm"], uv=rock["uv"], tan=rock["tan"], col=np.ones((len(rock["pos"]), 3)), idx=rock["idx"], uv1=rock_uv1)
    steep_v = np.isin(rock["mapid"], list(STEEP_IDS))
    steep_t = steep_v[rock["idx"][:, 0]]
    counts = {}
    for nm, sel, mat in (("RockSteep", steep_t, m_steep), ("RockBed", ~steep_t, m_bed)):
        ids = rock["idx"][sel]
        used, inv = np.unique(ids.reshape(-1), return_inverse=True)
        counts[nm] = int(sel.sum())
        nodes.append((nm, g.mesh(nm, rock["pos"][used], rock["nrm"][used], inv.reshape(-1, 3), mat, uv=rock["uv"][used], tan=rock["tan"][used] if tn else None, uv1=rock_uv1[used])))
    rib_all = g4._cat(tube, blob)
    zc = rib_all["pos"][rib_all["idx"]][:, :, 2].mean(1)
    rib_tris = 0
    for i, (lo, hi, rel) in enumerate(g4.RIB_BANDS):
        sel = (zc >= lo) & (zc < hi)
        if not sel.any():
            continue
        b = g4._sub(rib_all, sel)
        rib_tris += int(len(b["idx"]))
        nm = "Ribs" if rel == 0 else f"RibsGlow{i}"
        nodes.append((nm, g.mesh(nm, b["pos"], b["nrm"], b["idx"], m_ribs[i], uv=b["uv"], tan=b["tan"] if tn else None, col=b["col"] if tn else None)))
    g.build(nodes, screen_light=dict(energy=1.0, range=14.0), extras={"variant": name, "grown_theater_5": True, "detail_tile_m": TL, "emissive": e})
    g.env.update(ambient=[0.10, 0.10, 0.11], ambient_energy=1.0)
    size = g.write(path, f"grown-theater-5 {name}")
    return dict(path=str(path), bytes=size, texture_bytes=g.image_bytes, triangles=int(len(floor["idx"]) + len(rock["idx"]) + rib_tris), rock_tris=counts,
                rib_tris=rib_tris, detail_texels_per_m=1024.0 / TL, emissive=e)


VARIANTS5 = {"A": dict(tile_m=0.8, emissive=0.90, label="best guess (4C strength)"), "B": dict(tile_m=0.8, emissive=0.50, label="emissive 0.5"),
             "C": dict(tile_m=0.5, emissive=0.90, label="0.5 m detail tile (2048 texels/m)")}


def glb_stage(out):
    from PIL import Image
    Image.MAX_IMAGE_PIXELS = None
    z = np.load(out / "geo.npz")
    geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
    names = ["rock_albedo", "rock_orm", "rock_emissive", "floor_albedo", "floor_orm", "rib_albedo", "rib_normal", "rib_orm", "rib_emissive",
             "detail_steep08_normal", "detail_steep08_albedo", "detail_bed08_normal", "detail_bed08_albedo", "detail_floor_normal", "detail_floor_albedo"]
    tex = {n: np.asarray(Image.open(out / "tex" / (n + ".png"))) for n in names}
    tex["floor_strike"] = json.loads((out / "tex" / "bake.json").read_text())["floor_strike"]
    res = {}
    full, view = out / "glb5-full", out / "glb5"
    full.mkdir(exist_ok=True); view.mkdir(exist_ok=True)
    for nm, kw in VARIANTS5.items():
        kw = dict(kw); kw.pop("label")
        res[nm] = make_glb5(full / f"{nm}-theater5.glb", nm, geo, tex, viewer=False, **kw)
        res[nm + "-viewer"] = make_glb5(view / f"{nm}-theater5-viewer.glb", nm, geo, tex, viewer=True, **kw)
        log(nm, res[nm]["bytes"], res[nm + "-viewer"]["bytes"])
    (out / "glb5.json").write_text(json.dumps(res, indent=1))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["bake", "glb"])
    ap.add_argument("--out", default="out5")
    a = ap.parse_args()
    out = Path(a.out)
    if a.stage == "bake":
        bake(out)
    else:
        glb_stage(out)


if __name__ == "__main__":
    main()
