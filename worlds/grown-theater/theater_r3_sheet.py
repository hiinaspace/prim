#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow"]
# ///
"""Compose Round 3 full-cave + biodigital ornament comparison sheets."""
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

    # 3x4 Ornament Audition Matrix (Pure Cave Rock | Girih Ribs + SDF Filigree | Muqarnas CA Baffles)
    rows = [
        ("none", "0. Pure Continuous Fractured Cave Rock (No Ornament)"),
        ("girih_filigree", "1. Girih Vault Ribs + Alpha-to-Coverage SDF Filigree + Baked Bounce"),
        ("muqarnas_ca", "2. Recursive Muqarnas / CA Acoustic Baffles + Baked Bounce"),
    ]
    cols = [
        ("screen", "Spawn -> Screen + Granite Clearcoat"),
        ("graze_left", "Left Cave Wall Graze (2 m)"),
        ("closeup_wall", "Rock Close-Up (0.55 m)"),
        ("back_vault", "Back Wall & Vault Overhang"),
    ]
    tw, th, hdr_h = 520, 292, 32
    sheet = Image.new("RGB", (tw * len(cols), hdr_h + th * len(rows)), (14, 15, 19))
    dr = ImageDraw.Draw(sheet)
    for ci, (_, ctitle) in enumerate(cols):
        dr.text((ci * tw + 14, 9), ctitle, fill=(224, 228, 236))
    for ri, (rkey, rtitle) in enumerate(rows):
        for ci, (ckey, _) in enumerate(cols):
            p = src / f"orn_{rkey}_{ckey}.png"
            if p.exists():
                lbl = rtitle if ci == 0 else ""
                sheet.paste(thumb(p, tw, th, lbl), (ci * tw, hdr_h + ri * th))
                Image.open(p).convert("RGB").save(dst / f"orn_{rkey}_{ckey}.webp", "WEBP", quality=92)
    sheet.save(dst / "0-sheet-theater-r3.jpg", "JPEG", quality=92, subsampling=0, optimize=True)

    # 2x2 Lighting & Close-Up Diagnostics (Simplex Screen | Cool Film Back | Raking Close-Up | Ablation AO+Curvature)
    aw, ah = 640, 360
    diag = Image.new("RGB", (aw * 2, ah * 2), (14, 15, 19))
    panels = [
        ("orn_girih_filigree_simplex_screen.png", "A. Animated Simplex-Noise Video Proxy Screen Lighting"),
        ("orn_girih_filigree_cool_back.png", "B. Cool Film Scene + Girih SDF Filigree & Baked Bounce"),
        ("theater_raking_closeup.png", "C. 0.55 m Raking Probe (Self-Affine Fracture Micro-Detail)"),
        ("theater_ablation_mode3.png", "D. Baked Volumetric SDF AO (Red) + 3D Curvature (Blue)"),
    ]
    for i, (fn, title) in enumerate(panels):
        p = src / fn
        if p.exists():
            diag.paste(thumb(p, aw, ah, title), ((i % 2) * aw, (i // 2) * ah))
            Image.open(p).convert("RGB").save(dst / (Path(fn).stem + ".webp"), "WEBP", quality=92)
    diag.save(dst / "1-sheet-diagnostics.jpg", "JPEG", quality=92, subsampling=0, optimize=True)
    print(f"Saved Round 3 sheets in {dst}")


if __name__ == "__main__":
    main()
