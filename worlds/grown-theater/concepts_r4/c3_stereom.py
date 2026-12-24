"""c3 stereom: some beds were never solid. Where such a bed breaks the surface you look into a graded spongy lattice (a spinodal field: the way bone and
sea-urchin skeleton look inside), solid at the rim and opening inward. The shader ray-marches it in world space below the rock surface, so it has true parallax."""
import numpy as np
from common import bed_coord, plane_noise, screen_keepout, smoothstep, surface, to_image


def build(g, args):
    s = surface(g, 2048, args.cache)
    P, N, ao = s["P"], s["N"], s["ao"]
    b = bed_coord(P)
    rng = np.random.default_rng(12)
    m = np.full(len(P), -1.0, np.float32)
    n1, n2 = plane_noise(91, 9, 0.18, 0.5)(P), plane_noise(92, 10, 1.6, 4.5)(P)
    c = -4.0
    while c < 9.0:               # one porous bed every 0.8 to 1.7 m of section, 0.22 to 0.5 m thick
        c += rng.uniform(0.8, 1.7)
        half = rng.uniform(0.16, 0.36)
        m = np.maximum(m, 1.0 - np.abs(b - c + 0.03 * n2) / half)
    along = smoothstep(-0.35, 0.5, n1)           # the bed is porous only for part of its run
    m = m * 0.8 - (1 - along) * 1.3 + 0.07 * n2 - 0.5 * smoothstep(0.25, 0.0, ao)
    m = np.where(screen_keepout(P) > 0.6, m, -1) - 0.8 * (P[:, 1] < 0.12)
    print("stereom cover pct", 100 * float((m > 0).mean()))
    t = g.texture(to_image(s, [np.clip((m * 0.5 + 0.5) * 255, 0, 255).astype(np.uint8), (ao * 255).astype(np.uint8), np.zeros(len(P), np.uint8)]))
    return dict(use_lichen=False, c_pore={"tex": t}, c_glow=0.035, c_cell=0.115)
