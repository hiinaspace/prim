#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 8: fractured crystal blocks (flat faces, narrow bevels), glow as crystal seams, dark polished granite floor.

Rock geometry is iteration 7's pipeline (block field, bevel, wear, spalls, 2 cm marching cubes, QEM, atlas, split normals) with the parts that
made faces lumpy taken out of the faces:
  - no face warp (warp = 0), no light field blur (fsmooth = 0): a face is the exact plane of its joint, so marching cubes returns exact planes and
    QEM collapses them at zero error, which leaves the triangle budget to the edges;
  - bevel with one narrow radius (about one voxel), wear confined to a few millimetres and gated by noise, a small smooth-intersection radius;
  - spalls (conchoidal chips) and split normals kept as in 7.
  8A: bevel sigma 1.4 cm, wear 1.2 cm at most. 8B: sigma 2.0-3.0 cm, wear 2 cm, more and slightly bigger chips, and stepped cleavage terraces
  (2 cm ledges, 1.2 cm transition) on a random 40 % of the bedding layers.
Glow: crystal seams from the fracture geometry (seams8.py), replacing the 3D-noise band mask of 5b to 7. Floor: no veins (grow5b veins=False), a
fine-speckle detail tile and a nearly flat detail normal, clearcoat as before (markup) plus KHR_materials_clearcoat for viewers that read it.

  uv run grow8.py --stage geometry --variant A --src /w --out out      # src has geo.npz (iteration 6 ribs and floor); also writes seams
  uv run grow8.py --stage bake --variant A --out out --tex5b /w/tex5b
  uv run grow8.py --stage glb --variant A --out out --tex5b /w/tex5b --dest out/glb8
  uv run grow8.py --stage flat --src DIR                               # flatness of an existing geo.npz + geo.json (iteration 7 baseline)
  uv run grow8.py --stage check ...                                    # see check()
"""
import argparse, json, os, struct, sys, time
from pathlib import Path
import numpy as np
from scipy import ndimage

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chamber as chm
import grow3 as g3
import grow4 as g4
import shell4
import edges7
import grow7 as g7
import seams8

log = g4.log
SHELL_TRIS = 130000

PARAMS = {
    "A": dict(R0=0.025, bevel_s=0.014, bevel_l=0.014, bevel_bias=0.0, wear1=0.25, wear2=0.0, wear_cap=0.012, spall_r=(0.025, 0.055), spall_p=0.35,
              warp=0.0, lam=[1.2, 0.6, 0.3], step=0.0, step_frac=0.0, fsmooth=0.0, tris=SHELL_TRIS, sheet_frac=0.25, split_deg=3.0),
    "B": dict(R0=0.035, bevel_s=0.020, bevel_l=0.030, bevel_bias=0.1, wear1=0.6, wear2=0.0, wear_cap=0.020, spall_r=(0.03, 0.06), spall_p=0.45,
              warp=0.0, lam=[1.2, 0.6, 0.3], step=0.02, step_frac=0.4, fsmooth=0.0, tris=SHELL_TRIS, sheet_frac=0.5, split_deg=3.0),
}


class Chamber8(g7.Chamber7):
    """Chamber7 with narrow stepped terraces: a bedding layer is shifted by up to `step` (a random `step_frac` of the layers), over a 1.2 cm
    transition at the bedding plane, so a steep face shows ledges at the bedding planes instead of a lumpy warp."""

    def __init__(self, C, h, prm):
        super().__init__(C, h, prm)
        r = np.random.default_rng(C["seed"] + 88)
        self.layer_off = self.layer_off * (r.random(len(self.layer_off)) < prm.get("step_frac", 0.0))

    def step_term(self, P):
        if self.prm["step"] == 0:
            return 0.0
        t0 = P @ self.N[0]
        b = self.bounds[0]
        i = np.clip(np.searchsorted(b, t0) - 1, 0, len(b) - 1)
        o = self.layer_off
        hw = 0.012
        d_lo, d_hi = t0 - b[i], b[np.minimum(i + 1, len(b) - 1)] - t0
        v = o[i + 1]
        v = np.where(d_lo < hw, o[i + 1] + (o[i] - o[i + 1]) * (1 - g7.sstep(0.0, hw, d_lo)) * 0.5, v)
        v = np.where(d_hi < hw, v + (o[np.minimum(i + 2, len(o) - 1)] - v) * (1 - g7.sstep(0.0, hw, d_hi)) * 0.5, v)
        return v


g7.Chamber7 = Chamber8  # build_field looks the class up by name in grow7's namespace
_SPLIT = [12.0]
_corner_normals7 = g7.corner_normals
# a face keeps its own plane normal once the vertex normal is more than split_deg off it (7: 12 degrees, so a big face next to a bevel shaded
# smooth by up to 12 degrees); a bevel triangle is itself a narrow strip, so its own normal and the vertex normal agree
g7.corner_normals = lambda ch, P3, idx, pull=0.25, thr_deg=None: _corner_normals7(ch, P3, idx, pull, _SPLIT[0])


# ---- measures ----------------------------------------------------------------------------------------------------------------------------
def flatness(pos, nrm, idx, N, deg=2.0):
    """Share of rock surface area whose triangle normal is within `deg` of its fracture plane (the nearest of the three joint-set normals, either sign).
    `shaded` additionally needs all three stored corner normals within `deg` of that plane normal. `away_from_screen` drops triangles with centroid z < -1
    (the calm third, flat by construction)."""
    pos = np.asarray(pos, np.float64)
    t = pos[idx]
    fn = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    a = np.linalg.norm(fn, axis=1) * 0.5
    fn = fn / np.maximum(2 * a, 1e-12)[:, None]
    c = fn @ N.T
    k = np.abs(c).argmax(1)
    Nk = N[k] * np.sign(c[np.arange(len(c)), k])[:, None]
    dev = np.degrees(np.arccos(np.clip((fn * Nk).sum(1), -1, 1)))
    cn = np.asarray(nrm, np.float64)[idx]
    sdev = np.degrees(np.arccos(np.clip((cn * Nk[:, None, :]).sum(-1), -1, 1))).max(1)
    far = t[:, :, 2].mean(1) > -1.0
    out = {}
    for d in (1.0, deg, 5.0):
        m = dev < d
        out[f"geom_lt{d:g}deg"] = float(a[m].sum() / a.sum())
    m = (dev < deg) & (sdev < deg)
    out[f"shaded_lt{deg:g}deg"] = float(a[m].sum() / a.sum())
    m = dev < deg
    out[f"geom_lt{deg:g}deg_away_from_screen"] = float(a[m & far].sum() / a[far].sum())
    out["area_m2"] = float(a.sum()); out["tris"] = int(len(idx))
    out["tris_per_m2"] = float(len(idx) / a.sum())
    return out


def flat_stage(src, out):
    z = np.load(Path(src) / "geo.npz")
    g = json.loads((Path(src) / "geo.json").read_text())
    N = np.array(g["joint_normals"])
    r = flatness(z["rock_pos"], z["rock_nrm"], z["rock_idx"], N)
    log(json.dumps(r, indent=1))
    Path(out).mkdir(parents=True, exist_ok=True)
    (Path(out) / "flat.json").write_text(json.dumps(r, indent=1))


# ---- geometry ----------------------------------------------------------------------------------------------------------------------------
def build_mesh(prm, log=log):
    t0 = time.time()
    _SPLIT[0] = float(prm.get("split_deg", 12.0))
    P, C, ch0 = g3.build_chamber(log)
    chips = list(ch0.chip_spec)
    ch, nsp = g7.build_field(C, chips, prm, log)
    from skimage.measure import marching_cubes
    H = g7.H7
    v, F, _, _ = marching_cubes(ch.f, 0.0, spacing=(H, H, H))
    v = v.astype(np.float64) + chm.GRID_LO
    F = F.astype(np.int64)
    log(f"  marching cubes {H * 100:.0f} cm: {len(F)} triangles ({time.time() - t0:.0f}s)")
    n, a = shell4.face_normals(v, F)
    c = v[F].mean(1)
    sub = slice(None, None, max(1, len(c) // 3000))
    g = g7.gradn(ch, c[sub])
    if (n[sub] * g).sum(1).mean() < 0:
        F = F[:, ::-1]
    F = np.ascontiguousarray(F)
    fl = np.abs(v[:, 1]) < 0.004
    v[fl, 1] = 0.0
    v, F = shell4.weld(v, F)
    v4, F4 = shell4.simplify(v, F, int(prm["tris"] * g7.TRIS_SCALE) + 400, log)
    fl = np.abs(v4[:, 1]) < 0.004
    v4[fl, 1] = 0.0
    log(f"  decimated to {len(F4)} triangles ({time.time() - t0:.0f}s)")
    return C, ch, nsp, v4, F4


def geometry8(out, src, variant):
    t0 = time.time()
    prm = PARAMS[variant]
    C, ch, nsp, v4, F4 = build_mesh(prm)
    rock, floor, sst = g7.process7(v4, F4, ch, log=log)
    z = np.load(Path(src) / "geo.npz")
    tube = {k[5:]: z[k] for k in z.files if k.startswith("tube_")}
    blob = {k[5:]: z[k] for k in z.files if k.startswith("blob_")}
    ribs = {}
    for nm, d in (("tube", tube), ("blob", blob)):
        d["pos"], ribs[nm] = g7.reseat_ribs(ch, d["pos"].astype(np.float64), log)
        d["pos"] = d["pos"].astype(np.float32)
    rep = edges7.report(rock["pos"], rock["nrm"], rock["idx"])
    log("  crease runs:", json.dumps(rep))
    N = ch.N
    flat = flatness(rock["pos"], rock["nrm"], rock["idx"], N)
    log("  flatness:", json.dumps(flat))
    # coarse field for the AO bake, as in 7
    ch6 = chm.Chamber(C)
    st = int(round(0.06 / g7.H7))
    f6 = ch.f[::st, ::st, ::st][:ch6.shape[0], :ch6.shape[1], :ch6.shape[2]]
    assert f6.shape == ch6.shape, (f6.shape, ch6.shape)
    inside = f6 < 0
    d_in = ndimage.distance_transform_edt(inside).astype(np.float32) * ch6.h
    d_out = ndimage.distance_transform_edt(~inside).astype(np.float32) * ch6.h
    fd = d_out - d_in
    near = np.abs(f6) < 1.5 * ch6.h
    fd[near] = f6[near]
    np.savez_compressed(Path(out) / "field.npz", fd=fd.astype(np.float16))
    np.savez_compressed(Path(out) / "geo.npz", **{f"rock_{k}": v_ for k, v_ in rock.items()}, **{f"floor_{k}": v_ for k, v_ in floor.items()},
                        **{f"tube_{k}": v_ for k, v_ in tube.items()}, **{f"blob_{k}": v_ for k, v_ in blob.items()})
    tri = dict(floor=int(len(floor["idx"])), rock=int(len(rock["idx"])), ribs=int(len(tube["idx"]) + len(blob["idx"])))
    tri["total"] = sum(tri.values())
    (Path(out) / "prev").mkdir(exist_ok=True)
    g7.preview(rock, Path(out) / "prev", f"geo8{variant}")
    # crystal seams from the final field
    rng = np.random.default_rng(C["seed"] + 801)
    vn = g7.gradn(ch, rock["pos"])
    arete = seams8.arete_chains(ch, log)
    sheet = seams8.sheet_chains(ch, rock["pos"].astype(np.float64), vn, rng, log)
    chains = arete + sheet
    S, meta = seams8.build_candidate_strips(ch, chains, log)
    packed = seams8.pack_chains(chains, meta)
    np.savez_compressed(Path(out) / "seams_cand.npz", **{f"s_{k}": v for k, v in S.items()}, **packed)
    (Path(out) / "geo.json").write_text(json.dumps(dict(variant=variant, params=prm, shell=sst, ribs=ribs, spalls=nsp, creases=rep, flatness=flat, triangles=tri,
                                                        seam_candidates=dict(arete=len(arete), sheet=len(sheet), area_m2=float(packed["area"].sum()),
                                                                             length_m=float(packed["length"].sum())),
                                                        joint_normals=ch.N.tolist(), chamber=C, seconds=round(time.time() - t0, 1)), indent=1, default=str))
    log(f"geometry stage done: {tri} ({time.time() - t0:.0f}s)")


def sweep8(out, names):
    """Field, mesh, flatness and shaded previews for parameter sets NAME=json on top of A (no atlas, no bake, no seams)."""
    from PIL import Image
    for spec in names:
        nm, _, js = spec.partition("=")
        prm = dict(PARAMS["A"]); prm.update(json.loads(js) if js else {})
        t0 = time.time()
        C, ch, nsp, v4, F4 = build_mesh(prm)
        cn, sf = g7.corner_normals(ch, v4, F4)
        sp, sn, si = v4[F4].reshape(-1, 3), cn.reshape(-1, 3), np.arange(3 * len(F4)).reshape(-1, 3)
        (Path(out) / "prev").mkdir(parents=True, exist_ok=True)
        g7.preview(dict(pos=sp, nrm=sn, idx=si), Path(out) / "prev", nm)
        fl = flatness(sp, sn, si, ch.N)
        rep = edges7.report(sp, sn, si)
        log(nm, "tris", len(F4), "spalls", nsp, "split", round(sf, 3), "flat", json.dumps({k: round(v, 3) for k, v in fl.items()}),
            "hard", json.dumps({k: rep["hard_split"][k] for k in ("longest", "total", "over1")}), f"{time.time() - t0:.0f}s")


# ---- floor detail tile --------------------------------------------------------------------------------------------------------------------
def floor_tiles(seed=8):
    """Detail tiles for the dark polished granite floor: fine speckle in the albedo (multiplied, mean-normalised by the exporter), a normal map that is
    flat to within about 0.6 degrees so the clearcoat reflection of the screen stays clean."""
    import grain2 as gr
    import detail4 as d4
    n = gr.N
    rng = np.random.default_rng(seed)
    bl = lambda x, s: ndimage.gaussian_filter(x, s, mode="wrap")
    unit = lambda x: x / x.std()
    fine = unit(bl(rng.normal(size=(n, n)), 1.0)); mid = unit(bl(rng.normal(size=(n, n)), 3.0))
    tone = 0.80 * (1 + 0.075 * fine + 0.05 * mid)
    fl = bl((rng.random((n, n)) < 0.0012).astype(float), 1.0)
    tone = np.clip(tone + 0.20 * fl / max(fl.max(), 1e-9), 0.4, 1.0)  # sparse mica glints
    alb = np.stack([tone, tone * 0.99, tone * 0.985], 2)
    h = unit(bl(rng.normal(size=(n, n)), 1.5))
    sx, sy = np.gradient(h)
    k = np.tan(np.radians(0.6)) / np.sqrt((sx ** 2 + sy ** 2).mean())
    return dict(normal=d4.pack(d4.to_normal(sx * k, sy * k)), albedo=(alb * 255 + 0.5).astype(np.uint8),
                slope_rms_deg=0.6)


# ---- bake and glb ------------------------------------------------------------------------------------------------------------------------
def bake8(out, variant, tex5b, area_target):
    from PIL import Image
    import grow5 as g5
    import grow5b as b5
    import grow6 as g6
    t0 = time.time()
    out = Path(out); (out / "tex").mkdir(exist_ok=True); (out / "prev").mkdir(exist_ok=True)
    meta = {}
    for nm, sd, ang, strike in (("steep08", 41, (0.0, 60.0, 120.0), 0.0), ("bed08", 77, (20.0, 80.0, 140.0), 30.0)):
        g6.seed = sd
        t = g6.tile_P6(sd, ang, strike)
        Image.fromarray(t["normal"]).save(out / "tex" / f"detailP_{nm}_normal.png", compress_level=3)
        Image.fromarray(t["albedo"]).save(out / "tex" / f"detailP_{nm}_albedo.png", compress_level=3)
        meta[nm] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
    ft = floor_tiles()
    Image.fromarray(ft["normal"]).save(out / "tex" / "detail_floor_normal.png", compress_level=3)
    Image.fromarray(ft["albedo"]).save(out / "tex" / "detail_floor_albedo.png", compress_level=3)
    meta["floor_tile"] = dict(slope_rms_deg=ft["slope_rms_deg"])
    ch = b5.load_ch(out)
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    g5.strata_glow = lambda rf, ch_, p, Ns, zg: (np.zeros(len(p)), np.zeros(len(p)))  # no emissive in the macro atlas
    r = g5.bake_rock5(ch, rock, log)
    for nm in ("albedo", "orm"):
        Image.fromarray(r[nm]).save(out / "tex" / f"rock_{nm}.png", compress_level=3)
    log(f"rock baked ({time.time() - t0:.0f}s)")
    fl = b5.bake_floor5b(ch, log, lum=(44, 70), rough_v=0.20, offshoot=0.30, warm_rgb=(1.0, 0.98, 0.94), veins=False)
    for nm in ("albedo", "orm"):
        Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png", compress_level=1)
    meta.update(floor_strike=fl["strike"], floor_vein_frac=fl["vein_frac"], floor_vein_segments=fl["vein_segments"], floor_rough_mean=fl["rough_mean"])
    sc = np.load(out / "seams_cand.npz")
    S = {k[2:]: sc[k] for k in sc.files if k.startswith("s_")}
    packed = {k: sc[k] for k in sc.files if not k.startswith("s_")}
    prm = PARAMS[variant]
    strips, chosen, tri_chain, st = seams8.select(S, packed, area_target, prm["sheet_frac"], N=np.array(json.loads((out / "geo.json").read_text())["joint_normals"]))
    np.savez_compressed(out / "strips.npz", **strips)
    np.savez_compressed(out / "strips_view.npz", **strips)
    np.savez_compressed(out / "strips_chains.npz", chosen=np.array(chosen), tri_chain=tri_chain)
    meta["strips"] = st; meta["strips_viewer"] = st; meta["area_target_m2"] = float(area_target)
    (out / "tex" / "bake8.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"bake8 done ({time.time() - t0:.0f}s) {meta}")


EM7_MEAN = 0.1136  # mean emissive value of 7's strip_em texture (grow5b.strip_texture)


def strip_texture8(W=1024, H=64, seed=8, gain=1.0):
    """Crystal-seam emissive: a clean bright core along the seam (u along, v across -1..1), thin soft halo, slow brightness/hue drift.
    No cells, no blobs: the shape comes from the fracture geometry, the texture only supplies a crisp line."""
    import grow5b as b5
    rng = np.random.default_rng(seed)
    uu = (np.arange(W) + 0.5) / W
    av = np.abs((np.arange(H) + 0.5) / H * 2 - 1)[:, None] * np.ones((1, W))
    core = 1 / (1 + np.exp(-(0.32 - av) / 0.05))
    halo = 0.28 * np.exp(-(av / 0.62) ** 2) * (1 - 0.7 * core)
    drift = 0.8 + 0.2 * np.tanh(1.2 * b5._pnoise(uu, (2, 5, 9), rng.random(3), (0.6, 0.4, 0.25)))
    inten = (core + halo) * drift[None, :] * np.clip((1 - av) / 0.2, 0, 1)
    hue = 0.5 + 0.5 * np.tanh(1.5 * b5._pnoise(uu, (1, 3), rng.random(2), (0.7, 0.4)))
    TEAL = np.array([0.10, 1.0, 0.85]); BLUE = np.array([0.25, 0.75, 1.0])
    col = TEAL[None, None] * (1 - hue[None, :, None]) + BLUE[None, None] * hue[None, :, None]
    col = np.clip(col + 0.3 * (core ** 3)[..., None], 0, 1)
    em = np.clip(inten[..., None] * col, 0, 1) * gain
    al = np.clip(inten * 1.35, 0, 1)
    return (em * 255 + 0.5).astype(np.uint8), (al * 255 + 0.5).astype(np.uint8)


def glb8(out, variant, tex5b, dest):
    from PIL import Image
    import grow5b as b5
    Image.MAX_IMAGE_PIXELS = None
    out = Path(out)
    z = np.load(out / "geo.npz")
    geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
    t5 = Path(tex5b)
    tex = {n: np.asarray(Image.open(t5 / (n + ".png"))) for n in ["rib_albedo", "rib_normal", "rib_orm", "rib_emissive", "strip_em", "strip_alpha"]}
    s = np.load(out / "strips.npz"); strips = {k: s[k] for k in s.files}
    sp, si = strips["pos"].astype(np.float64), strips["idx"].astype(np.int64)
    area = float(0.5 * np.linalg.norm(np.cross(sp[si[:, 1]] - sp[si[:, 0]], sp[si[:, 2]] - sp[si[:, 0]]), axis=1).sum())
    m0 = float(strip_texture8()[0].mean() / 255)
    # keep the emitted light (area x mean emissive) at 7's level: 7's strips were 19.44 m2 of a texture with mean EM7_MEAN
    gain = min(1.0, 19.44 * EM7_MEAN / (area * m0))
    tex["strip_em"], tex["strip_alpha"] = strip_texture8(gain=gain)
    emit = dict(area_m2=area, mean_em=m0 * gain, gain=gain, emit=area * m0 * gain, emit7=19.44 * EM7_MEAN)
    (out / "emit8.json").write_text(json.dumps(emit, indent=1)); log("emit", emit)
    for n in ("rock_albedo", "rock_orm", "floor_albedo", "floor_orm", "detail_floor_normal", "detail_floor_albedo"):
        tex[n] = np.asarray(Image.open(out / "tex" / (n + ".png")))
    for nm in ("steep08", "bed08"):
        tex[f"detail_{nm}_normal"] = np.asarray(Image.open(out / "tex" / f"detailP_{nm}_normal.png"))
        tex[f"detail_{nm}_albedo"] = np.asarray(Image.open(out / "tex" / f"detailP_{nm}_albedo.png"))
    tex["floor_strike"] = json.loads((out / "tex" / "bake8.json").read_text())["floor_strike"]
    dest = Path(dest); dest.mkdir(parents=True, exist_ok=True)
    full = dest.parent / (dest.name + "-full"); full.mkdir(exist_ok=True)
    res = {}
    res["full"] = b5.make_glb5b(full / f"{variant}-theater8.glb", geo, tex, strips, viewer=False, tag=f"8{variant}", floor_clearcoat=True)
    res["viewer"] = b5.make_glb5b(dest / f"{variant}-theater8-viewer.glb", geo, tex, strips, viewer=True, tag=f"8{variant}", floor_clearcoat=True)
    log(variant, res["full"]["bytes"], res["viewer"]["bytes"])
    (out / f"glb8{variant}.json").write_text(json.dumps(res, indent=1))


# ---- glb reader and the machine check ----------------------------------------------------------------------------------------------------
def read_glb(path):
    b = Path(path).read_bytes()
    jl, _ = struct.unpack_from("<II", b, 12)
    js = json.loads(b[20:20 + jl])
    off = 20 + jl + 8
    binb = b[off:]
    return js, binb


def _acc(js, binb, i):
    a = js["accessors"][i]; bv = js["bufferViews"][a["bufferView"]]
    dt = {5126: np.float32, 5125: np.uint32, 5123: np.uint16}[a["componentType"]]
    nc = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}[a["type"]]
    o = bv.get("byteOffset", 0) + a.get("byteOffset", 0)
    arr = np.frombuffer(binb, dt, a["count"] * nc, o)
    return arr.reshape(a["count"], nc) if nc > 1 else arr


def glb_stats(path):
    js, binb = read_glb(path)
    out = {"bytes": int(Path(path).stat().st_size), "meshes": {}}
    for m in js["meshes"]:
        pr = m["primitives"][0]
        P = _acc(js, binb, pr["attributes"]["POSITION"]).astype(np.float64)
        I = _acc(js, binb, pr["indices"]).reshape(-1, 3).astype(np.int64)
        t = P[I]
        ar = 0.5 * np.linalg.norm(np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0]), axis=1)
        mat = js["materials"][pr["material"]]
        out["meshes"][m["name"]] = dict(tris=int(len(I)), area_m2=float(ar.sum()), material=mat["name"], verts=int(len(P)),
                                        emissive=("emissiveTexture" in mat), extensions=sorted(mat.get("extensions", {})))
    out["materials"] = {m["name"]: m for m in js["materials"]}
    out["extensionsUsed"] = js.get("extensionsUsed", [])
    return out, js, binb


def check(root, glb7_dir, out_dir):
    """Machine check for iteration 8. `root` holds geo8A.json/geo8B.json, seams (strips_chains, seams_cand) and glbs per variant (see files below)."""
    root = Path(root)
    res = {"pass": True, "items": []}

    def chk(name, ok, detail):
        res["items"].append(dict(name=name, ok=bool(ok), detail=detail))
        res["pass"] &= bool(ok)
        log(("PASS " if ok else "FAIL ") + name, detail)
    s7, js7, b7 = glb_stats(Path(glb7_dir) / "A-theater7-viewer.glb")
    g7j = json.loads((Path(glb7_dir) / "geo7A.json").read_text())
    f7 = json.loads((Path(glb7_dir) / "flat7A.json").read_text())
    area7 = s7["meshes"]["GlowStrips"]["area_m2"]
    rock_area7 = g7j["shell"]["area_m2"]
    table = {"7A": dict(tris_rock=g7j["shell"]["rock_tris"], glb_bytes=s7["bytes"], flat=f7, strip_area=area7, strip_share=area7 / rock_area7,
                        strip_tris=s7["meshes"]["GlowStrips"]["tris"])}
    for v in ("A", "B"):
        d = root / v
        gj = json.loads((d / "geo.json").read_text())
        s8, js8, b8 = glb_stats(d / "glb8" / f"{v}-theater8-viewer.glb")
        sf, _, _ = glb_stats(d / "glb8-full" / f"{v}-theater8.glb")
        rk = gj["shell"]["rock_tris"]
        fl = gj["flatness"]
        st = s8["meshes"]["GlowStrips"]
        table[f"8{v}"] = dict(tris_rock=rk, glb_bytes=s8["bytes"], glb_full_bytes=sf["bytes"], flat=fl, strip_area=st["area_m2"],
                              strip_share=st["area_m2"] / gj["shell"]["area_m2"], strip_tris=st["tris"])
        chk(f"{v}: rock tris within the 7A budget", rk <= g7j["shell"]["rock_tris"] + 11200, f"{rk} vs 7A {g7j['shell']['rock_tris']} (+11.2k allowed: shell budget 150k)")
        chk(f"{v}: shell tris <= 150k", rk <= 150000, rk)
        chk(f"{v}: viewer glb under 11 MB", s8["bytes"] < 11 * 1024 * 1024, s8["bytes"])
        chk(f"{v}: flatness (geometry, <2 deg) improved over 7A", fl["geom_lt2deg"] > f7["geom_lt2deg"], f"{fl['geom_lt2deg']:.3f} vs {f7['geom_lt2deg']:.3f}")
        chk(f"{v}: flatness (shaded) improved over 7A", fl["shaded_lt2deg"] > f7["shaded_lt2deg"], f"{fl['shaded_lt2deg']:.3f} vs {f7['shaded_lt2deg']:.3f}")
        # floor material: no light-vein texture
        fm = s8["materials"]["Floor"]
        fb = fm["pbrMetallicRoughness"]
        bake = json.loads((d / "tex" / "bake8.json").read_text())
        chk(f"{v}: floor has no vein segments and zero vein fraction", bake["floor_vein_segments"] == 0 and bake["floor_vein_frac"] == 0.0,
            f"segments {bake['floor_vein_segments']} fraction {bake['floor_vein_frac']}")
        chk(f"{v}: floor clearcoat carried (markup + KHR_materials_clearcoat)", "KHR_materials_clearcoat" in fm.get("extensions", {}) and
            js8["extensions"]["PRIM_world"]["materials"]["Floor"].get("clearcoat", 0) > 0, "KHR_materials_clearcoat in material, clearcoat in PRIM_world markup")
        chk(f"{v}: floor has no emissive", "emissiveFactor" not in fm and "emissiveTexture" not in fm, "none")
        # floor albedo texture: dark and without light vein pixels (decoded from the glb image)
        try:
            from PIL import Image
            import io
            ti = fb["baseColorTexture"]["index"]; img = js8["textures"][ti]["source"]; bv = js8["bufferViews"][js8["images"][img]["bufferView"]]
            im = np.asarray(Image.open(io.BytesIO(b8[bv.get("byteOffset", 0):bv.get("byteOffset", 0) + bv["byteLength"]])).convert("L"), np.float32)
            chk(f"{v}: floor albedo is dark everywhere (max {im.max():.0f}/255, mean {im.mean():.1f}); 7A veins reached 100+", im.max() < 70, f"max {im.max():.0f} p99.99 {np.percentile(im, 99.99):.0f}")
        except Exception as e:  # noqa: BLE001
            chk(f"{v}: floor albedo decode", False, repr(e))
        # emissive mask geometry-derived: every strip vertex lies within the strip half-width of a plane constraint of its chain
        sc = np.load(d / "seams_cand.npz"); sch = np.load(d / "strips_chains.npz")
        chosen, tri_chain = sch["chosen"], sch["tri_chain"]
        s_npz = np.load(d / "strips.npz")
        N = np.array(gj["joint_normals"])
        P = s_npz["pos"].astype(np.float64); I = s_npz["idx"].astype(np.int64)
        planes, bounds, kind = sc["planes"], sc["bounds"], sc["kind"]
        worst = 0.0; bad = 0; nchk = 0
        # per-vertex chain: strips.npz idx rows are in chosen order, tri_chain aligns with them
        vch = np.full(len(P), -1)
        for r in range(3):
            vch[I[:, r]] = tri_chain
        for ci in chosen:
            m = vch == ci
            if not m.any():
                continue
            q = P[m]
            k1, k2, _, _ = planes[ci]
            dev = np.abs(q @ N[k1] - bounds[ci][0])
            if kind[ci] == 0:
                dev = np.maximum(dev, np.abs(q @ N[k2] - bounds[ci][1]))
                lim = 0.075  # half-width 2.6 cm, bevel and lift
            else:
                lim = 0.025 + 0.012  # sheet: half-width 2 cm plus the slant of an edge
            worst = max(worst, float(dev.max())); bad += int((dev > lim).sum()); nchk += len(dev)
        chk(f"{v}: emissive strips are on the fracture planes of their chain (geometry-derived mask)", bad == 0, f"{nchk} vertices, worst distance to chain plane(s) {worst * 100:.1f} cm, {bad} beyond limit")
        # the strip mesh in the glb is the selected set
        gs = s8["meshes"]["GlowStrips"]
        chk(f"{v}: glb strip mesh equals the selected chains", gs["tris"] == len(I) and gs["verts"] == len(P), f"glb {gs['tris']} tris / {gs['verts']} verts, npz {len(I)} / {len(P)}")
        # straightness: share of seam length in straight runs (segments) of 20 cm or more
        cl, off = sc["cl_pts"], sc["cl_off"]
        L_all = L_long = 0.0
        for ci in chosen:
            pts = cl[off[ci]:off[ci + 1]]
            seg = np.linalg.norm(np.diff(pts, axis=0), axis=1)
            L_all += seg.sum(); L_long += seg[seg >= 0.2].sum()
        table[f"8{v}"]["seam_straight_share_ge20cm"] = float(L_long / max(L_all, 1e-9))
        table[f"8{v}"]["seam_segments_per_m"] = float(sum(max(0, off[ci + 1] - off[ci] - 1) for ci in chosen) / max(L_all, 1e-9))
        em8 = json.loads((d / "emit8.json").read_text())
        table[f"8{v}"]["emit"] = em8; table["7A"]["emit"] = em8["emit7"]
        chk(f"{v}: emitted light (strip area x mean emissive) within 15% of 7A", abs(em8["emit"] / em8["emit7"] - 1) < 0.15,
            f"{em8['emit']:.3f} vs 7A {em8['emit7']:.3f} (area {st['area_m2']:.2f} m2 vs 7A {area7:.2f} m2, gain {em8['gain']:.2f})")
    res["table"] = table
    Path(out_dir).mkdir(parents=True, exist_ok=True)
    (Path(out_dir) / "checks8.json").write_text(json.dumps(res, indent=1, default=str))
    log("CHECK", "PASS" if res["pass"] else "FAIL")
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["geometry", "bake", "glb", "flat", "check", "sweep", "glbstat"])
    ap.add_argument("--variant", default="A")
    ap.add_argument("--src", default="in")
    ap.add_argument("--out", default="out8")
    ap.add_argument("--sets", default="")
    ap.add_argument("--tex5b", default="/w/tex5b")
    ap.add_argument("--dest", default="out/glb8")
    ap.add_argument("--area-target", type=float, default=0.0)
    ap.add_argument("--glb", default="")
    a = ap.parse_args()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    if a.stage == "geometry":
        geometry8(out, a.src, a.variant)
    elif a.stage == "bake":
        bake8(out, a.variant, a.tex5b, a.area_target)
    elif a.stage == "glb":
        glb8(out, a.variant, a.tex5b, a.dest)
    elif a.stage == "flat":
        flat_stage(a.src, out)
    elif a.stage == "sweep":
        sweep8(out, a.sets.split(";"))
    elif a.stage == "glbstat":
        s, _, _ = glb_stats(a.glb)
        s.pop("materials")
        (out / "glbstat.json").write_text(json.dumps(s, indent=1))
        log(json.dumps(s, indent=1))
    elif a.stage == "check":
        res = check(a.src, a.sets or a.dest, out)
        sys.exit(0 if res["pass"] else 1)


if __name__ == "__main__":
    main()
