import sys, json, numpy as np
sys.path.insert(0, '.'); sys.path.insert(0, '../vines_r1')
import build_rock_r3 as b
from glbread import load_rock
res = {}
for v, path in (('a', sys.argv[1]), ('b', sys.argv[2])):
    r = load_rock(path)
    P, F = r['pos'], r['idx'].reshape(-1, 3)
    tri = P[F]; ar = 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
    rng = np.random.default_rng(1); k = rng.choice(len(F), 200000, p=ar / ar.sum())
    u, w = rng.random((2, 200000)); m = u + w > 1; u[m], w[m] = 1 - u[m], 1 - w[m]
    S = tri[k, 0] + u[:, None] * (tri[k, 1] - tri[k, 0]) + w[:, None] * (tri[k, 2] - tri[k, 0])
    F_ = b.StrataShell(v); F_.eval(S.astype(np.float32))
    rm = F_.relief_mask(S.astype(np.float32))
    res[v] = dict(clamped_pct=round(100 * float(F_.last_clamped.mean()), 2), proud_pct=round(100 * float(F_.last_lo.mean()), 2), calm_frame_pct=round(100 * float((rm < 0.5).mean()), 2))
print(json.dumps(res))
