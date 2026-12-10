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
