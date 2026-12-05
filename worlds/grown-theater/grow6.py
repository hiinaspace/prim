#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Grown theater, iteration 6. Same rock geometry, macro atlas, ribs and glow-strip method as 5b, with:
  - rock detail tiles of type P (grain2 research): self-affine fracture surface (fBm, H = 0.8) plus cleavage-facet planes per cell with mixed
    sizes, elongated cells along the strike, three discrete orientations clustered in space, lightly chipped borders; one tile for steep
    faces and one for bedding faces. Variant B keeps the iteration 5 granite tiles.
  - quieter floor veins; glow strips clipped to the facet they lie on.

  uv run grow6.py --stage bake --out OUT   # needs OUT/geo.npz, OUT/field.npz and OUT/tex5b/ (rock + rib textures from 5b)
  uv run grow6.py --stage glb --out OUT
"""
import argparse, json, sys, time
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import grow4 as g4
import grow5b as b5
import grain2 as gr
import detail4 as d4

log = g4.log
N, TILE_M = gr.N, gr.TILE_M


def tile_P6(seed, angles_deg, strike_deg=0.0, elong=3.2):
    """P tile with a wider size spread: very fine, fine, coarse lath and elongated populations picked per coarse cell."""
    n = N
    m = lambda cm: cm / 100.0 / TILE_M
    dirs = np.array([[np.cos(np.radians(a)), np.sin(np.radians(a))] for a in angles_deg])
    rng = np.random.default_rng(seed + 2)
    pops = [(1.0, 0.7, 1.4, (2, 6)), (1.5, 0.9, 1.6, (2, 6)), (5.0, 2.6, 2.0, (3, 7)), (7.5, 2.0, elong, (3, 8))]  # (long cm, short cm, aspect, tilt deg)
    mix = np.array([0.22, 0.28, 0.25, 0.25])
    sel_cell, _, _, sel_pts, _ = gr.pvoronoi(n, int(1 / (m(9.0) * m(6.0))), 1.0, 0, seed + 9, jitter=0.9)
    cat_c = rng.choice(4, len(sel_pts), p=mix)
    cat = cat_c[sel_cell]
    sx = np.zeros((n, n)); sy = np.zeros((n, n)); d1 = np.zeros((n, n)); d2 = np.zeros((n, n)); tone = np.zeros((n, n)); fine = np.zeros((n, n), bool)
    for k, (lg, sh, asp, (t0, t1)) in enumerate(pops):
        cell, a1, a2, pts, _ = gr.pvoronoi(n, int(1 / (m(lg) * m(sh))), asp, strike_deg, seed + 20 + k)
        lab = gr.clustered_labels(len(pts), pts, seed + 30 + k)
        tilt = np.tan(np.radians(rng.uniform(t0, t1, len(pts))))[:, None] * dirs[lab]
        twin = (rng.random(len(pts)) < 0.35) if k >= 2 else np.zeros(len(pts), bool)
        tilt = np.where(twin[:, None], -tilt, tilt)
        base = rng.uniform(0.84, 1.0, len(pts)) if k >= 2 else rng.uniform(0.62, 0.9, len(pts))
        if k < 2:
            base = np.where(rng.random(len(pts)) < 0.12, 0.38, base)  # mafic specks in the fine groundmass
        mk = cat == k
        sx = np.where(mk, tilt[cell, 0], sx); sy = np.where(mk, tilt[cell, 1], sy)
        d1 = np.where(mk, a1, d1); d2 = np.where(mk, a2, d2); tone = np.where(mk, base[cell], tone)
    h = gr.fbm(n, 0.8, seed + 5, aniso=2.5, kmin=3)
    fx, fy = gr.slopes_from_height(h, 1.0)
    rms = np.sqrt((fx ** 2 + fy ** 2).mean())
    fx, fy = fx / rms * 0.11, fy / rms * 0.11
    e = (d2 - d1) / 2
    chip = np.exp(-(e / m(0.12)) ** 2)
    cx_, cy_ = np.gradient(-e)
    cn = np.hypot(cx_, cy_) + 1e-9
    sx = sx + 0.25 * chip * cx_ / cn + fx; sy = sy + 0.25 * chip * (-cy_) / cn + fy
    tone = tone * (1 - 0.2 * chip) * (1 + 0.06 * gr.fbm(n, 0.8, seed + 6, kmin=8))
    alb = np.stack([tone, tone * 0.98, tone * 0.95], 2).clip(0.25, 1.0)
    nrm = d4.pack(d4.to_normal(sx, sy))
    return dict(normal=nrm, albedo=(alb * 255 + 0.5).astype(np.uint8), max_tilt_deg=float(np.degrees(np.arctan(np.hypot(sx, sy).max()))),
                slope_rms=float(np.sqrt((sx ** 2 + sy ** 2).mean())))


seed = 41  # module-level so tile_P6 can use it; per-tile offsets are added by the callers


def bake(out):
    from PIL import Image
    t0 = time.time()
    global seed
    (out / "tex").mkdir(exist_ok=True)
    meta = {}
    for nm, sd, ang, strike in (("steep08", 41, (0.0, 60.0, 120.0), 0.0), ("bed08", 77, (20.0, 80.0, 140.0), 30.0)):
        seed = sd
        t = tile_P6(sd, ang, strike)
        Image.fromarray(t["normal"]).save(out / "tex" / f"detailP_{nm}_normal.png", compress_level=3)
        Image.fromarray(t["albedo"]).save(out / "tex" / f"detailP_{nm}_albedo.png", compress_level=3)
        meta[nm] = {k: v for k, v in t.items() if k not in ("normal", "albedo")}
        # offline preview: the tile lit from a grazing angle, 1:1.43 zoom, for the one look at the preview
        s = d4.shade(t["normal"], (0.92, 0.10, 0.34))
        lit = (np.clip((0.06 + 0.94 * s)[..., None] * t["albedo"] / 255.0 * 1.5, 0, 1) ** (1 / 2.2) * 255).astype(np.uint8)
        (out / "prev").mkdir(exist_ok=True)
        Image.fromarray(np.vstack([np.hstack([lit[:512, :512], lit[512:, 512:]]), np.hstack([np.asarray(Image.fromarray(lit).resize((512, 512))), np.asarray(Image.fromarray(t["normal"]).resize((512, 512)))])])).save(out / "prev" / f"tileP_{nm}.png")
    ch = b5.load_ch(out)
    fl = b5.bake_floor5b(ch, log, lum=(44, 70), rough_v=0.20, offshoot=0.30, warm_rgb=(1.0, 0.98, 0.94))
    for nm in ("albedo", "orm"):
        Image.fromarray(fl[nm]).save(out / "tex" / f"floor_{nm}.png", compress_level=1)
    meta.update(floor_strike=fl["strike"], floor_vein_frac=fl["vein_frac"], floor_vein_segments=fl["vein_segments"])
    Image.fromarray(fl["albedo"][1000:1900, 1400:2600]).resize((600, 450), Image.BOX).save(out / "prev" / "floor_crop_half.png")
    z = np.load(out / "geo.npz")
    rock = {k[5:]: z[k] for k in z.files if k.startswith("rock_")}
    strips, st = b5.glow_strips(ch, rock, b5.make_fb(), log, clip=True)
    np.savez_compressed(out / "strips.npz", **strips)
    sv, stv = b5.glow_strips(ch, rock, b5.make_fb(), log, step=8, minrun=0.3, clip=True)
    np.savez_compressed(out / "strips_view.npz", **sv)
    meta["strips"] = st; meta["strips_viewer"] = stv
    (out / "tex" / "bake6.json").write_text(json.dumps(meta, indent=1, default=str))
    log(f"bake6 done ({time.time() - t0:.0f}s) {meta}")


def glb_stage(out):
    from PIL import Image
    Image.MAX_IMAGE_PIXELS = None
    z = np.load(out / "geo.npz")
    geo = {n: {k[len(n) + 1:]: z[k] for k in z.files if k.startswith(n + "_")} for n in ("rock", "floor", "tube", "blob")}
    t5 = out / "tex5b"  # rock / rib / iteration-5 detail textures from the 5b bake
    names5 = ["rock_albedo", "rock_orm", "rib_albedo", "rib_normal", "rib_orm", "rib_emissive", "strip_em", "strip_alpha",
              "detail_steep08_normal", "detail_steep08_albedo", "detail_bed08_normal", "detail_bed08_albedo", "detail_floor_normal", "detail_floor_albedo"]
    tex = {n: np.asarray(Image.open(t5 / (n + ".png"))) for n in names5}
    for n in ("floor_albedo", "floor_orm"):
        tex[n] = np.asarray(Image.open(out / "tex" / (n + ".png")))
    tex["floor_strike"] = json.loads((out / "tex" / "bake6.json").read_text())["floor_strike"]
    s = np.load(out / "strips.npz"); strips = {k: s[k] for k in s.files}
    sv = np.load(out / "strips_view.npz"); strips_view = {k: sv[k] for k in sv.files}
    full, view = out / "glb6-full", out / "glb6"
    full.mkdir(exist_ok=True); view.mkdir(exist_ok=True)
    res = {}
    for var in ("A", "B"):
        tx_ = dict(tex)
        if var == "A":
            for nm in ("steep08", "bed08"):
                tx_[f"detail_{nm}_normal"] = np.asarray(Image.open(out / "tex" / f"detailP_{nm}_normal.png"))
                tx_[f"detail_{nm}_albedo"] = np.asarray(Image.open(out / "tex" / f"detailP_{nm}_albedo.png"))
        res[var + "-full"] = b5.make_glb5b(full / f"{var}-theater6.glb", geo, tx_, strips, viewer=False)
        res[var + "-viewer"] = b5.make_glb5b(view / f"{var}-theater6-viewer.glb", geo, tx_, strips_view, viewer=True)
        log(var, res[var + "-full"]["bytes"], res[var + "-viewer"]["bytes"])
    (out / "glb6.json").write_text(json.dumps(res, indent=1))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--stage", required=True, choices=["bake", "glb"])
    ap.add_argument("--out", default="out6")
    a = ap.parse_args()
    {"bake": bake, "glb": glb_stage}[a.stage](Path(a.out))


if __name__ == "__main__":
    main()
