#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Build the multi-archetype fractured-rock swatch PRIM_world .glb (`rock_swatches.glb`).

Contains:
  - All 5 Paris 2020 archetypes amplified onto the theater wall + vault swatch:
      Swatch_rhombohedral, Swatch_tabular, Swatch_polyhedral, Swatch_equidimensional, Swatch_stratified
  - Accepted Iteration-8 dark polished granite floor with clearcoat (no veins, screen reflection)
  - Dark theater shell backdrop + Screen with AreaLight3D (`PRIM_world` markup)
  - Stripped of old Iteration-5 rib tubes and surface glow wires for clean rock evaluation.
"""
import argparse, json, os, sys, time
from multiprocessing import Pool
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from glb3_out import Glb3, X0, X1, Z0, Z1, H
import rock_bake as rb

ARCHETYPES = ["rhombohedral", "tabular", "polyhedral", "equidimensional", "stratified"]


def _build_one_archetype(args) -> tuple[str, dict, dict, float]:
    arch, seed, tris, tex_res = args
    t0 = time.time()
    fld = rb.AmplifiedRockField(arch, seed=seed)
    msh = rb.extract_lowpoly_wall(fld, h=0.020, target_tris=tris)
    maps = rb.bake_high_to_low_maps(fld, msh, res=tex_res)
    dt = round(time.time() - t0, 1)
    return arch, msh, maps, dt


def make_granite_floor(seed: int = 808, res: int = 512) -> tuple[dict, np.ndarray, np.ndarray]:
    """Accepted dark polished granite tile floor (no veins, subtle slab tone + fine mineral speckle, low roughness + clearcoat)."""
    rng = np.random.default_rng(seed)
    # Single quad covering theater floor X0..X1, Z0..Z1 with planar UVs
    pos = np.array([[X0, 0.0, Z0], [X0, 0.0, Z1], [X1, 0.0, Z1], [X1, 0.0, Z0]], dtype=np.float32)
    nrm = np.array([[0.0, 1.0, 0.0]] * 4, dtype=np.float32)
    uv = np.array([[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]], dtype=np.float32)
    idx = np.array([[0, 1, 2], [0, 2, 3]], dtype=np.int32)

    yy, xx = np.meshgrid(np.linspace(0.0, 12.0, res, endpoint=False), np.linspace(0.0, 8.0, res, endpoint=False), indexing="ij")
    # Running-bond 1.2 x 0.6 m dark granite slabs
    row = np.floor(yy / 0.6).astype(np.int32)
    col = np.floor((xx + 0.6 * (row % 2)) / 1.2).astype(np.int32)
    slab_hash = ((row * 73856093) ^ (col * 19349663)) & 0xFFFF
    slab_tone = 0.88 + 0.22 * ((slab_hash % 257) / 256.0)

    # Subtle tile joint grooves (3 mm dark seam)
    fy = np.abs((yy / 0.6) - np.round(yy / 0.6)) * 0.6
    fx = np.abs(((xx + 0.6 * (row % 2)) / 1.2) - np.round((xx + 0.6 * (row % 2)) / 1.2)) * 1.2
    joint = (fy < 0.006) | (fx < 0.006)

    speckle = rng.uniform(-0.012, 0.015, size=(res, res))
    # Dark granite sRGB ~ 26..41 / 255 (matches Iteration 8 check max <= 43/255)
    val = np.clip((0.115 * slab_tone + speckle) * np.where(joint, 0.55, 1.0), 0.04, 0.16)
    alb = np.stack([val * 0.96, val * 0.98, val * 1.03], axis=-1)
    alb_u8 = np.clip(alb * 255.0 + 0.5, 0, 42).astype(np.uint8)

    rough = np.clip(0.075 + 0.035 * ((slab_hash % 113) / 112.0) + rng.uniform(-0.008, 0.008, size=(res, res)), 0.05, 0.14)
    rough = np.where(joint, 0.45, rough)
    orm = np.stack([np.where(joint, 0.6, 1.0), rough, np.zeros_like(rough)], axis=-1)
    orm_u8 = np.clip(orm * 255.0 + 0.5, 0, 255).astype(np.uint8)

    return dict(pos=pos, nrm=nrm, uv=uv, idx=idx), alb_u8, orm_u8


def add_room_shell_enclosure(g: Glb3) -> list[tuple[str, int]]:
    """Calm dark enclosing theater walls/ceiling so ambient & screen light match the closed 8x12x3.6m cinema."""
    mat = g.material("CalmEnclosure", base_factor=(0.018, 0.017, 0.019), rough=0.88, metal=0.0)
    quads = [
        # Screen front wall (inward +Z)
        ("WallFront", [(X0, 0, Z0), (X1, 0, Z0), (X1, H, Z0), (X0, H, Z0)]),
        # Back wall (inward -Z)
        ("WallBack", [(X1, 0, Z1), (X0, 0, Z1), (X0, H, Z1), (X1, H, Z1)]),
        # Right wall (inward -X)
        ("WallRight", [(X1, 0, Z0), (X1, 0, Z1), (X1, H, Z1), (X1, H, Z0)]),
        # Left wall calm extensions outside the [-2.5, +2.3] swatch window (inward +X at X0=-4.05)
        ("WallLeftFront", [(X0, 0, Z0), (-3.45, 0, -2.48), (-3.45, H, -2.48), (X0, H, Z0)]),
        ("WallLeftBack", [(-3.45, 0, 2.28), (X0, 0, Z1), (X0, H, Z1), (-3.45, H, 2.28)]),
        # Ceiling (inward -Y)
        ("Ceiling", [(X0, H, Z0), (X1, H, Z0), (X1, H, Z1), (X0, H, Z1)]),
    ]
    nodes = []
    for nm, corners in quads:
        nodes.append((nm, g.quad(nm, corners, mat)))
    return nodes


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent / "swatches"))
    ap.add_argument("--archetypes", default=",".join(ARCHETYPES))
    ap.add_argument("--tris", type=int, default=14500, help="Low-poly triangle budget per 4.8m wall swatch")
    ap.add_argument("--res", type=int, default=1024, help="UV1 baked map resolution per swatch")
    ap.add_argument("--seed", type=int, default=2026)
    ap.add_argument("--workers", type=int, default=int(os.environ.get("CC_JOB_CPU", "3")))
    a = ap.parse_args()

    out_dir = Path(a.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")

    archs = [s.strip() for s in a.archetypes.split(",") if s.strip()]
    t_start = time.time()
    jobs = [(arch, a.seed + idx * 37, a.tris, a.res) for idx, arch in enumerate(archs)]

    n_workers = max(1, min(a.workers, len(jobs)))
    print(f"Building {len(jobs)} rock swatches with {n_workers} worker(s)...")
    if n_workers > 1:
        with Pool(n_workers) as pool:
            results = pool.map(_build_one_archetype, jobs)
    else:
        results = [_build_one_archetype(jb) for jb in jobs]

    g = Glb3(generator="prim-grown-theater-rock-swatches-r1")
    markup: dict[str, dict] = {}
    mesh_nodes: list[tuple[str, int]] = []

    # 1. Floor (accepted dark granite with clearcoat)
    fl_mesh, fl_alb, fl_orm = make_granite_floor(seed=a.seed + 5)
    t_fl_alb = g.texture(fl_alb, kind="jpg", quality=90)
    t_fl_orm = g.texture(fl_orm, kind="jpg", quality=90)
    m_floor = g.material("Floor", base_tex=t_fl_alb, orm_tex=t_fl_orm, rough=1.0, metal=0.0)
    g.mats[m_floor]["extensions"] = {"KHR_materials_clearcoat": {"clearcoatFactor": 1.0, "clearcoatRoughnessFactor": 0.03}}
    markup["Floor"] = {"clearcoat": 1.0, "clearcoat_roughness": 0.03}
    mesh_nodes.append(("Floor", g.mesh("Floor", fl_mesh["pos"], fl_mesh["nrm"], fl_mesh["idx"], m_floor, uv=fl_mesh["uv"])))

    # 2. Calm theater enclosure
    mesh_nodes.extend(add_room_shell_enclosure(g))

    # 3. Each rock swatch as its own toggleable node + ShaderMaterial markup (with standard PBR fallback in glTF!)
    stats_per_arch = {}
    for arch, msh, maps, dt in results:
        mat_name = f"Rock_{arch}"
        # Store normal map as PNG (lossless, zero JPEG block artifacts on crisp cleavage creases!), albedo/ORM as high-q 4:4:4 JPEG
        t_alb = g.texture(maps["albedo"], kind="jpg", quality=92)
        t_nrm = g.texture(maps["normal"], kind="png")
        t_orm = g.texture(maps["orm"], kind="jpg", quality=92)
        mat_i = g.material(mat_name, base_tex=t_alb, normal_tex=t_nrm, normal_scale=1.0, orm_tex=t_orm, rough=1.0, metal=0.0)
        markup[mat_name] = {
            "shader": "rock_fracture",
            "macro_normal_scale": 1.18,
            "micro_normal_strength": 0.56,
            "micro_scale": 19.0,
            "ao_strength": 0.94,
            "ao_light_affect": 0.84,
            "edge_sheen": 0.16,
        }
        node_name = f"Swatch_{arch}"
        mesh_i = g.mesh(node_name, msh["pos"], msh["nrm"], msh["idx"], mat_i, uv=msh["uv"], tan=msh["tan"])
        mesh_nodes.append((node_name, mesh_i))
        stats_per_arch[arch] = {
            "blocks": msh["blocks"],
            "raw_tris": msh["raw_tris"],
            "lowpoly_tris": int(len(msh["idx"])),
            "uv_verts": int(len(msh["pos"])),
            "uv_coverage": round(maps["coverage"], 3),
            "ao_mean": round(maps["ao_mean"], 3),
            "curv_std": round(maps["curv_std"], 3),
            "seconds": dt,
        }
        # Save diagnostic normal/ORM crops for quick inspection
        from PIL import Image
        Image.fromarray(maps["normal"]).save(out_dir / f"diag_{arch}_normal.png")
        Image.fromarray(maps["orm"]).save(out_dir / f"diag_{arch}_orm.png")

    g.markup = markup
    g.build(mesh_nodes, screen_light={"energy": 1.0, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.18)
    glb_path = out_dir / "rock_swatches.glb"
    total_bytes = g.write(glb_path, "GrownTheaterRockSwatches")

    summary = {
        "glb_path": str(glb_path),
        "glb_bytes": total_bytes,
        "glb_mb": round(total_bytes / (1024 * 1024), 2),
        "image_bytes": g.image_bytes,
        "total_seconds": round(time.time() - t_start, 1),
        "archetypes": stats_per_arch,
    }
    (out_dir / "swatch_stats.json").write_text(json.dumps(summary, indent=2))
    print(f"Wrote {glb_path} ({summary['glb_mb']} MB) in {summary['total_seconds']}s")


if __name__ == "__main__":
    main()
