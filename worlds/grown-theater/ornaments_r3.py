#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "pillow"]
# ///
"""Biodigital ornament auditions for the Grown Theater (Round 3):
  1. `girih_filigree`: Structural 5-fold / 10-fold girih arch ribs hugging the cave vault and rooting into
     the side/back rock walls, with single-layer curved Alpha-to-Coverage SDF fractal filigree panels
     (recursive girih stars + organic vascular branching) stretched inside each vault bay.
  2. `muqarnas_ca`: 100% opaque recursive Islamic muqarnas / Hansmeyer-style cellular-automata acoustic
     stalactite baffles descending from the upper vault and side walls, with subtle recessed cove glow.

Both stay clear of the screen sightline keep-out hull (z < -2.6 m near screen) and return a list of
3D static emissive accent emitters `(pos, rgb, power)` so the theater builder can bake physically-attenuated,
SDF-shadowed indirect accent light directly onto the surrounding fractured rock!
"""
import numpy as np
from scipy import ndimage


def _project_to_vault_surface(ch, pts: np.ndarray, inset: float = 0.14) -> tuple[np.ndarray, np.ndarray]:
    """Project 3D points onto the inner cave cavity surface (ch.base_w == 0) shifted inward by `inset` m,
    returning (projected_pts, inward_normals).
    """
    P = pts.astype(np.float64).copy()
    eps = 0.03
    for _ in range(4):
        f = ch.base_w(P[:, 0], P[:, 1], P[:, 2])
        gx = (ch.base_w(P[:, 0] + eps, P[:, 1], P[:, 2]) - ch.base_w(P[:, 0] - eps, P[:, 1], P[:, 2])) / (2 * eps)
        gy = (ch.base_w(P[:, 0], P[:, 1] + eps, P[:, 2]) - ch.base_w(P[:, 0], P[:, 1] - eps, P[:, 2])) / (2 * eps)
        gz = (ch.base_w(P[:, 0], P[:, 1], P[:, 2] + eps) - ch.base_w(P[:, 0], P[:, 1], P[:, 2] - eps)) / (2 * eps)
        g = np.column_stack([gx, gy, gz])
        gn = np.maximum(np.linalg.norm(g, axis=1, keepdims=True), 1e-8)
        # ch.base_w < 0 inside room, > 0 inside rock -> target f = -inset
        step = np.clip((f + inset) / gn[:, 0], -0.45, 0.45)
        P -= (g / gn) * step[:, None]
    # Inward normal (pointing into open room = -grad(base_w))
    gx = (ch.base_w(P[:, 0] + eps, P[:, 1], P[:, 2]) - ch.base_w(P[:, 0] - eps, P[:, 1], P[:, 2])) / (2 * eps)
    gy = (ch.base_w(P[:, 0], P[:, 1] + eps, P[:, 2]) - ch.base_w(P[:, 0], P[:, 1] - eps, P[:, 2])) / (2 * eps)
    gz = (ch.base_w(P[:, 0], P[:, 1], P[:, 2] + eps) - ch.base_w(P[:, 0], P[:, 1], P[:, 2] - eps)) / (2 * eps)
    n_in = -np.column_stack([gx, gy, gz])
    n_in /= np.maximum(np.linalg.norm(n_in, axis=1, keepdims=True), 1e-8)
    return P.astype(np.float32), n_in.astype(np.float32)


def _arch_point(ch, s_angle: float, z: float, inset: float = 0.12) -> tuple[np.ndarray, np.ndarray]:
    """Parametric point on the curved theater vault cross-section:
      s_angle in [-1, 1]: -1 = left lower wall, 0 = ceiling crown, +1 = right lower wall.
    """
    cx = float(ch.center_x(z))
    w = float(ch.half_width(z))
    Hz = float(ch.C["H0"] + (ch.C["Hback"] - ch.C["H0"]) * ch.tz(z) ** 1.4)
    # Smooth arch angle theta in [-0.42*pi, +0.42*pi]
    theta = s_angle * (0.46 * np.pi)
    x = cx + np.sin(theta) * (w - inset)
    y = 0.55 + np.cos(theta) * (Hz - 0.55 - inset)
    p = np.array([[x, max(y, 0.25), z]], dtype=np.float32)
    pp, nn = _project_to_vault_surface(ch, p, inset=inset)
    return pp[0], nn[0]


def _push_clear_of_rock(pts: np.ndarray, n_in: np.ndarray, rock_sdf_fn, clearance: float = 0.08, max_push: float = 0.65) -> np.ndarray:
    """Push points inward along `n_in` until they sit cleanly in open air (`rock_sdf >= clearance`).
    Guarantees ornaments hug the *actual* protruding Rhombohedral rock surface with zero burial!
    """
    if rock_sdf_fn is None:
        return pts
    P = pts.astype(np.float32).copy()
    pushed = np.zeros(len(P), dtype=np.float32)
    for _ in range(6):
        f = rock_sdf_fn(P)
        need = clearance - f
        mask = (need > 0.004) & (pushed < max_push)
        if not np.any(mask):
            break
        step = np.minimum(need[mask] + 0.015, max_push - pushed[mask])
        P[mask] += n_in[mask] * step[:, None]
        pushed[mask] += step
    return P


def _sweep_fluted_rib(pts: np.ndarray, nrms: np.ndarray, r_start: float, r_end: float, n_sides: int = 8):
    """Sweep a smooth, organically fluted architectural rib along a 3D curve (pts, inward nrms).
    Cross-section is slightly elliptical + shallowly fluted on the room-facing side, never a raw cylinder.
    """
    m = len(pts)
    verts, v_nrm, v_col, tris = [], [], [], []
    angles = np.linspace(0.0, 2.0 * np.pi, n_sides, endpoint=False)
    # Fluted architectural profile: slightly wider along tangent, crisp keel + recessed inner groove
    rx_prof = 1.15 * np.cos(angles)
    ry_prof = 0.78 * np.sin(angles) * (1.0 - 0.22 * np.maximum(np.sin(angles), 0.0) ** 3)

    for i in range(m):
        t_frac = i / max(m - 1, 1)
        r = r_start * (1.0 - t_frac) + r_end * t_frac
        if i == 0:
            tang = pts[1] - pts[0]
        elif i == m - 1:
            tang = pts[-1] - pts[-2]
        else:
            tang = pts[i + 1] - pts[i - 1]
        t_len = np.linalg.norm(tang)
        tang = tang / max(t_len, 1e-8)
        n = nrms[i]
        b = np.cross(tang, n)
        b_len = np.linalg.norm(b)
        if b_len < 1e-6:
            b = np.cross(tang, np.array([0.0, 1.0, 0.0], np.float32))
            b_len = max(np.linalg.norm(b), 1e-6)
        b /= b_len
        n = np.cross(b, tang)
        n /= max(np.linalg.norm(n), 1e-8)

        for k in range(n_sides):
            off = (rx_prof[k] * b + ry_prof[k] * n) * r
            verts.append(pts[i] + off)
            nn = off / max(np.linalg.norm(off), 1e-8)
            v_nrm.append(nn)
            # Dark oxidized bronze / basalt architectural rib tint (subdued for cinema!)
            v_col.append((0.11 + 0.05 * max(ry_prof[k], 0.0), 0.11 + 0.04 * max(ry_prof[k], 0.0), 0.12))

    for i in range(m - 1):
        b0 = i * n_sides
        b1 = (i + 1) * n_sides
        for k in range(n_sides):
            kn = (k + 1) % n_sides
            tris.append((b0 + k, b1 + k, b1 + kn))
            tris.append((b0 + k, b1 + kn, b0 + kn))

    return (np.asarray(verts, np.float32), np.asarray(v_nrm, np.float32),
            np.asarray(tris, np.int32), np.asarray(v_col, np.float32))


def make_girih_filigree_sdf_texture(res: int = 1024, seed: int = 2026) -> np.ndarray:
    """Generate a 1024x1024 RGBA/RGB SDF filigree texture for single-layer Alpha-to-Coverage vault panels:
      - R: Signed Distance Field (0.50 = strand edge, >0.50 = solid lace, <0.50 = open void)
      - G: Vascular core glow mask (brightest on primary 10-fold girih rosette & branching trunks)
      - B: Growth age / mineral tint variation
    Combines Islamic 10-fold girih star symmetry + recursive fractal sub-stars + biological venation tendrils.
    """
    yy, xx = np.meshgrid(np.linspace(-1.0, 1.0, res, dtype=np.float32),
                         np.linspace(-1.0, 1.0, res, dtype=np.float32), indexing="ij")
    rr = np.hypot(xx, yy)
    ang = np.arctan2(yy, xx)

    # 1. Primary 10-fold girih star & interlocking strapwork rosette
    def star_mask(x, y, n_fold=10, r_outer=0.72, r_inner=0.36, thick=0.022):
        r = np.hypot(x, y)
        a = np.arctan2(y, x)
        # Fold into one fundamental sector [0, pi/n_fold]
        sec = np.pi / n_fold
        af = np.abs(np.mod(a + sec, 2.0 * sec) - sec)
        # Star polygon segment from (r_outer, 0) to (r_inner*cos(sec), r_inner*sin(sec))
        p0x, p0y = r_outer, 0.0
        p1x, p1y = r_inner * np.cos(sec), r_inner * np.sin(sec)
        px, py = r * np.cos(af), r * np.sin(af)
        dx, dy = p1x - p0x, p1y - p0y
        l2 = dx * dx + dy * dy
        t = np.clip(((px - p0x) * dx + (py - p0y) * dy) / max(l2, 1e-8), 0.0, 1.0)
        d_seg = np.hypot(px - (p0x + t * dx), py - (p0y + t * dy))
        return d_seg - thick

    # Primary 10-fold girih star & interlocking strapwork rosette (delicate lace, NO boxy black border!)
    d_primary = np.minimum(
        star_mask(xx, yy, n_fold=10, r_outer=0.84, r_inner=0.42, thick=0.017),
        star_mask(xx, yy, n_fold=10, r_outer=0.56, r_inner=0.22, thick=0.012),
    )
    # 2. Recursive fractal satellite 5-fold rosettes at the 10 vertices of the primary star
    d_sub = np.full((res, res), 10.0, dtype=np.float32)
    for k in range(10):
        th = k * (2.0 * np.pi / 10.0)
        cx, cy = 0.62 * np.cos(th), 0.62 * np.sin(th)
        d_sub = np.minimum(d_sub, star_mask(xx - cx, yy - cy, n_fold=5, r_outer=0.24, r_inner=0.10, thick=0.009))
    # Corner secondary 5-fold floral knots linking smoothly into the diagonal ribs
    for cx in (-0.66, 0.66):
        for cy in (-0.66, 0.66):
            d_sub = np.minimum(d_sub, star_mask(xx - cx, yy - cy, n_fold=5, r_outer=0.24, r_inner=0.10, thick=0.010))

    # 3. Biological venation / organic tendon bridges (anisotropic warped radial branching)
    warp1 = 0.055 * np.sin(5.0 * ang + 6.0 * rr) + 0.03 * np.cos(10.0 * ang - 9.0 * rr)
    v_strands = np.abs(np.sin(5.0 * ang + warp1 * 6.0)) * np.maximum(rr, 0.12) - 0.009
    v_rings = np.abs(np.sin(rr * 12.5 + 0.45 * np.sin(10.0 * ang))) * 0.068 - 0.0075
    d_bio = np.maximum(np.minimum(v_strands, v_rings), rr - 0.90)
    # Delicate cellular-automata-like lace perforations inside secondary webs
    d_fine = np.maximum(np.abs(np.sin(10.0 * ang + 0.8 * np.sin(16.0 * rr))) * np.maximum(rr, 0.18) - 0.0055, rr - 0.88)

    # Combine with smooth biological webbing at junctions (polynomial smin!)
    def smin(a, b, k):
        h = np.maximum(k - np.abs(a - b), 0.0) / k
        return np.minimum(a, b) - 0.25 * k * h * h

    d_comb = smin(d_primary, d_sub, 0.020)
    d_comb = smin(d_comb, d_bio, 0.018)
    d_comb = np.minimum(d_comb, d_fine)
    # Softly clip away outer 4% UV margin so panels never show a harsh rectangular quad edge
    edge_clip = np.maximum(np.abs(xx), np.abs(yy)) - 0.96
    d_comb = np.maximum(d_comb, edge_clip)

    # Convert to clean binary mask -> exact Euclidean Signed Distance Field for razor-sharp GPU rendering!
    solid = d_comb <= 0.0
    dist_in = ndimage.distance_transform_edt(solid).astype(np.float32)
    dist_out = ndimage.distance_transform_edt(~solid).astype(np.float32)
    # Normalize to [0, 1] with 0.50 = exact boundary, +-18 px band
    sdf_px = (dist_in - dist_out) / 28.0
    sdf_u8 = np.clip((0.5 + sdf_px) * 255.0 + 0.5, 0, 255).astype(np.uint8)

    # Glow mask: restricted strictly to the inner core of primary girih star & major junction nodes
    glow = np.clip((0.026 - d_primary) / 0.026, 0.0, 1.0) * (0.45 + 0.55 * np.exp(-((rr - 0.45) / 0.35) ** 2))
    glow = np.maximum(glow, np.clip((0.018 - d_sub) / 0.018, 0.0, 1.0) * 0.45)
    glow_u8 = np.clip(glow * 255.0 + 0.5, 0, 255).astype(np.uint8)

    age = np.clip(0.5 + 0.45 * np.cos(rr * 4.5) + 0.15 * np.sin(5.0 * ang), 0.0, 1.0)
    age_u8 = np.clip(age * 255.0 + 0.5, 0, 255).astype(np.uint8)

    return np.stack([sdf_u8, glow_u8, age_u8], axis=-1)


def build_girih_filigree_ornament(ch, rock_sdf_fn=None, seed: int = 2026) -> dict:
    """Audition 1: Structural girih vault ribs + single-layer curved Alpha-to-Coverage SDF filigree panels.
    Stays clear of the screen front (z >= -2.4 m), hugs the actual protruding cave rock vault, and roots into side walls.
    """
    rib_v, rib_n, rib_i, rib_c = [], [], [], []
    v_off = 0
    emitters = []  # (pos, rgb, power)

    # 1. Primary vault arch ribs (5 transverse arches spanning from z=-2.1 to z=+5.2) + diagonal girih diamond cross-ribs
    z_rings = np.linspace(-2.1, 5.2, 6)
    s_grid = np.linspace(-0.88, 0.88, 7)  # 6 bays across the vault arch

    # Precompute vault lattice nodes P_grid[iz, is] pushed cleanly clear of protruding rock blocks
    P_grid = np.zeros((len(z_rings), len(s_grid), 3), dtype=np.float32)
    N_grid = np.zeros((len(z_rings), len(s_grid), 3), dtype=np.float32)
    for iz, zv in enumerate(z_rings):
        for is_, sv in enumerate(s_grid):
            z_mod = zv + 0.22 * np.sin(sv * np.pi * 2.5 + iz * 1.1)
            s_mod = sv + 0.04 * np.sin(iz * 1.7 + sv * 3.0)
            p, n = _arch_point(ch, s_mod, z_mod, inset=0.16)
            p = _push_clear_of_rock(p[None, :], n[None, :], rock_sdf_fn, clearance=0.10)[0]
            P_grid[iz, is_] = p
            N_grid[iz, is_] = n

    def add_rib_curve(p_a, n_a, p_b, n_b, r0, r1, n_seg=10, emit_glow=False, root_end=False):
        nonlocal v_off
        ts = np.linspace(0.0, 1.0, n_seg, dtype=np.float32)
        raw_pts = (1.0 - ts[:, None]) * p_a[None, :] + ts[:, None] * p_b[None, :]
        bow = 0.07 * np.sin(ts * np.pi)
        proj_p, proj_n = _project_to_vault_surface(ch, raw_pts, inset=0.14)
        if root_end:
            # Keep top clear of rock, let bottom root cleanly into the rock wall/floor corner
            proj_p[:-2] = _push_clear_of_rock(proj_p[:-2], proj_n[:-2], rock_sdf_fn, clearance=0.08)
        else:
            proj_p = _push_clear_of_rock(proj_p, proj_n, rock_sdf_fn, clearance=0.08)
        proj_p = proj_p + proj_n * bow[:, None]
        vv, nn, ii, cc = _sweep_fluted_rib(proj_p, proj_n, r0, r1, n_sides=8)
        rib_v.append(vv); rib_n.append(nn); rib_i.append(ii + v_off); rib_c.append(cc)
        v_off += len(vv)
        if emit_glow:
            mid = proj_p[n_seg // 2] + proj_n[n_seg // 2] * 0.08
            z_gain = float(np.clip((mid[2] + 2.4) / 6.5, 0.15, 1.0))
            emitters.append((mid.copy(), np.array([0.16, 0.68, 0.74], np.float32), 0.34 * z_gain))

    # Transverse structural arches (thicker at wall roots, gracefully tapered toward crown)
    for iz in range(len(z_rings)):
        for is_ in range(len(s_grid) - 1):
            r0 = 0.068 if is_ in (0, len(s_grid) - 2) else 0.046
            r1 = 0.068 if (is_ + 1) in (0, len(s_grid) - 1) else 0.046
            add_rib_curve(P_grid[iz, is_], N_grid[iz, is_], P_grid[iz, is_ + 1], N_grid[iz, is_ + 1], r0, r1, n_seg=9, emit_glow=(iz >= 1))

    # Longitudinal + alternating girih diagonal struts (creating a vaulted star-diamond canopy)
    for iz in range(len(z_rings) - 1):
        for is_ in range(len(s_grid)):
            if is_ in (1, 3, 5):
                add_rib_curve(P_grid[iz, is_], N_grid[iz, is_], P_grid[iz + 1, is_], N_grid[iz + 1, is_], 0.044, 0.044, n_seg=9, emit_glow=False)
        for is_ in range(len(s_grid) - 1):
            # Alternating chevron / girih diagonals
            if (iz + is_) % 2 == 0:
                add_rib_curve(P_grid[iz, is_], N_grid[iz, is_], P_grid[iz + 1, is_ + 1], N_grid[iz + 1, is_ + 1], 0.036, 0.036, n_seg=9, emit_glow=(iz >= 1))
            else:
                add_rib_curve(P_grid[iz, is_ + 1], N_grid[iz, is_ + 1], P_grid[iz + 1, is_], N_grid[iz + 1, is_], 0.036, 0.036, n_seg=9, emit_glow=(iz >= 1))

    # Anchor trunks rooting down into the rock walls along the lower side bays
    for iz in range(1, len(z_rings)):
        for side_idx, s_root in ((0, -0.94), (len(s_grid) - 1, 0.94)):
            p_top = P_grid[iz, side_idx]
            p_bot, n_bot = _arch_point(ch, s_root, float(p_top[2]), inset=-0.05)
            p_bot[1] = 0.05
            add_rib_curve(p_top, N_grid[iz, side_idx], p_bot, n_bot, 0.068, 0.095, n_seg=8, emit_glow=False, root_end=True)

    # 2. Single-layer curved SDF Filigree Web panels stretched inside each upper vault bay (4x4 subdivided curved quads!)
    fil_v, fil_n, fil_uv, fil_i = [], [], [], []
    fv_off = 0
    sub_n = 5
    for iz in range(len(z_rings) - 1):
        for is_ in range(len(s_grid) - 1):
            # Keep filigree on ceiling + upper side bays (subdued, never blocking lower sightlines)
            if iz == 0 and is_ in (0, len(s_grid) - 2):
                continue
            p00, p10 = P_grid[iz, is_], P_grid[iz, is_ + 1]
            p01, p11 = P_grid[iz + 1, is_], P_grid[iz + 1, is_ + 1]
            grid_p = []
            for iu in range(sub_n):
                u = iu / (sub_n - 1)
                for iv in range(sub_n):
                    v = iv / (sub_n - 1)
                    pt = ((1 - u) * (1 - v) * p00 + u * (1 - v) * p10 +
                          (1 - u) * v * p01 + u * v * p11)
                    grid_p.append(pt)
            proj_p, proj_n = _project_to_vault_surface(ch, np.asarray(grid_p, np.float32), inset=0.16)
            proj_p = _push_clear_of_rock(proj_p, proj_n, rock_sdf_fn, clearance=0.10)
            # Slight pillowed dome inward along bay center for stereo depth
            for iu in range(sub_n):
                u = iu / (sub_n - 1)
                for iv in range(sub_n):
                    v = iv / (sub_n - 1)
                    idx_loc = iu * sub_n + iv
                    dome = 0.055 * np.sin(u * np.pi) * np.sin(v * np.pi)
                    fil_v.append(proj_p[idx_loc] + proj_n[idx_loc] * dome)
                    fil_n.append(proj_n[idx_loc])
                    fil_uv.append((u, v))
            for iu in range(sub_n - 1):
                for iv in range(sub_n - 1):
                    a = fv_off + iu * sub_n + iv
                    b = a + 1
                    c = a + sub_n
                    d = c + 1
                    fil_i.append((a, b, d))
                    fil_i.append((a, d, c))
            fv_off += sub_n * sub_n

            # Add one subtle warm-cyan emitter at each filigree bay's star center for rock bounce light
            ctr = proj_p[(sub_n * sub_n) // 2] + proj_n[(sub_n * sub_n) // 2] * 0.06
            z_gain = float(np.clip((ctr[2] + 2.2) / 6.0, 0.2, 1.0))
            emitters.append((ctr.copy(), np.array([0.14, 0.62, 0.70], np.float32), 0.28 * z_gain))

    sdf_tex = make_girih_filigree_sdf_texture(res=1024, seed=seed)
    return dict(
        ribs=dict(pos=np.vstack(rib_v), nrm=np.vstack(rib_n), idx=np.vstack(rib_i), col=np.vstack(rib_c)),
        filigree=dict(pos=np.asarray(fil_v, np.float32), nrm=np.asarray(fil_n, np.float32),
                      uv=np.asarray(fil_uv, np.float32), idx=np.asarray(fil_i, np.int32), sdf_tex=sdf_tex),
        emitters=emitters,
    )


def build_muqarnas_ca_ornament(ch, rock_sdf_fn=None, seed: int = 2026) -> dict:
    """Audition 2: 100% opaque recursive Islamic Muqarnas / Cellular-Automata pleated acoustic stalactite baffles.
    Generates tiered, cellular-automata-selected star/polygonal architectural folds descending from the vault
    with recessed warm-amber / deep-teal cove emission inside the stepped flutes.
    """
    rng = np.random.default_rng(seed + 505)
    # 2D cellular automaton on a (14 x 16) vault grid covering z in [-2.2, 5.4], s in [-0.82, 0.82]
    nz, ns = 14, 16
    state = (rng.random((nz, ns)) < 0.48).astype(np.int32)
    # Run 4 generations of a totalistic CA (Life-like / architectural clustering rule B345/S2345)
    for _ in range(4):
        nbr = (ndimage.convolve(state, np.ones((3, 3), np.int32), mode="constant", cval=0) - state)
        state = (((state == 1) & (nbr >= 2) & (nbr <= 5)) | ((state == 0) & (nbr >= 3) & (nbr <= 5))).astype(np.int32)
    # Enforce subtle bilateral symmetry (architectural Islamic vault feel with organic CA variation!)
    state = np.maximum(state, state[:, ::-1])

    z_vals = np.linspace(-2.0, 5.3, nz)
    s_vals = np.linspace(-0.78, 0.78, ns)

    b_v, b_n, b_i, b_c = [], [], [], []
    e_v, e_n, e_i = [], [], []
    bv_off, ev_off = 0, 0
    emitters = []

    def add_prism_cell(center, n_in, tang_u, tang_v, rad, depth, n_sides=5, twist=0.0, col_rgb=(0.20, 0.19, 0.18), add_cove=False):
        nonlocal bv_off, ev_off
        angs = np.linspace(0.0, 2.0 * np.pi, n_sides, endpoint=False) + twist
        # Star-pleated muqarnas profile (alternating outer/inner radii -> crisp pleated acoustic folds!)
        r_prof = np.array([rad if (k % 2 == 0) else rad * 0.68 for k in range(n_sides * 2)], dtype=np.float32)
        angs2 = np.linspace(0.0, 2.0 * np.pi, n_sides * 2, endpoint=False) + twist
        m = len(angs2)

        ring_top = [center + (np.cos(a) * tang_u + np.sin(a) * tang_v) * r_prof[k] - n_in * 0.08 for k, a in enumerate(angs2)]
        ring_mid = [center + (np.cos(a) * tang_u + np.sin(a) * tang_v) * (r_prof[k] * 0.78) + n_in * (depth * 0.62) for k, a in enumerate(angs2)]
        ring_tip = [center + (np.cos(a) * tang_u + np.sin(a) * tang_v) * (r_prof[k] * 0.34) + n_in * depth for k, a in enumerate(angs2)]
        apex = center + n_in * (depth * 1.12)

        # Emit flat-shaded crisp pleated triangles
        def push_tri(p0, p1, p2, c):
            nonlocal bv_off
            fn = np.cross(p1 - p0, p2 - p0)
            fn /= max(np.linalg.norm(fn), 1e-8)
            b_v.extend([p0, p1, p2])
            b_n.extend([fn, fn, fn])
            b_c.extend([c, c, c])
            b_i.append((bv_off, bv_off + 1, bv_off + 2))
            bv_off += 3

        for k in range(m):
            kn = (k + 1) % m
            shade = 0.85 if (k % 2 == 0) else 1.12
            c_face = (col_rgb[0] * shade, col_rgb[1] * shade, col_rgb[2] * shade)
            push_tri(ring_top[k], ring_mid[k], ring_mid[kn], c_face)
            push_tri(ring_top[k], ring_mid[kn], ring_top[kn], c_face)
            push_tri(ring_mid[k], ring_tip[k], ring_tip[kn], c_face)
            push_tri(ring_mid[k], ring_tip[kn], ring_mid[kn], c_face)
            push_tri(ring_tip[k], apex, ring_tip[kn], c_face)

        if add_cove:
            # Subtle recessed glowing ring tucked inside the mid-pleat notch (never glaring directly at viewers!)
            cove_c = center + n_in * (depth * 0.38)
            for k in range(m):
                kn = (k + 1) % m
                p0 = ring_mid[k] * 0.94 + cove_c * 0.06
                p1 = ring_mid[kn] * 0.94 + cove_c * 0.06
                p2 = p1 - n_in * 0.035
                p3 = p0 - n_in * 0.035
                fn = np.cross(p1 - p0, p2 - p0); fn /= max(np.linalg.norm(fn), 1e-8)
                e_v.extend([p0, p1, p2, p3])
                e_n.extend([fn, fn, fn, fn])
                e_i.append((ev_off, ev_off + 1, ev_off + 2))
                e_i.append((ev_off, ev_off + 2, ev_off + 3))
                ev_off += 4

    for iz in range(nz):
        for is_ in range(ns):
            if state[iz, is_] == 0:
                continue
            # Keep lower side walls near floor clear and front screen area calm
            if abs(s_vals[is_]) > 0.68 and iz < 3:
                continue
            p, n_in = _arch_point(ch, float(s_vals[is_]), float(z_vals[iz]), inset=0.08)
            p = _push_clear_of_rock(p[None, :], n_in[None, :], rock_sdf_fn, clearance=0.05)[0]
            if p[1] < 1.35:
                continue
            tu = np.cross(n_in, np.array([0.0, 0.0, 1.0], np.float32))
            if np.linalg.norm(tu) < 1e-4:
                tu = np.cross(n_in, np.array([1.0, 0.0, 0.0], np.float32))
            tu /= np.linalg.norm(tu)
            tv = np.cross(n_in, tu); tv /= np.linalg.norm(tv)

            # Tier depth scales with CA neighborhood density & distance back from screen
            z_gain = float(np.clip((z_vals[iz] + 2.2) / 6.5, 0.25, 1.0))
            rad = 0.28 + 0.14 * z_gain
            depth = (0.18 + 0.26 * z_gain) * (0.8 + 0.4 * ((iz + is_) % 3) / 2.0)
            has_cove = ((iz + is_) % 3 == 0) and (z_vals[iz] > -0.8)
            add_prism_cell(p, n_in, tu, tv, rad, depth, n_sides=5, twist=(iz * 0.314), col_rgb=(0.17, 0.16, 0.155), add_cove=has_cove)
            # Second recursive child tier offset slightly downward/inward
            if z_gain > 0.45 and (iz * 7 + is_) % 2 == 0:
                add_prism_cell(p + n_in * (depth * 0.45), n_in, tu, tv, rad * 0.56, depth * 0.65,
                               n_sides=5, twist=(iz * 0.314 + 0.314), col_rgb=(0.21, 0.19, 0.17), add_cove=False)
            if has_cove:
                emitters.append((p + n_in * (depth * 0.30), np.array([0.78, 0.54, 0.24], np.float32), 0.32 * z_gain))

    return dict(
        baffles=dict(pos=np.asarray(b_v, np.float32), nrm=np.asarray(b_n, np.float32),
                     idx=np.asarray(b_i, np.int32), col=np.asarray(b_c, np.float32)),
        coves=dict(pos=np.asarray(e_v, np.float32), nrm=np.asarray(e_n, np.float32),
                   idx=np.asarray(e_i, np.int32)),
        emitters=emitters,
    )
