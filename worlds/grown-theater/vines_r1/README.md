# Theater vine auditions r1

Four "computationally grown biodigital" varieties on one rock wall section cut from the R3 cave
(`SECTION_BOX` in `vinelib.py`). Rock emissive is off; each variety's glow is baked onto the rock's
emissive texture (`vinelib.bake_light`, no occlusion test). No built glbs in git.

Build (deterministic, uv inline deps; v3 takes ~4 min, heavy work belongs on cc-job with `--net world`):

    uv run worlds/grown-theater/vines_r1/build_vines.py --rock <R3 rock glb> --variety v1 --out out/v1.glb

Stills (room ~4 m, close 0.5 m, mid) through the real Godot client on the GPU host:

    python3 tools/grown-stills.py --mode vinestills --world <v>.glb --client client --bundle <prim-try build> --out <dir>

(`vine_stills.gd` is the harness; it reads `<glb>.focus.json`.)

- v1_venation: space-colonization venation (Runions 2005) hugging the rock; tapered tubes, 3-5 cm leaves; teal glow.
- v2_frills: differential growth of closed loops on the surface, snapshots drawn as leaning fins; amber rosettes.
- v3_turing: Gray-Scott reaction-diffusion run in an xatlas atlas of an offset wall overlay; alpha-cut
  albedo + normal + emissive maps (3 x 2048^2); magenta glow.
- v4_fronds: L-system pinnate fronds with a fiddlehead crozier, three orders of pinnae/pinnules; blue glow.

## Pass 2 (2026-12-10)

Substrate: the whole R3 cave is rendered (grey rock, floor, screen), ornament is built only on the part of the left wall and ceiling that the
seat in `common.py` (SEAT/LOOK) sees. Film frame on the screen is a cool grey-blue now, not orange.

- v4b_fronds: 36 fronds in 9 clusters of mixed age (fiddlehead, half-unfurled, open; bi- and tripinnate), curved tapered ribbons, glow only on
  midribs and tips, baked halo on the rock.
- v3b_lichen: reaction-diffusion colonies on the rock faces (xatlas charts bound the growth), normal-mapped crust relief, pale grey-green,
  thin teal growing edge and sparse cells only.
- v5_combined: v3b with v4b clusters seeded in the lichen.

    uv run worlds/grown-theater/vines_r1/build_vines.py --rock theater_r3_cave.glb --variety v4b|v3b|v5 --out OUT [--peak 0.14 for v3b, 0.3 and --gain 1.2 for v5, --gain 1.3 for v4b]

`substrate_preview.py` builds the bare room for choosing the views. v1 and v2 are kept as pass-1 code only.
