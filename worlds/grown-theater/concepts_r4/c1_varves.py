"""c1 varves: the film settles into the rock. A 1-D record (one lamination per minute of film; colour = that minute's mean colour pulled toward
mineral pigments, thickness = how much moved in it) is looked up by the shell's bedding coordinate, so the record runs through every wall as strata."""
import colorsys
import numpy as np
from common import bed_coord, smoothstep, screen_keepout, surface, to_image

S0, PACK = 1.05, 2.3   # where the newest package of beds starts (m, bedding coordinate) and how thick the whole record is
N = 4096


def film(rng, minutes=118):
    """A stand-in for a film's colour script: acts, scenes, shots. Returns per-minute rgb and motion."""
    rgb, mot = [], []
    while len(rgb) < minutes:
        n = int(rng.integers(3, 11))
        h, s, v, m = rng.random(), rng.uniform(0.15, 0.75), rng.uniform(0.12, 0.9), rng.uniform(0.1, 1.0)
        for _ in range(n):
            rgb.append(colorsys.hsv_to_rgb((h + rng.normal(0, 0.03)) % 1, np.clip(s + rng.normal(0, 0.1), 0, 1), np.clip(v + rng.normal(0, 0.15), 0.05, 1)))
            mot.append(np.clip(m + rng.normal(0, 0.25), 0.02, 1.4))
    return np.array(rgb[:minutes], np.float32), np.array(mot[:minutes], np.float32)


def record(seed=5, films=3):
    rng = np.random.default_rng(seed)
    pig = np.array([[0.62, 0.30, 0.16], [0.70, 0.52, 0.28], [0.30, 0.42, 0.44], [0.20, 0.26, 0.38], [0.52, 0.50, 0.46], [0.36, 0.20, 0.24], [0.34, 0.42, 0.28]], np.float32)
    cols, th, age = [], [], []
    for f in range(films):
        c, m = film(rng)
        lum = c @ np.array([0.21, 0.72, 0.07])
        w = np.exp(-8 * ((c[:, None] / (c.sum(1)[:, None, None] + 1e-3) - pig[None] / pig.sum(1)[None, :, None]) ** 2).sum(-1) * 6)
        p = (w[..., None] * pig[None]).sum(1) / w.sum(1)[:, None]
        cols.append(p * (0.35 + 1.25 * lum[:, None]))
        th.append(0.25 + m ** 1.6)
        age.append(np.full(len(c), films - 1 - f))
        cols.append(np.array([[0.16, 0.16, 0.17]] * 1)); th.append([5.0]); age.append([9])   # the dark between films: a bare bed
    c, t, a = np.concatenate(cols), np.concatenate(th), np.concatenate(age)
    e = np.concatenate([[0], np.cumsum(t)]) / t.sum()
    u = (np.arange(N) + 0.5) / N
    i = np.clip(np.searchsorted(e, u, side="right") - 1, 0, len(t) - 1)
    glow = np.where(a == 0, 1.0, np.where(a == 1, 0.35, np.where(a == 2, 0.12, 0)))[i] * (rng.random(len(t)) ** 2.2)[i]
    edge = np.minimum(u - e[i], e[i + 1] - u) * PACK
    hard = (rng.random(len(t)))[i] * smoothstep(0, 0.003, edge)
    rgb = np.clip(c[i], 0, 1)
    return np.concatenate([rgb, glow[:, None]], 1), np.stack([hard, edge / 0.02, 0 * hard], 1)


def build(g, args):
    s = surface(g, 2048, args.cache)
    rec, rel = record()
    P = s["P"]
    keep = screen_keepout(P) * smoothstep(0.02, 0.2, P[:, 1])
    a = np.clip(keep, 0, 1)
    t_mask = g.texture(to_image(s, [(a * 255).astype(np.uint8), (s["ao"] * 255).astype(np.uint8), np.zeros(len(P), np.uint8)]))
    t_rec = g.texture(np.repeat((np.clip(np.sqrt(rec[None]), 0, 1) * 255).astype(np.uint8), 4, 0))
    t_rel = g.texture(np.repeat((np.clip(rel[None], 0, 1) * 255).astype(np.uint8), 4, 0))
    sc = bed_coord(g.pos)
    g.set_rock_uv2(np.stack([(sc - S0) / PACK, sc], 1))
    print("bed coord range", sc.min(), sc.max(), np.percentile(sc, [5, 25, 50, 75, 95]))
    return dict(use_lichen=False, c_mask={"tex": t_mask}, c_rec={"tex": t_rec}, c_rel={"tex": t_rel}, c_glow=0.055)
