# Wearing your own avatar (AV2)

The client can wear an avatar file that lives outside the repository. Nothing here ships an avatar: purchased
or private avatars stay on your machine, never in the tree, a bundle or a package.

    PRIM_AVATAR=/path/to/avatar-folder-or-file.vrm  prim ...        # or {"path": "..."} in local_avatar.json
    PRIM_AVATAR_REMOTE=same                                          # builds with a debug native library only: draw the other windows' members with it

With nothing set, Prim uses its default avatars folder, created empty (with a README.txt) the first time it starts:
`$XDG_DATA_HOME/prim/avatars` (default `~/.local/share/prim/avatars`) on Linux, `%LOCALAPPDATA%\prim\avatars` on Windows.
Drop a VRM there (one folder per avatar when it has sidecar files) and it shows up on the Avatars page; "Open folder" on
that page opens it in the file manager, and the page shows its path. The order is `$PRIM_AVATAR`, then `local_avatar.json`,
then this folder. Worlds work the same way in `.../prim/worlds` (also listed: `$PRIM_WORLDS_DIR` and the older
`<config>/prim/worlds`). Downloaded avatars will be cached under `$XDG_CACHE_HOME/prim/avatars/blobs`
(`%LOCALAPPDATA%\prim\cache\avatars\blobs` on Windows), tagged with a `CACHEDIR.TAG`.

The path is a `.vrm` file, a folder holding one, or (for the menu's Avatars page) a folder of avatars. Optional files beside the VRM:

- `<name>.prim.json` (or `prim.json`): the lilToon material sidecar from the avatar exporter. With it the avatar gets
  liltoon-godot toon materials and its own eye point. Texture paths inside it are relative to its folder (`tex/`).
- Without a sidecar the VRM's own materials and eye bones are used.

Sanity limits, for accidents and not a security boundary: the sidecar at most 4 MiB and well formed (a malformed
or surplus material, beyond 512, is skipped and counted, not fatal); textures are PNG, JPEG, WebP or TGA, each at
most 128 MiB and 8192 px a side, 256 of them and 2 GiB decoded together (BMP, DDS, KTX, EXR, HDR and SVG are
skipped: rare for avatars, and their decoders size buffers from header fields); every texture path must stay inside
the avatar folder (no `..`, absolute paths or symbolic links); the `.vrm` itself at most 512 MiB with a JSON chunk of at most 16 MiB, 256 images, 512 materials and 16384 nodes; the `.vrm` and sidecar must be regular files, not
links. A rig with a zero-length limb segment, a non-finite or absurd bone or eye position, or an unusable eye or
hips height is refused. The owner is told, by counts and fixed reasons, what was skipped or refused, and the sample
avatar is worn if the avatar as a whole cannot be. A deliberately hostile file can still make the engine's decoders
allocate a lot, so avatars from other people must not go through this loader.
Notices and warnings never name your folder, files or materials.

What peers receive: the existing body datagram carries a scale and hips offset in the sample avatar's terms (the
scale it would need for your tracked eye height) and her hips offset: your hips' movement from your own standing
hips, as a fraction of your rest hip height, applied to her rest hips. A peer drawing the sample avatar shows you at
the right size, standing on the floor, crouching as much as you do. Rotations are your rig's own.

Problems (file missing, not a VRM, no humanoid bones, too large) are printed, shown for a few seconds in front of the
owner, and the sample avatar is worn instead.

Until avatars travel (AV3), only you see your avatar: another client without the file draws you as the sample avatar.
With `PRIM_AVATAR_REMOTE=same` a second window on the same machine draws everyone with the same file.

`tools/test-avatar-rig.py` checks how an avatar maps onto the body solver, headless, no headset
(`--avatar PATH` for a local one); `tools/test-avatar-local.py` checks the limits above with generated fixtures.

## The Avatars page

With PRIM_AVATAR (or `local_avatar.json`) naming a folder of avatars, the menu's Avatars page lists the built-in sample avatar
first and then every `.vrm` in that folder and every `.vrm` directly inside each of its sub-folders (one level; nothing
deeper; links are skipped; at most 200). A loose `<name>.vrm` takes `<name>.prim.json` beside it; an avatar in its own folder
takes the sidecar the single-avatar rules above find. Listing reads names and file sizes only: no avatar is parsed or loaded
until you pick it. Names are the file or folder name cleaned for display (printable characters, at most 40); an empty or
missing folder shows only the sample avatar and a one-line hint about where avatars go.

Picking an entry (not wearing it yet) loads it on a worker thread under every limit above and shows it on a slowly turning
pedestal beside the menu (a panel on the desktop, a quad next to the menu panel in the headset). The pedestal's picture is
drawn by a camera of its own in a world of its own and exists only while the page is open. "Wear this avatar" swaps your
body in place at your eye height, using what the preview already loaded. A refused avatar (too big, not a VRM, a rig the
body cannot use) shows the loader's fixed reason and your current avatar stays on. The avatar you wear is remembered per
profile (`prim-avatar.json` beside `prim-menu.json`) and worn at the next start; one that has gone from the folder, or no
longer loads, gives the sample avatar and a notice. Nothing about this travels to peers.

`tools/test-avatars.py` is the headless oracle for the page (generated fixtures, faults that turn each check red);
`tools/test-avatars-shots.py` renders the pictures and checks the turntable's own image.
