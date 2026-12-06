#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow", "numpy"]
# ///
"""Compose labelled review sheets from `view-swatches.sh --stills` PNG outputs."""
import argparse
from pathlib import Path
from PIL import Image, ImageDraw

ARCHETYPES = [
    ("rhombohedral", "1. Rhombohedral (Oblique 60 deg)"),
    ("tabular", "2. Tabular (Bedding + s/10 Cross-Joints)"),
    ("polyhedral", "3. Polyhedral (Stochastic S^2 Shards)"),
    ("equidimensional", "4. Equidimensional (Cubic/Blocky)"),
    ("stratified", "5. Stratified (Rhombohedral -> Tabular)"),
]

COLS = [
    ("film_graze", "Cinema Graze (2.1 m, Film Light)"),
    ("film_closeup", "Close-Up (0.55 m, Film Light)"),
    ("raking_closeup", "Close-Up (0.55 m, Raking Probe)"),
    ("film_screen", "Seat -> Screen + Granite Clearcoat"),
]


def thumb(path: Path, w: int, h: int, label: str = "") -> Image.Image:
    im = Image.open(path).convert("RGB").resize((w, h), Image.Resampling.LANCZOS)
    if label:
        dr = ImageDraw.Draw(im)
        dr.rectangle([6, 6, 12 + len(label) * 6 + 6, 26], fill=(12, 14, 18))
        dr.text((11, 10), label, fill=(235, 238, 245))
    return im


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("stills_dir")
    ap.add_argument("out_dir")
    a = ap.parse_args()
    src = Path(a.stills_dir)
    dst = Path(a.out_dir)
    dst.mkdir(parents=True, exist_ok=True)

    # 1. Archetype grid sheet (5 rows x 4 cols)
    tw, th = 480, 270
    hdr_h = 32
    sheet = Image.new("RGB", (tw * len(COLS), hdr_h + th * len(ARCHETYPES)), (14, 15, 19))
    dr = ImageDraw.Draw(sheet)
    for ci, (_, ctitle) in enumerate(COLS):
        dr.text((ci * tw + 14, 9), ctitle, fill=(220, 225, 235))
    for ri, (arch, rtitle) in enumerate(ARCHETYPES):
        for ci, (ckey, _) in enumerate(COLS):
            p = src / f"{arch}_{ckey}.png"
            if p.exists():
                lbl = rtitle if ci == 0 else ""
                sheet.paste(thumb(p, tw, th, lbl), (ci * tw, hdr_h + ri * th))
    sheet.save(dst / "0-sheet-archetypes.jpg", "JPEG", quality=92, subsampling=0, optimize=True)

    # 2. 2x2 Pipeline Ablation sheet on Rhombohedral close-up (0.55m)
    aw, ah = 640, 360
    abl = Image.new("RGB", (aw * 2, ah * 2), (14, 15, 19))
    modes = [
        ("ablation_rhombohedral_mode2.png", "A. Raw Low-Poly Mesh (~14.5k tris, Smooth Vertex Normals Only)"),
        ("ablation_rhombohedral_mode1.png", "B. + High-to-Low Analytical SDF Bake (UV1 Normal + Volumetric AO + Curvature)"),
        ("ablation_rhombohedral_mode0.png", "C. + Procedural World-Space Micro-Cleavage & Hackle Shader (Full Hybrid)"),
        ("ablation_rhombohedral_mode3.png", "D. Baked Maps: Volumetric SDF AO (Red) + 3D Fracture Curvature (Blue)"),
    ]
    for idx, (fn, title) in enumerate(modes):
        p = src / fn
        if p.exists():
            abl.paste(thumb(p, aw, ah, title), ((idx % 2) * aw, (idx // 2) * ah))
    abl.save(dst / "1-sheet-ablation.jpg", "JPEG", quality=92, subsampling=0, optimize=True)

    # Copy key full-res 1280x720 singles as high-q webp for crisp zooming
    for arch, _ in ARCHETYPES:
        for ckey in ("film_graze", "film_closeup", "raking_closeup", "film_vault"):
            p = src / f"{arch}_{ckey}.png"
            if p.exists():
                Image.open(p).convert("RGB").save(dst / f"{arch}_{ckey}.webp", "WEBP", quality=90)
    print(f"Saved review sheets in {dst}")


if __name__ == "__main__":
    main()
