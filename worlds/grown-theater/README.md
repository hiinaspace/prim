# grown-theater: ribs grown on an icosahedral quasicrystal

Exploration (2026-12), not a finished world: plain grey ribs in the default 8 x 12 x 3.6 m room, to judge whether procedural
geometry has the quality the mood pictures promise. No rock, lichen, materials or wet floor.

    cd worlds/grown-theater
    ./grow.py --all --outdir glb              # all variants (about 25 s in total), deterministic from each variant's seed
    ./grow.py --variant F-hybrid --outdir glb --set smooth=0.5   # one variant with an override (key=json)
    ./grow.py --checks                        # quasicrystal construction checks (output saved in glb/quasicrystal-checks.txt)
    blender -b -P render.py -- glb/F-hybrid.glb outdir F-hybrid --samples 48 --res 1280x720   # Cycles stills, 4 views
    ./sheet.py outdir review-dir              # size-capped webp plus contact sheets

Open one in the client (local dev option, falls back to the default room with a message if the file is absent or invalid):

    PRIM_WORLD=$PWD/worlds/grown-theater/glb/F-hybrid.glb ./run.sh --desktop      # run.sh appends its own `--`, so use the env var there
    godot --path project -- --desktop --world /abs/path/F-hybrid.glb                  # or the flag, as a Godot user arg

Files: `quasicrystal.py` (cut-and-project scaffold and checks), `grow.py` (fields, growth, cellular automaton, thickness, tubes,
variants), `glb_out.py` (the PRIM_world room plus the rib mesh), `render.py`, `sheet.py`. `glb/*.glb` are the generated variants
(each under 2 MB); `glb/*.json` hold each variant's parameters, triangle counts and constraint checks. Python deps are numpy and scipy
(`uv run` reads them from the script header). No third-party meshes or textures.

## Iteration 2: chamber first (2026-12)

Rock chamber (part theater, part cave) with the ribs regrown on it. Plain screen wall, no growth within about 1.2 m of the screen.

    uv run worlds/grown-theater/grow2.py --all --outdir glb2     # T1-T4 (run on cc-job: needs numpy/scipy/skimage, about 10-100 s each)
    tools/grown-stills.py                                        # headless client stills on sayu (client/world/tests/world_stills.gd)
    uv run worlds/grown-theater/sheet2.py                        # webp plus labelled 0-sheet.jpg

Files: `chamber.py` (cavity field, meso warp, joint-set fracture, meshing), `grow2.py` (growth on the chamber, optional leaf layer, variants,
checks). `glb2/` holds T1-T3 glbs (each under 5 MB) and all four json; T4 (leaves, 5.4 MB) is regenerable with `grow2.py --variant T4-mixed-half-leaves`.

    PRIM_WORLD=$PWD/worlds/grown-theater/glb2/T3-cave-sparse.glb ./run.sh --desktop

Limits: the world loader has no collision support, and the desktop mover and VR origin have no floor lookup, so the stepped or ramped floor is visual only.
