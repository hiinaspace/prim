# PRIM_world: the world markup (v1, provisional)

A Prim world is a plain glTF 2.0 file (`.glb` or `.gltf`) plus one extension, `PRIM_world`,
that says which nodes are the screen, the speakers and the spawn point. The loader is
`client/world/prim_world.gd`; the shipped default is `client/room/greybox.glb` (made by `tools/make-greybox-world.py`). This is
S's provisional choice (2026-11-18) and is meant to be cheap to change.

Coordinates are glTF's: metres, +Y up, the screen faces +Z (a Godot `QuadMesh` does too).

## Fields

On the **glTF root** (`extensions.PRIM_world`):

| field | type | meaning |
| --- | --- | --- |
| `version` | int | `1`. Anything else loads with a warning. |
| `environment.sky_horizon`, `.ground_horizon` | `[r,g,b]` | procedural sky colours |
| `environment.tonemap` | string | `linear`, `reinhard`, `filmic`, `aces`, `agx` |
| `environment.glow` | bool | bloom on or off |
| `environment.ambient` | `[r,g,b]` | optional: a flat ambient light colour instead of the sky's (a closed room wants this; the default sky tints ambient blue) |
| `environment.ambient_energy` | number | with `ambient`; default 1 |
| `environment.shadows` | bool | realtime shadows from directional lights; default `true` (glTF has no flag) |
| `environment.ssr` | bool | optional, default `false`: screen-space reflections (Forward+ only; costs GPU time) so a glossy floor can mirror the screen |
| `scale_marks` | object | optional: the client draws metre labels (`x`, `z`: `[min,max]` along the floor axes; `heights`: list of metres up the wall at `wall_x`) |

On a **node** (`nodes[i].extensions.PRIM_world`), one `role` per node:

| role | extra fields | meaning |
| --- | --- | --- |
| `screen` | `width`, `height` (m); optional `light`: `{energy, range}` | the video surface; its mesh gets the picture; one per world. With `light`, the loader adds an `AreaLight3D` the size of the screen facing the room, and the video drives its `area_texture`, so the film lights the room |
| `speaker` | `channel`: `left` or `right` | where that channel's audio is placed |
| `spawn` | none | where a joining member starts; the node's -Z is the way they face |
| `video_panel` | optional `width` (m, default 2.0) | where the video control panel (client/media/video_panel, docs/VIDEO_PANEL.md) hangs: the node is the centre of the panel, its +Z faces the people using it. One per world. A world with a screen and no marker gets the panel behind the audience, facing the screen |

Lights use `KHR_lights_punctual`, materials use core glTF plus `KHR_materials_unlit` and
`KHR_materials_emissive_strength`; nothing Prim-specific is needed for them.

## Materials markup (optional, provisional)

glTF has one UV scale per texture slot and no detail layer. A world that wants a low-frequency atlas (strata, colour, baked AO) plus a small
tiling micro-detail set puts the micro normal in `normalTexture` with `texCoord: 1` (TEXCOORD_1 holds tile-space UVs, wrap repeat), so a plain glTF
viewer already shows it, and adds `PRIM_world.materials` on the glTF root to say what Godot should do with it. Keys are glTF material names:

| field | meaning |
| --- | --- |
| `detail.uv` | which UV set the detail layer reads: `1` (TEXCOORD_1, default) or `0` |
| `detail.normal` | `"normalTexture"`: the material's glTF normal texture becomes the detail normal and the main normal map is removed (Godot reads `normalTexture` on UV0, which is wrong for a TEXCOORD_1 tile); or a glTF texture index |
| `detail.albedo` | glTF texture index of a detail albedo (a texture no material slot uses; sRGB) |
| `detail.blend` | `mul` (default), `mix`, `add`, `sub`: how the detail albedo combines |
| `albedo_gain` | multiplies the linear albedo colour (offsets the darkening of a multiplied detail albedo) |
| `clearcoat`, `clearcoat_roughness` | StandardMaterial3D clearcoat |

Everything maps onto built-in `StandardMaterial3D` properties (detail layer, clearcoat); there are no shaders. A material named here that no
mesh uses is reported in `placement.warnings`. Without the markup the glTF loads as plain PBR (Godot warns that it ignores the normal texture's second UV set).
Textures in the detail layer get mipmaps on load. Test: `world/tests/run_material_markup.gd`.

## Example

```json
{
  "extensionsUsed": ["PRIM_world"],
  "extensions": {"PRIM_world": {"version": 1,
    "environment": {"sky_horizon": [0.66, 0.67, 0.69], "tonemap": "filmic", "glow": true}}},
  "nodes": [
    {"name": "Screen", "mesh": 0, "translation": [0, 1.15, -2],
     "children": [1, 2],
     "extensions": {"PRIM_world": {"role": "screen", "width": 3.555, "height": 2.0}}},
    {"name": "LeftSpeaker", "translation": [-2, 0, 0],
     "extensions": {"PRIM_world": {"role": "speaker", "channel": "left"}}},
    {"name": "RightSpeaker", "translation": [2, 0, 0],
     "extensions": {"PRIM_world": {"role": "speaker", "channel": "right"}}},
    {"name": "Spawn", "extensions": {"PRIM_world": {"role": "spawn"}}}
  ]
}
```

## Loader behaviour

`PrimWorld.load_file(path)` returns `{root, placement}`. `placement` has `screen`
(`path`, `pos`, `normal`, `size`), `speakers` (`path`, `channel`, `pos`), `spawn`
(`path`, `pos`, `yaw`), `environment`, and `warnings` (missing screen, missing spawn,
fewer than two speakers, unknown role, second screen or spawn, wrong version). Positions
are relative to the loaded root. The loader adds the nodes to groups `prim_screen`,
`prim_speaker`, `prim_spawn`, builds a `WorldEnvironment` from `environment`, and turns
shadows on for directional lights (glTF has no shadow flag). It does not validate sizes,
triangle counts or textures yet.

The screen's mesh needs texture coordinates (`TEXCOORD_0`): without them every pixel samples the film at one
point and the screen shows a single flat colour. The loader copes: a screen mesh with no UVs is mapped over its
local XY extent (left to right, bottom to top, the film upright) and a warning says so. Authoring the UVs is
still better.

Albedo textures get mipmaps and anisotropic filtering on load, so thin lines fade with distance
instead of shimmering.

## The default room: greybox.glb

A closed grey box, 8 m wide (X -4..4), 12 m deep (Z -6..6), 3.6 m high. Nothing in it but what the
test `world/tests/run_greybox.gd` lists. The origin is the spawn point (floor level, facing -Z),
in the middle of the room; the screen is 4.0 x 2.25 m (16:9) on the -Z wall with its centre 1.8 m up.
From the spawn that is 5.95 m away and fills 37 degrees of view (53 degrees from 4 m, 31 degrees from the
back wall); the top edge sits about 12 degrees above eye level. The two speakers are plain dark boxes
3 m either side of the screen's centre. Standing room: the middle 6 x 6 m of floor is clear.

Lighting is one flat ambient colour plus one directional light, no realtime shadows (cheap in a
headset). The screen is unlit, so it is the brightest thing in the room whenever the film has white in
it; a very dark film is dimmer than the walls, which is what a later dim-room setting is for
(`environment.ambient_energy` and the light's intensity in the file).

### Reading scale from a screenshot

- The floor is a 1 m grid: thin faint lines every 10 cm, a darker line at every whole metre. The walls
  carry the same grid, fainter, with the lines at whole metres up from the floor.
- Two coloured lines cross at the origin: red along X (right of the screen is +X), blue along Z (toward the
  screen is -Z). The pale plate is the origin and the pale triangle points at the screen.
- Text lies flat on the floor along those lines: `x=2` is 2 m to the right of the origin, `z=-3` is 3 m
  toward the screen. `y=1`, `y=2`, `y=3` are heights up the left wall. Floor text is upright for someone
  facing the screen. `PRIM_SCALE_MARKS=0` hides it.
- To measure: pick two grid lines in the image, count metre lines between them, and divide pixels by
  metres at that depth (scale shrinks with distance: measure near the thing you care about).
- Stills of the whole room: `tools/test-greybox-stills.py` (private headless sway; see its header) writes
  `spawn.png`, `corner.png`, `topdown.png`, `avatars.png` and `greybox.json` with the measurements.

### Is the room a world file?

Yes: `room_view.gd` loads `res://room/greybox.glb` through `PrimWorld.load_file`, the same call any
other world would use. There is no world list, picker, download or `user://` path yet.

## Tests

    godot --headless --path client --script res://world/tests/run_golden.gd      # markup in, placement out
    godot --headless --path client --script res://world/tests/run_screen_uv.gd   # a screen quad with no UVs gets them
    godot --headless --path client --script res://world/tests/run_greybox.gd     # the default room holds only what it should
    godot --path client --script res://world/tests/render_probe.gd -- --world res://room/greybox.glb --out frame.png
    tools/make-greybox-world.py                                                  # re-make greybox.glb
