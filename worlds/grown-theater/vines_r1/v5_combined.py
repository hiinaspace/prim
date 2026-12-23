"""Variety 5: v3b lichen ground cover with v4b fronds growing out of it (cluster centres sit in the lichen)."""
import numpy as np
import v3b_lichen, v4b_fronds


def build(surf, seed=61, rock=None, sec=None, region=None, **kw):
    a = v3b_lichen.build(surf, seed=33, rock=rock, sec=sec, region=region, **kw)
    lp = a["lichen_pts"]
    # fronds come out of ledges and crevices in or at the edge of the lichen: bias the cluster centres toward lichen cover
    from scipy.spatial import cKDTree
    t = cKDTree(lp) if len(lp) else None
    reg = region.copy() if region is not None else np.ones(len(surf.pos), bool)
    if t is not None:
        d, _ = t.query(surf.pos)
        reg &= d < 0.25
    b = v4b_fronds.build(surf, seed=seed, region=reg if reg.sum() > 2000 else region, seed_pts=lp[:: max(1, len(lp) // 300)] if len(lp) else None)
    e = tuple(np.concatenate([x, y]) for x, y in zip(a["emit"], b["emit"]))
    st = dict(lichen=a["stats"], fronds=b["stats"], tris=a["stats"]["tris"] + b["stats"]["tris"])
    return dict(part=[a["part"], b["part"]], emit=e, pts=b["pts"], centres=b["centres"], stats=st)
