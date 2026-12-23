"""Direction B: alpha-cut frond cards (instanced-style bent strips) instead of fine frond meshes.

One 2048 atlas (3 x 2 cells) of fractal frond silhouettes drawn in 2D: a crozier (fiddlehead), two bipinnate and three tripinnate fronds.
Leaf bodies are dark green-teal (lit by the screen); midribs, vein lines and tip dots are carried by the emissive texture in the v4b blue.
Each card is a bent strip (SEG segments, 2 verts across) that leaves the rock outward and droops under gravity; older fronds get a second,
crossed strip at about 70 degrees for volume. Clusters spread over the whole allowed region (farthest-point sampling over crevices/ledges).

build_cards(surf, ...) returns the same shape as vines_r1/v4b_fronds.build: part (with part["extra"] albedo RGBA / emis RGB and alpha cutoff),
emit (pos, nrm, rgb) for vinelib.bake_light, pts, centres, stats."""
import sys
from pathlib import Path
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "vines_r1"))
sys.path.insert(0, str(HERE.parent))
from vinelib import norm  # noqa: E402

RGB = (0.25, 0.55, 1.0)
COLS, ROWS = 3, 2
# cell -> kind: 0 crozier, 1-2 bipinnate, 3-5 tripinnate
KINDS = ["crozier", "bi", "bi", "tri", "tri", "tri"]
LEAF = (0.05, 0.10, 0.085)       # linear-ish leaf body (dark green-teal)
VEIN_ALB = (0.12, 0.20, 0.22)
SEG = 4
G = np.array([0.0, -1.0, 0.0])


# ------------------------------------------------------------------------------------------------ atlas
def _srgb(c):
    return tuple(int(round(255 * np.clip(x, 0, 1) ** (1 / 2.2))) for x in c)


class _Canvas:
    """Supersampled drawing: mask (leaf alpha), veins (emissive strength), all at S x resolution."""

    def __init__(self, w, h, ss):
        self.ss = ss
        self.mask = Image.new("L", (w * ss, h * ss), 0)
        self.vein = Image.new("L", (w * ss, h * ss), 0)
        self.dm = ImageDraw.Draw(self.mask)
        self.dv = ImageDraw.Draw(self.vein)

    def line(self, pts, w0, w1, vein_level, leaf=True):
        """Tapered polyline; drawn into the mask (body) and, thinner, into the vein layer."""
        pts = np.asarray(pts, float) * self.ss
        n = len(pts)
        for i in range(n - 1):
            t = i / max(n - 2, 1)
            w = (w0 + (w1 - w0) * t) * self.ss
            a, b = tuple(pts[i]), tuple(pts[i + 1])
            if leaf:
                self.dm.line([a, b], fill=255, width=max(1, int(round(w * 1.15))))
            self.dv.line([a, b], fill=int(vein_level * (1 - 0.45 * t)), width=max(1, int(round(w * 0.55))))
            r = w * 0.55
            if leaf:
                self.dm.ellipse([a[0] - r, a[1] - r, a[0] + r, a[1] + r], fill=255)

    def leaf(self, base, d, L, W, vein_level, dot=False):
        """Lanceolate leaflet polygon from base along unit d (2D), with a midrib vein and a tip dot."""
        base = np.asarray(base, float); d = np.asarray(d, float); s = np.array([-d[1], d[0]])
        ts = np.linspace(0, 1, 9)
        prof = np.sin(np.pi * ts ** 0.8) * (1 - 0.25 * ts)
        left = base + np.outer(ts * L, d) + np.outer(prof * W, s)
        right = base + np.outer(ts * L, d) - np.outer(prof * W, s)
        poly = np.concatenate([left, right[::-1]]) * self.ss
        self.dm.polygon([tuple(p) for p in poly], fill=255)
        mid = (base + np.outer(ts[:7] * L * 0.9, d)) * self.ss
        if vein_level > 0:
            self.dv.line([tuple(p) for p in mid], fill=int(vein_level * 0.55), width=max(1, self.ss))
        if not dot:
            return
        tip = (base + d * L * 0.92) * self.ss
        r = max(1.2, W * 0.16) * self.ss
        self.dv.ellipse([tip[0] - r, tip[1] - r, tip[0] + r, tip[1] + r], fill=int(min(255, vein_level * 1.1)))


def _rot(d, a):
    c, s = np.cos(a), np.sin(a)
    return np.array([c * d[0] - s * d[1], s * d[0] + c * d[1]])


def _axis(c, p0, d0, L, bend, n=40):
    """2D curved axis from p0, initial unit dir d0, total turn `bend` radians."""
    pts = [np.asarray(p0, float)]
    d = np.asarray(d0, float)
    for i in range(n):
        d = _rot(d, bend / n)
        pts.append(pts[-1] + d * L / n)
    return np.array(pts)


def _pinna(c, rng, p0, d0, L, order, vein, side_bend):
    """Recursive pinna: order 0 is a leaflet, order k is an axis carrying order k-1 pairs (self-similar)."""
    if order == 0 or L < 7:
        c.leaf(p0, d0, L, L * 0.15, vein * 0.35)
        return
    ax = _axis(c, p0, d0, L, side_bend, n=24)
    c.line(ax, max(1.2, L * 0.022), 0.8, vein, leaf=True)
    m = 7 if order == 1 else 9
    for k in range(m):
        t = 0.12 + 0.82 * k / (m - 1)
        i = int(t * (len(ax) - 1))
        q = ax[i]
        dt = norm(ax[min(i + 1, len(ax) - 1)] - ax[max(i - 1, 0)])
        prof = np.sin(np.pi * (0.15 + 0.85 * t)) ** 0.8 * (1 - 0.55 * t) + 0.12
        for sgn in (1, -1):
            dd = _rot(dt, sgn * np.deg2rad(rng.uniform(50, 62)))
            _pinna(c, rng, q, dd, L * 0.34 * prof, order - 1, vein * 0.8, sgn * side_bend * 0.4)
    c.leaf(ax[-1], norm(ax[-1] - ax[-3]), L * 0.16, L * 0.035, vein * 0.6, dot=(order >= 1 and L > 60))


def _draw_frond(c, rng, x0, y0, w, h, kind):
    """One frond in the cell (x0,y0,w,h): base at the bottom centre, tip at the top."""
    base = np.array([x0 + w * 0.5, y0 + h - 4])
    up = np.array([0.0, -1.0])
    L = h * 0.94
    if kind == "crozier":
        # unrolled stalk then a logarithmic-spiral coil (fiddlehead) carrying tiny folded pinnae
        stalk = _axis(c, base, _rot(up, 0.08), L * 0.42, -0.25, n=30)
        th = np.linspace(0, 3.4 * np.pi, 160)
        r0 = w * 0.26
        rr = r0 * np.exp(-0.22 * th)
        d_end = norm(stalk[-1] - stalk[-2])
        ctr = stalk[-1] + _rot(d_end, -np.pi / 2) * (-r0)
        ang0 = np.arctan2(*(stalk[-1] - ctr)[::-1])
        spiral = ctr + np.stack([np.cos(ang0 + th), np.sin(ang0 + th)], 1) * rr[:, None]
        ax = np.concatenate([stalk, spiral])
        c.line(ax, w * 0.035, w * 0.010, 255)
        for i in range(8, len(ax) - 20, 7):
            dt = norm(ax[i + 1] - ax[i - 1])
            sc = (1 - i / len(ax)) * w * 0.10 + 4
            for sgn in (1, -1):
                c.leaf(ax[i], _rot(dt, sgn * 1.2), sc, sc * 0.3, 120, dot=(i % 21 == 1))
        return
    order = 2 if kind == "bi" else 3
    bend = rng.uniform(-0.35, 0.35)
    ax = _axis(c, base, up, L, bend, n=60)
    c.line(ax, w * 0.028, w * 0.006, 255)
    npair = 13 if order == 2 else 11
    for k in range(npair):
        t = 0.10 + 0.86 * k / (npair - 1)
        i = int(t * (len(ax) - 1))
        q = ax[i]
        dt = norm(ax[min(i + 1, len(ax) - 1)] - ax[max(i - 1, 0)])
        prof = np.sin(np.pi * (0.10 + 0.90 * t)) ** 0.7 * (1 - 0.35 * t) + 0.08
        Lp = w * 0.44 * prof
        for sgn in (1, -1):
            dd = _rot(dt, sgn * np.deg2rad(rng.uniform(55, 68)))
            _pinna(c, rng, q, dd, Lp, order - 1, 220, sgn * rng.uniform(0.1, 0.35))
    c.leaf(ax[-1], norm(ax[-1] - ax[-4]), w * 0.08, w * 0.02, 255, dot=True)


def make_atlas(res=2048, seed=71, ss=2):
    """Returns albedo RGBA (alpha cut-out), emissive RGB (uint8), the cell rects in uv [(u0,v0,u1,v1)], and kinds."""
    rng = np.random.default_rng(seed)
    cw, ch = res // COLS, res // ROWS
    c = _Canvas(res, res, ss)
    cells = []
    for k, kind in enumerate(KINDS):
        cx, cy = k % COLS, k // COLS
        pad = 6
        _draw_frond(c, rng, cx * cw + pad, cy * ch + pad, cw - 2 * pad, ch - 2 * pad, kind)
        cells.append((cx * cw / res, cy * ch / res, (cx + 1) * cw / res, (cy + 1) * ch / res))
    m = np.asarray(c.mask.resize((res, res), Image.LANCZOS), np.float32) / 255
    v = np.asarray(c.vein.resize((res, res), Image.LANCZOS), np.float32) / 255
    alpha = m > 0.45
    # one-pixel dilation so mip levels keep thin pinnules (colour beyond the edge is leaf colour anyway)
    alpha = np.asarray(Image.fromarray((alpha * 255).astype(np.uint8)).filter(ImageFilter.MaxFilter(3))) > 127
    yy = np.linspace(0, 1, res)[:, None] % (1.0 / ROWS) * ROWS  # 0 top of cell .. 1 base
    leaf = np.array(LEAF)[None, None] * (0.85 + 0.3 * (1 - yy))[..., None]
    alb_lin = leaf * (1 - v[..., None] * 0.8) + np.array(VEIN_ALB)[None, None] * v[..., None] * 0.8
    alb = np.clip(alb_lin, 0, 1) ** (1 / 2.2)
    rgba = np.concatenate([(alb * 255 + 0.5).astype(np.uint8), (alpha * 255).astype(np.uint8)[..., None]], -1)
    # emissive: veins only, brighter toward the tips (top of the cell), soft-thresholded so the bodies stay dark
    ev = np.clip((v - 0.12) / 0.88, 0, 1) ** 1.3 * (0.45 + 0.55 * (1 - yy)) * alpha
    em = np.clip(ev[..., None] * np.array(RGB)[None, None], 0, 1) ** (1 / 2.2)
    emis = (em * 255 + 0.5).astype(np.uint8)
    return rgba, emis, cells


# ------------------------------------------------------------------------------------------------ geometry
def _pick_centres(surf, cand_ids, n, min_dist, rng):
    """Clumped layout (a review read even spacing as placed): parent sites by jittered farthest-point sampling ~2 m apart, then a
    skewed number of child clusters (0-6) within 0.25-0.9 m of each parent, so colonies bunch and leave bare stretches."""
    ids = cand_ids if len(cand_ids) <= 30000 else rng.choice(cand_ids, 30000, replace=False)
    P = surf.pos[ids]
    first = int(rng.integers(len(ids)))
    par = [first]
    dmin = np.linalg.norm(P - P[first], axis=1)
    while len(par) < max(3, n // 3):
        top = np.argpartition(-dmin, min(8, len(dmin) - 1))[:8]
        j = int(rng.choice(top))
        if dmin[j] < 2.0 * min_dist:
            break
        par.append(j)
        dmin = np.minimum(dmin, np.linalg.norm(P - P[j], axis=1))
    out = list(par)
    for j in par:
        k = int(min(6, rng.geometric(0.35) - 1))
        d = np.linalg.norm(P - P[j], axis=1)
        ring = np.nonzero((d > 0.25) & (d < 0.9))[0]
        if len(ring):
            out += list(rng.choice(ring, min(k, len(ring)), replace=False))
    return ids[np.array(out[: int(n * 1.2)])]


def _strip(p0, n0, s_dir, L, W, droop, out_bias, rng, seg=SEG, cross_mix=0.15):
    """Bent card spine leaving the rock: tangent starts outward/up and rotates toward gravity. Returns verts (2*(seg+1),3), normals, spine."""
    up = np.array([0.0, 1.0, 0.0])
    up_t = norm(up - n0 * n0[1]) if abs(n0[1]) < 0.95 else norm(np.cross(n0, s_dir))
    d = norm(n0 * out_bias + up_t * (1.0 - out_bias) + s_dir * rng.uniform(-0.25, 0.25))
    if n0[1] < -0.5:  # ceiling: hang down
        d = norm(n0 * 0.6 + G * 0.4 + s_dir * rng.uniform(-0.3, 0.3))
    spine = [p0 - d * 0.01]
    tans = []
    for i in range(seg):
        tans.append(d)
        spine.append(spine[-1] + d * L / seg)
        d = norm(d + G * droop / seg)
    tans.append(d)
    spine = np.array(spine); tans = np.array(tans)
    side = norm(s_dir - tans * np.sum(s_dir * tans, 1, keepdims=True))
    flat = norm(np.cross(tans, n0) + 1e-6)  # width along the rock: no half of the card sinks into it
    flat = np.where((np.sum(flat * side, 1) < 0)[:, None], -flat, flat)
    side = norm(flat * (1 - cross_mix) + side * cross_mix)
    wprof = np.linspace(0.75, 1.0, seg + 1)[:, None] * W * 0.5
    V = np.concatenate([spine - side * wprof, spine + side * wprof])
    fn = norm(np.cross(tans, side))
    fn = np.where((np.sum(fn * (n0 + up * 0.5), 1) < 0)[:, None], -fn, fn)
    nb = norm(fn * 0.55 + n0 * 0.45)
    return V, np.concatenate([nb, nb]), spine


def build_cards(surf, seed=71, region=None, n_clusters=40, cards_per_cluster=(4, 9), tex_res=2048):
    rng = np.random.default_rng(seed)
    alb, emis, cells = make_atlas(tex_res, seed=seed)
    ok = np.ones(len(surf.pos), bool) if region is None else region.copy()
    crev = surf.ao < np.percentile(surf.ao[ok], 55)
    ledge = surf.nrm[:, 1] > 0.45
    cand = ok & (crev | ledge)
    if cand.sum() < 10:
        cand = ok
    cid = np.nonzero(cand)[0]
    centres = _pick_centres(surf, cid, n_clusters, 0.9, rng)
    P, N, UV, I = [], [], [], []
    emit_p, emit_n, emit_c = [], [], []
    bases = []
    nv = 0
    cell_aspect = (cells[0][2] - cells[0][0]) / (cells[0][3] - cells[0][1])
    for c in centres:
        sz = int(np.clip(rng.lognormal(np.log(5.0), 0.6), 2, 14))
        rad = rng.uniform(0.10, 0.28)
        near = np.array(surf.tree.query_ball_point(surf.pos[c], rad), int)
        near = near[cand[near]] if len(near) else near
        if len(near) == 0:
            near = np.array([c])
        for b in rng.choice(near, sz, replace=len(near) < sz):
            age = float(rng.choice([rng.uniform(0.0, 0.25), rng.uniform(0.25, 0.7), rng.uniform(0.7, 1.0)], p=[0.2, 0.35, 0.45]))
            kind_cells = [0] if age < 0.25 else ([1, 2] if age < 0.7 else [3, 4, 5])
            cell = cells[int(rng.choice(kind_cells))]
            L = (0.22 + 0.68 * age ** 0.9) * rng.uniform(0.85, 1.15)
            W = L * cell_aspect * rng.uniform(0.9, 1.1)
            p0, n0 = surf.pos[b], surf.nrm[b]
            s0 = norm(np.cross(n0, [0.0, 1.0, 0.0]) + rng.normal(0, 0.3, 3))
            s0 = norm(s0 - n0 * np.dot(s0, n0) + 1e-6)  # keep the card's width tangent to the rock
            droop = (0.3 + 1.1 * age) * rng.uniform(0.7, 1.2) if age >= 0.25 else 0.15
            strips = [s0]
            if age >= 0.55:  # crossed second card for volume
                ax = norm(n0)
                a = np.deg2rad(70) * rng.choice([-1, 1])
                strips.append(norm(s0 * np.cos(a) + np.cross(ax, s0) * np.sin(a) + ax * np.dot(ax, s0) * (1 - np.cos(a))))
            for k, sd in enumerate(strips):
                V, Nn, spine = _strip(p0, n0, sd, L * (1.0 if k == 0 else 0.85), W, droop, rng.uniform(0.35, 0.7), rng,
                                         cross_mix=0.15 if k == 0 else 1.0)
                u0, v0, u1, v1 = cell
                vs = np.linspace(v1, v0, SEG + 1)  # base at the bottom of the cell
                uv = np.concatenate([np.stack([np.full(SEG + 1, u0), vs], 1), np.stack([np.full(SEG + 1, u1), vs], 1)])
                a_ = np.arange(SEG)
                l0, l1, r0, r1 = a_, a_ + 1, a_ + SEG + 1, a_ + SEG + 2
                tri = np.concatenate([np.stack([l0, r0, l1], 1), np.stack([l1, r0, r1], 1)]) + nv
                P.append(V); N.append(Nn); UV.append(uv); I.append(tri)
                nv += len(V)
                for t in (0.35, 0.7, 1.0):
                    q = spine[int(round(t * SEG))]
                    emit_p.append(q); emit_n.append(n0); emit_c.append(np.array(RGB) * (0.25 + 0.35 * t) * (0.6 + 0.4 * age))
            bases.append(p0)
    pos = np.concatenate(P).astype(np.float64)
    nrm = np.concatenate(N).astype(np.float32)
    uv = np.concatenate(UV).astype(np.float32)
    idx = np.concatenate(I).astype(np.int32)
    q, nn = surf.project(pos, k=4)
    sd = np.sum((pos - q) * nn, axis=1)
    push = np.clip(0.003 - sd, 0, 0.30)
    pos = (pos + nn * push[:, None]).astype(np.float32)
    pal = (np.full((4, 4, 3), 255, np.uint8), np.zeros((4, 4, 3), np.uint8))
    part = dict(name="Vines_cards", pos=pos, nrm=nrm, uv=uv, idx=idx, pal=pal, emis_factor=(2.4, 2.4, 2.4), rough=0.55, double=True,
                alpha=0.5, extra={"albedo": alb, "emis": emis})
    cpts = surf.pos[centres]
    return dict(part=part, emit=(np.array(emit_p), np.array(emit_n), np.array(emit_c)), pts=np.array(bases), centres=cpts,
                stats=dict(cards=len(I), clusters=len(centres), tris=int(len(idx)), tex_res=tex_res))


if __name__ == "__main__":
    import time
    from scipy.spatial import cKDTree
    out = Path("/tmp/prim-lane/cave/scratch"); out.mkdir(parents=True, exist_ok=True)
    t0 = time.time()
    alb, emis, cells = make_atlas(2048)
    a = alb[..., 3:4].astype(np.float32) / 255
    bg = np.array([10, 12, 16], np.float32)
    comp = alb[..., :3] * a + bg * (1 - a)
    glow = np.clip(comp + emis.astype(np.float32), 0, 255)
    Image.fromarray(comp.astype(np.uint8)).save(out / "cards_atlas.png")
    Image.fromarray(glow.astype(np.uint8)).save(out / "cards_atlas_glow.png")
    Image.fromarray(emis).save(out / "cards_emis.png")
    print(f"atlas {time.time() - t0:.1f}s, alpha cover {a.mean():.3f}")

    class FakeSurf:  # flat 4 x 3 m wall at x=-4 facing +x
        def __init__(self):
            r = np.random.default_rng(0)
            n = 60000
            self.pos = np.stack([np.full(n, -4.0), r.uniform(0, 3, n), r.uniform(-2, 2, n)], 1)
            self.nrm = np.tile([1.0, 0.0, 0.0], (n, 1))
            self.ao = r.random(n)
            self.tree = cKDTree(self.pos)

        def project(self, p, k=6):
            q = np.array(p, float); q[:, 0] = -4.0
            return q, np.tile([1.0, 0.0, 0.0], (len(p), 1))

    r = build_cards(FakeSurf(), n_clusters=40)
    pt = r["part"]
    print(r["stats"], pt["pos"].shape, pt["uv"].shape, pt["idx"].max() < len(pt["pos"]), len(r["emit"][0]), f"{time.time() - t0:.1f}s")
    print("min x (wall at -4):", pt["pos"][:, 0].min())
