#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow"]
# ///
"""Review images from tools/grown-stills.py output: size-capped webp per view and a labelled contact sheet.

  sheet2.py STILLS_DIR OUT_DIR [variant ...]      STILLS_DIR/<variant>/<n>-<view>.png  ->  OUT_DIR/<variant>-<n>-<view>.webp (<=1600 px, <=300 KB), OUT_DIR/0-sheet.jpg
"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

VIEWS = [("1-screen", "from spawn, to screen"), ("2-up", "from spawn, straight up"), ("3-side", "from spawn, side wall"),
         ("4-back", "from spawn, back"), ("5-corner", "back-corner overview"), ("6-section", "side section (cutaway)")]
src, out = Path(sys.argv[1]), Path(sys.argv[2])
names = sys.argv[3:] or sorted(p.name for p in src.iterdir() if p.is_dir())
out.mkdir(parents=True, exist_ok=True)
TW, TH, HDR, LAB = 440, 248, 26, 150
sheet = Image.new("RGB", (LAB + TW * len(VIEWS), HDR + TH * len(names)), (24, 24, 26))
d = ImageDraw.Draw(sheet)
try:
    font = ImageFont.truetype("DejaVuSans.ttf", 15)
except OSError:
    font = ImageFont.load_default()
for j, (v, t) in enumerate(VIEWS):
    d.text((LAB + j * TW + 6, 5), t, fill=(230, 230, 230), font=font)
for i, n in enumerate(names):
    d.text((6, HDR + i * TH + 8), n, fill=(255, 220, 90), font=font)
    for j, (v, _) in enumerate(VIEWS):
        f = src / n / f"{v}.png"
        if not f.exists():
            continue
        im = Image.open(f).convert("RGB")
        if max(im.size) > 1600:
            im.thumbnail((1600, 1600))
        for q in (80, 70, 60, 50, 40):
            p = out / f"{n}-{v}.webp"
            im.save(p, "WEBP", quality=q, method=6)
            if p.stat().st_size <= 300_000:
                break
        t = im.resize((TW, TH), Image.LANCZOS)
        sheet.paste(t, (LAB + j * TW, HDR + i * TH))
sheet.save(out / "0-sheet.jpg", quality=88)
print("wrote", out / "0-sheet.jpg", [(p.name, p.stat().st_size // 1000) for p in sorted(out.glob("*.webp"))][:3], "...")
