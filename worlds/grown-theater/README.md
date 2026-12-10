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

## Theater rock round 1: slanted strata, floor tiles, screen light (2026-12)

Rock and floor only (no ornament, nothing in the rock glows). Generator `build_theater_r1.py`; judging loop `tools/theater-stills.py`.

    uv run worlds/grown-theater/build_theater_r1.py --variant strata --out OUT --workers 8          # cluster job, about 8 min on 8 cores
    uv run worlds/grown-theater/build_theater_r1.py --variant strata --preview --out OUT           # coarse unbaked mesh, about a minute
    tools/theater-stills.py --world OUT/theater_r1_strata.glb --frame film.png --out DIR --energy 1 --assert-light   # on the GPU host, under its GPU lock

Both variants share the floor (0.6 m dark granite tiles, 8 mm grout line with a 5 mm bevel normal map, roughness about 0.5, no clearcoat), a
micro normal tile (0.5 m, tiled in the shader), a 2560 px baked object-space normal/AO/curvature/albedo, about 130k rock triangles, and a
screen light of energy 14 (R3 used 1.0 with a 5 % albedo and a teal baked emissive, which hid the light).

- `strata`: every block tier is tabular, dipped 24 degrees (7 degrees plunge), so the beds read as slanted slabs on every wall and the vault (8A/8B layout).
- `strata-blocks`: the foreground tier is the many-faced rhombohedral blocks; the deeper tiers are the same dipping strata, so a block network shows through the slabs.

Built glbs (23 and 25 MB) are not in git; they sit in `out-r1/` (CACHEDIR.TAG). Known artefacts: vertical texel streaks on a few steep block undersides (UV stretch
in the bake), and black speckle at the light terminator where bake normals are noisy and there is no ambient.

### Pass 2 (2026-12): one fractured shell

`build_theater_r1.py` now builds the rock as the host wall displaced per block (height and tilt) and cut by narrow joints per tier (shallow, deep in places), so nothing floats and
no matrix shows in the gaps. Bake: crisp terraced fine relief, baked normals that stray from the mesh normal blend toward it, a bake-diagnostics block in the stats json, neutral
cool grey albedo, `--res`/`--h` options (a 3584 px bake at 2.5 cm took more than 110 min on 8 cluster cores and did not finish; it needs a split bake or a faster field evaluator).
Unverified on a full bake: the speckle/streak fix and the micro look; the unbaked macro preview (`--preview`) is the only checked output.
