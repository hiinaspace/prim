#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow"]
# ///
"""Converts the render PNGs to size-capped webp and builds contact sheets.
  sheet.py RENDER_DIR OUT_DIR  [--sheet 0-sheet.jpg]
Per variant: PREFIX-{front,corner,up,side}.png -> OUT_DIR/PREFIX-*.webp (<= 1600 px wide, <= ~300 KB), OUT_DIR/PREFIX-sheet.jpg (2x2).
Overall sheet: one row per variant (front, corner, up, side)."""
import sys, io
from pathlib import Path
from PIL import Image, ImageDraw

src, dst = Path(sys.argv[1]), Path(sys.argv[2])
dst.mkdir(parents=True, exist_ok=True)
views = ["front", "corner", "up", "side"]
names = sorted({p.name.rsplit("-", 1)[0] for p in src.glob("*-front.png")})
tiles = {}
for n in names:
    for v in views:
        f = src / f"{n}-{v}.png"
        if not f.exists():
            continue
        im = Image.open(f).convert("RGB")
        if im.width > 1600:
            im = im.resize((1600, round(im.height * 1600 / im.width)), Image.LANCZOS)
        tiles[(n, v)] = im
        q = 88
        while True:
            b = io.BytesIO(); im.save(b, "WEBP", quality=q, method=6)
            if b.tell() <= 300_000 or q <= 40:
                break
            q -= 6
        (dst / f"{n}-{v}.webp").write_bytes(b.getvalue())
    ims = [tiles[(n, v)] for v in views if (n, v) in tiles]
    if len(ims) == 4:
        w, h = ims[0].size
        sh = Image.new("RGB", (w * 2, h * 2))
        for i, im in enumerate(ims):
            sh.paste(im.resize((w, h)), ((i % 2) * w, (i // 2) * h))
        sh.save(dst / f"{n}-sheet.jpg", quality=82)
# overall: rows = variants, columns = views, 480 px tiles
tw = 560
rows = []
for n in names:
    ims = [tiles[(n, v)] for v in views if (n, v) in tiles]
    if not ims:
        continue
    th = round(ims[0].height * tw / ims[0].width)
    row = Image.new("RGB", (tw * len(ims), th))
    for i, im in enumerate(ims):
        row.paste(im.resize((tw, th)), (i * tw, 0))
    ImageDraw.Draw(row).text((8, 6), n, fill=(255, 220, 80))
    rows.append(row)
if rows:
    big = Image.new("RGB", (rows[0].width, sum(r.height for r in rows)))
    y = 0
    for r in rows:
        big.paste(r, (0, y)); y += r.height
    big.save(dst / (sys.argv[4] if len(sys.argv) > 4 and sys.argv[3] == "--sheet" else "0-sheet.jpg"), quality=80)
