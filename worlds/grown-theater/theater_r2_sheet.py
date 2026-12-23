#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow"]
# ///
"""Compose labelled review sheets from full-theater `view-swatches.sh --stills` PNG outputs."""
import argparse
from pathlib import Path
from PIL import Image, ImageDraw


def thumb(path: Path, w: int, h: int, label: str = "") -> Image.Image:
    im = Image.open(path).convert("RGB").resize((w, h), Image.Resampling.LANCZOS)
    if label:
        dr = ImageDraw.Draw(im)
        dr.rectangle([8, 8, 16 + len(label) * 6 + 6, 30], fill=(12, 14, 18))
        dr.text((13, 13), label, fill=(238, 240, 246))
    return im


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("stills_dir")
    ap.add_argument("out_dir")
    a = ap.parse_args()
    src = Path(a.stills_dir)
    dst = Path(a.out_dir)
    dst.mkdir(parents=True, exist_ok=True)

    # 2x3 Full-Theater overview sheet
    tw, th = 640, 360
    views = [
        ("theater_film_screen.png", "1. Spawn -> Screen + Dark Granite Clearcoat Floor"),
        ("theater_film_graze_left.png", "2. Left Amphitheater Wall Graze (2 m, Film Light)"),
        ("theater_film_back_vault.png", "3. Back Wall & Vault Overhang (Film Light)"),
        ("theater_film_closeup_wall.png", "4. Rock Close-Up (0.55 m, Film Light)"),
        ("theater_raking_closeup.png", "5. Rock Close-Up (0.55 m, Raking Grazing Probe)"),
        ("theater_film_floor_reflect.png", "6. Floor Reflection (Eye Height, 45 deg Down)"),
    ]
    sheet = Image.new("RGB", (tw * 3, th * 2), (14, 15, 19))
    for i, (fn, title) in enumerate(views):
        p = src / fn
        if p.exists():
            sheet.paste(thumb(p, tw, th, title), ((i % 3) * tw, (i // 3) * th))
            Image.open(p).convert("RGB").save(dst / (Path(fn).stem + ".webp"), "WEBP", quality=92)
    sheet.save(dst / "0-sheet-theater-r2.jpg", "JPEG", quality=92, subsampling=0, optimize=True)

    # 2x2 Ablation sheet on 0.55 m wall close-up
    abl = Image.new("RGB", (tw * 2, th * 2), (14, 15, 19))
    modes = [
        ("theater_ablation_mode2.png", "A. Raw Low-Poly Rock Mesh (~115k full room, Clay)"),
        ("theater_ablation_mode1.png", "B. + 2048px Object-Space SDF Normal + Volumetric AO + Curvature"),
        ("theater_ablation_mode0.png", "C. + World-Space 3D Voronoi Micro-Cleavage Shader (Full Hybrid)"),
        ("theater_ablation_mode3.png", "D. Baked Volumetric SDF AO (Red) + 3D Curvature (Blue)"),
    ]
    for i, (fn, title) in enumerate(modes):
        p = src / fn
        if p.exists():
            abl.paste(thumb(p, tw, th, title), ((i % 2) * tw, (i // 2) * th))
    abl.save(dst / "1-sheet-ablation.jpg", "JPEG", quality=92, subsampling=0, optimize=True)
    print(f"Saved full-theater review sheets in {dst}")


if __name__ == "__main__":
    main()
