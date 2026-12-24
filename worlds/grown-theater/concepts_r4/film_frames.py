"""Two plain film frames for the stills, drawn from noise and gradients: an overcast coast in daylight (near-neutral light) and a night interior (dim)."""
import sys
import numpy as np
from PIL import Image
from scipy import ndimage

W, H = 1280, 720
rng = np.random.default_rng(4)
def fbm(sig, seed, sx=1.0):
    r = np.random.default_rng(seed); o = 0
    for k in range(5): o = o + ndimage.gaussian_filter(r.normal(size=(H, W)), (sig / 2 ** k, sx * sig / 2 ** k), mode="wrap") * (sig / 2 ** k) * sx ** 0.5 * 0.6 ** k
    return o / o.std()
y, x = np.mgrid[0:H, 0:W].astype(float); x /= W; y /= H
c = lambda *v: np.array(v, float)
mix = lambda a, b, t: a + (b - a) * np.clip(t, 0, 1)[..., None]
# day
sky = mix(c(.55, .66, .80)[None, None], c(.98, .90, .78)[None, None], (y / 0.52) ** 1.5); sky = mix(sky, c(.97, .95, .92), np.clip(fbm(60, 1, 3) * 0.30 + 0.25, 0, 0.8))
sun = np.exp(-(((x - .66) * W / H) ** 2 + (y - .40) ** 2) / 0.012); sky = sky + sun[..., None] * c(.5, .42, .28)
sea = mix(c(.62, .60, .56), c(.20, .29, .33), (y - .52) / .3); sea = sea * (1 + 0.16 * fbm(5, 2, 8) * np.clip((y - .5) * 4, .2, 1))[..., None]
sea += (np.exp(-((x - .66) / (.03 + .25 * np.clip(y - .52, 0, 1))) ** 2) * np.clip(fbm(4, 3, 6) * .5 + .4, 0, 1))[..., None] * c(.55, .46, .32)
im = np.where((y < .52)[..., None], sky, sea)
for (base, amp, seed, col, side) in ((.47, .05, 5, c(.42, .45, .48), .30), (.60, .09, 6, c(.17, .19, .17), .22)):
    ridge = base - amp * ndimage.gaussian_filter1d(np.random.default_rng(seed).normal(size=W), 40) * 9 - .20 * np.clip(side * 1.7 - x[0], 0, 1)
    m = (y > ridge[None]) & (y < base + .02 + .5 * np.clip(side - x, 0, 1)); im[m] = (col * (1 + .15 * fbm(9, seed + 9)[..., None]))[m]
im = ndimage.gaussian_filter(im, (.8, .8, 0)); Image.fromarray((np.clip(im, 0, 1) * 255).astype(np.uint8)).save(sys.argv[1] + "/film-day.png")
# night
im = np.zeros((H, W, 3)) + c(.030, .036, .052); im += np.exp(-(((x - .24) * W / H) ** 2 + (y - .38) ** 2) / .05)[..., None] * c(.62, .36, .15)
w = (x > .60) & (x < .82) & (y > .15) & (y < .62); im[w] = (c(.07, .11, .18) * (1 + .3 * fbm(30, 8)[..., None]))[w]; im[w & ((np.abs(x - .71) < .004) | (np.abs(y - .38) < .006))] = .01
for px, s in ((.40, 1.0), (.50, .92)):
    im[((x - px) * W / H / (.085 * s)) ** 2 + ((y - .46) / (.075 * s)) ** 2 < 1] *= .12; im[(np.abs(x - px) * W / H < .15 * s) & (((x - px) * W / H / (.15 * s)) ** 2 + ((y - .80) / (.25 * s)) ** 2 < 1)] *= .12
im[y > .85] *= .35
im = ndimage.gaussian_filter(im * 1.7, (2, 2, 0)); Image.fromarray((np.clip(im, 0, 1) * 255).astype(np.uint8)).save(sys.argv[1] + "/film-night.png")
