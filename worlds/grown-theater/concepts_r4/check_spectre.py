# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "pillow", "shapely"]
# ///
"""The generated Spectre patch must not overlap or leave holes, straight-sided or S-curved."""
import numpy as np
from shapely.geometry import Polygon
from shapely.ops import unary_union
from c6_scutes import SP, outline, spectre_tiles
T = spectre_tiles(3)
for name, o in (("straight", SP), ("curved", outline())):
    ps = [Polygon(o @ t[:2, :2].T + t[:2, 2]) for t in T]
    u = unary_union([p.buffer(1e-6) for p in ps]); a = sum(p.area for p in ps)
    holes = sum(Polygon(r).area for g in (u.geoms if hasattr(u, "geoms") else [u]) for r in g.interiors)
    print(name, "tiles", len(T), "valid", all(p.is_valid for p in ps), "overlap frac", round(1 - u.area / a, 6), "hole area/tile", round(holes / ps[0].area, 4), "pieces", len(getattr(u, "geoms", [u])))
