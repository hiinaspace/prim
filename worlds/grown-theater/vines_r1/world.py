"""Write one PRIM_world glb: the rock section (its own emissive replaced by the baked vine light), the dark granite floor, the screen,
and a variety's vine meshes. Textures of the rock are the R3 cave's atlas (the section uses a part of it)."""
import json
from pathlib import Path
import numpy as np
from vinelib import img, load_rock  # noqa
from glb3_out import Glb3


ROCK_MARKUP = {"shader": "rock_fracture", "normal_space": "object", "macro_normal_scale": 1.0, "micro_normal_strength": 0.48,
               "micro_scale": 14.0, "ao_strength": 0.92, "ao_light_affect": 0.84, "edge_sheen": 0.10, "baked_light_strength": 1.0}


def srgb(x):
    return np.clip(np.asarray(x, np.float32), 0, 1) ** (1 / 2.2)


def write_world(path, rock, sec, emis_linear, parts, focus, name="vines", render=None, grey=True):
    """parts: list of dict(name, pos, nrm, uv, idx, pal=(albedo_arr, emis_arr), emis_factor, rough, alpha=None, extra_tex={...})"""
    from build_swatches import make_granite_floor
    g = Glb3(generator="prim-vines-r1")
    fl_mesh, fl_alb, fl_orm = make_granite_floor(seed=2031, res=1024)
    fl_mesh["pos"] = np.array([[-6.5, 0.0, -6.30], [-6.5, 0.0, 6.90], [7.5, 0.0, 6.90], [7.5, 0.0, -6.30]], dtype=np.float32)
    m_floor = g.material("Floor", base_tex=g.texture(fl_alb, "jpg", 90), orm_tex=g.texture(fl_orm, "jpg", 90), rough=1.0, metal=0.0)
    g.mats[m_floor]["extensions"] = {"KHR_materials_clearcoat": {"clearcoatFactor": 1.0, "clearcoatRoughnessFactor": 0.03}}
    t = rock["tex"]
    e8 = (srgb(emis_linear) * 255 + 0.5).astype(np.uint8)
    render = sec if render is None else render
    alb = img(t["alb"])
    if grey:  # neutral dark grey rock like the room's: keep the albedo's luminance, drop the hue
        lum = alb.astype(np.float32) @ np.array([0.3, 0.59, 0.11], np.float32)
        alb = np.clip(np.stack([lum * 0.80, lum * 0.82, lum * 0.86], -1), 0, 255).astype(np.uint8)
    m_rock = g.material("TheaterRock", base_tex=g.texture(alb, "jpg", 90), normal_tex=g.texture(img(t["nrm"]), "png"),
                        orm_tex=g.texture(img(t["orm"]), "jpg", 90), rough=1.0, metal=0.0, emis_tex=g.texture(e8, "jpg", 92), emis_factor=(1, 1, 1))
    g.markup = {"Floor": {"clearcoat": 1.0, "clearcoat_roughness": 0.03}, "TheaterRock": dict(ROCK_MARKUP)}
    mesh_nodes = [("TheaterRock", g.mesh("TheaterRock", render["pos"], render["nrm"], render["idx"].astype(np.int32), m_rock, uv=render["uv"])),
                  ("Floor", g.mesh("Floor", fl_mesh["pos"], fl_mesh["nrm"], fl_mesh["idx"], m_floor, uv=fl_mesh["uv"]))]
    g.build(mesh_nodes, screen_light={"energy": 1.0, "range": 14.0}, ssr=True, ambient=(0.24, 0.24, 0.27), ambient_energy=0.16)
    vine_tris = 0
    tex_bytes = 0
    for p in parts:
        a_arr, e_arr = p["pal"]
        mat = g.material(p["name"], base_tex=g.texture(a_arr, "png"), rough=p.get("rough", 0.6), metal=0.0,
                         emis_tex=g.texture(e_arr, "png"), emis_factor=p.get("emis_factor", (1, 1, 1)), double=p.get("double", True))
        if p.get("alpha"):
            g.mats[mat]["alphaMode"] = "MASK"; g.mats[mat]["alphaCutoff"] = p["alpha"]
        if p.get("extra"):
            ex = p["extra"]
            pbr = g.mats[mat]["pbrMetallicRoughness"]
            if "albedo" in ex:
                pbr["baseColorTexture"] = {"index": g.texture(ex["albedo"], ex.get("albedo_kind", "png"))}
            if "emis" in ex:
                g.mats[mat]["emissiveTexture"] = {"index": g.texture(ex["emis"], "png")}
            if "normal" in ex:
                g.mats[mat]["normalTexture"] = {"index": g.texture(ex["normal"], "png"), "scale": p.get("normal_scale", 1.0)}
        mi = g.mesh(p["name"], p["pos"], p["nrm"], np.asarray(p["idx"], np.int32), mat, uv=p["uv"])
        g.root.append(g.node(p["name"], mesh=mi))
        vine_tris += len(p["idx"])
    total = g.write(path, name)
    Path(str(path) + ".focus.json").write_text(json.dumps(focus, indent=1))
    return dict(bytes=total, vine_tris=vine_tris, rock_tris=len(render["idx"]), image_bytes=g.image_bytes)
