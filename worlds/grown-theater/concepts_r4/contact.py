"""contact.py OUT.jpg A.png "label" ...: seat views in a 2-column sheet."""
import sys
from PIL import Image, ImageDraw, ImageFont
out, a = sys.argv[1], sys.argv[2:]; n = len(a) // 2; w, h = 796, 448
im = Image.new("RGB", (1600, (h + 8) * ((n + 1) // 2)), (8, 8, 9)); d = ImageDraw.Draw(im); f = ImageFont.load_default(24)
for i in range(n):
    x, y = (i % 2) * 804, (i // 2) * (h + 8); im.paste(Image.open(a[2 * i]).convert("RGB").resize((w, h), Image.LANCZOS), (x, y))
    b = d.textbbox((x + 14, y + 12), a[2 * i + 1], font=f); d.rectangle((b[0] - 7, b[1] - 6, b[2] + 7, b[3] + 6), fill=(8, 8, 9)); d.text((x + 14, y + 12), a[2 * i + 1], font=f, fill=(236, 232, 222))
for q in range(88, 40, -4):
    im.save(out, "JPEG", quality=q, optimize=True)
    import os
    if os.path.getsize(out) < 298000: break
print(out, q)
