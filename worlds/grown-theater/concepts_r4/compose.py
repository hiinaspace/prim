"""compose.py DIR OUT.jpg "Title": one phone-readable picture: seat view in a bright scene, the same seat in a dark scene, and a closer look."""
import io, sys
from PIL import Image, ImageDraw, ImageFont
d, out, title = sys.argv[1:4]; F = lambda s: ImageFont.load_default(s); gain = 1.5
L = lambda n: Image.open(f"{d}/{n}.png").convert("RGB")
im = Image.new("RGB", (1600, 1358), (8, 8, 9)); dr = ImageDraw.Draw(im)
im.paste(L("seat-day").resize((1600, 900), Image.LANCZOS), (0, 0))
im.paste(L("seat-night").resize((796, 448), Image.LANCZOS).point(lambda v: min(255, int(v * gain))), (0, 908)); im.paste(L("close-day").resize((796, 448), Image.LANCZOS), (804, 908))
def tag(x, y, t, s):
    b = dr.textbbox((x, y), t, font=F(s)); dr.rectangle((b[0] - 8, b[1] - 6, b[2] + 8, b[3] + 6), fill=(8, 8, 9)); dr.text((x, y), t, font=F(s), fill=(236, 232, 222))
tag(18, 16, title, 34); tag(18, 858, "from a seat, bright scene", 22); tag(18, 922, f"same seat, dark scene (picture brightened {gain}x)", 20); tag(822, 922, "closer, about 2.5 m", 20)
q = 88
while True:
    b = io.BytesIO(); im.save(b, "JPEG", quality=q, optimize=True)
    if b.tell() < 298000 or q < 50: break
    q -= 3
open(out, "wb").write(b.getvalue()); print(out, q, b.tell())
