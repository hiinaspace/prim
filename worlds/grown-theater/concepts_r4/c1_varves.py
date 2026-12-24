"""c1 varves: the film settles into the rock. A 1-D record (film > scene > one lamina per half minute; colour = that moment's mean colour pulled toward
mineral pigments, thickness = how much moved) is looked up by the shell's bedding coordinate, so it runs through every wall as strata, with a small
throw at every joint block like real faulted beds. The top lamina is the minute now playing."""
import colorsys
import numpy as np
from common import bed_coord, plane_noise, smoothstep, screen_keepout, surface, to_image

S0, PACK, N = 0.95, 2.5, 4096   # start of the record (m, bedding coordinate), its thickness, texels
PIG = np.array([[0.40, 0.19, 0.11], [0.46, 0.36, 0.22], [0.17, 0.24, 0.25], [0.105, 0.13, 0.18], [0.40, 0.39, 0.36], [0.20, 0.13, 0.14], [0.19, 0.22, 0.16]], np.float32)
ROCK = np.array([0.150, 0.155, 0.160], np.float32)


def film(rng, scenes):
    """A stand-in colour script: per lamina colour (already pigment), thickness."""
    c, t = [], []
    for _ in range(scenes):
        n = int(rng.integers(3, 14)); strength = rng.beta(1.0, 1.7)          # most scenes are quiet, a few are strongly coloured
        base = PIG[rng.integers(0, len(PIG))] * (1 - 0.25) + PIG[rng.integers(0, len(PIG))] * 0.25
        base = ROCK * (1 - strength) + base * strength
        size = np.exp(rng.normal(0, 0.75))
        for _k in range(n):
            c.append(base * np.exp(rng.normal(0, 0.10)) + rng.normal(0, 0.006, 3)); t.append(size * np.exp(rng.normal(0, 0.45)))
    return np.clip(c, 0.02, 1), np.array(t)


def record(seed=11):
    rng = np.random.default_rng(seed); cols, th, age = [], [], []
    for f in range(3):
        c, t = film(rng, 15); cols.append(c); th.append(t / t.sum() * [0.55, 0.75, 0.85][f]); age.append(np.full(len(c), 2 - f))
        if f < 2:
            cols.append(ROCK[None] * [[0.8], [1.15]][f]); th.append([[0.20], [0.15]][f]); age.append([9])      # no film: a bare bed
    cols[-1][-6:] = cols[-1][-6:] * 0.3 + np.array([0.20, 0.19, 0.17]) * 0.7      # the scene now playing: still wet and pale
    c, t, a = np.concatenate(cols), np.concatenate(th), np.concatenate(age)
    e = np.concatenate([[0], np.cumsum(t)]) / t.sum(); u = (np.arange(N) + 0.5) / N
    i = np.clip(np.searchsorted(e, u, side="right") - 1, 0, len(t) - 1); last = len(t) - 1
    top = np.exp(-(1 - u) * PACK / 0.035)                                                   # the living edge
    glow = np.select([a == 0, a == 1], [0.30, 0.07], 0.0)[i] * (rng.random(len(t)) ** 3)[i] + top
    return np.concatenate([np.clip(c[i], 0, 1), np.clip(glow, 0, 1)[:, None]], 1), rng.random(len(t))[i]


def build(g, args):
    from c6_scutes import facets
    s = surface(g, 2048, args.cache); P = s["P"]; rec, hard = record(); rng = np.random.default_rng(6)
    fade = smoothstep(-1.5, 0.1, plane_noise(83, 9, 0.12, 0.45)(P)) * (0.72 + 0.28 * smoothstep(-1, 1, plane_noise(84, 12, 1.0, 5.0)(P)))   # worn back in places
    a = np.clip(screen_keepout(P) * fade, 0, 1)
    t_mask = g.texture(to_image(s, [(a * 255).astype(np.uint8), (s["ao"] * 255).astype(np.uint8), np.zeros(len(P), np.uint8)]))
    row = np.concatenate([np.sqrt(rec[:, :3]), rec[:, 3:]], 1)
    t_rec = g.texture(np.repeat((np.clip(row[None], 0, 1) * 255).astype(np.uint8), 4, 0))
    t_rel = g.texture(np.repeat((np.repeat(hard[None, :, None], 3, 2) * 255).astype(np.uint8), 4, 0))
    sc = bed_coord(g.pos); thr = np.zeros(len(g.pos), np.float32)
    fc, _, _ = facets(g.pos, g.idx)
    for m in fc:
        thr[np.unique(g.idx[m])] = np.clip(rng.normal(0, 0.035), -0.09, 0.09)
    g.set_rock_uv2(np.stack([(sc + thr - S0) / PACK, sc], 1))
    return dict(use_lichen=False, c_mask={"tex": t_mask}, c_rec={"tex": t_rec}, c_rel={"tex": t_rel}, c_glow=0.085)
