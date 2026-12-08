# Wearing your own avatar (AV2)

The client can wear an avatar file that lives outside the repository. Nothing here ships an avatar: purchased
or private avatars stay on your machine, never in the tree, a bundle or a package.

    PRIM_AVATAR=/path/to/avatar-folder-or-file.vrm  prim ...        # or {"path": "..."} in local_avatar.json
    PRIM_AVATAR_REMOTE=same                                          # debug builds only: draw the other windows' members with it

The path is a `.vrm` file or a folder holding one. Optional files beside the VRM:

- `<name>.prim.json` (or `prim.json`): the lilToon material sidecar from the avatar exporter. With it the avatar gets
  liltoon-godot toon materials and its own eye point. Texture paths inside it are relative to its folder (`tex/`).
- Without a sidecar the VRM's own materials and eye bones are used.

Limits (a folder is not trusted): the sidecar at most 1 MiB and well formed; textures PNG or JPEG only, each at most
32 MiB and 4096 px a side, 64 of them and about 384 MiB decoded together; every texture path must stay inside the avatar
folder (no `..`, absolute paths or symbolic links), and the `.vrm` and sidecar must be regular files, not links. A rig
with a zero-length limb segment or an unusable eye height is refused. Any of these falls back to the sample avatar.
Notices and warnings never name your folder, files or materials.

What peers receive: the existing body datagram carries a scale and hips offset in the sample avatar's terms (the
scale it would need for your tracked eye height), whatever rig you wear, so a peer drawing the sample avatar shows you
at the right size. Rotations are your rig's own.

Problems (file missing, not a VRM, no humanoid bones, too large) are printed, shown for a few seconds in front of the
owner, and the sample avatar is worn instead.

Until avatars travel (AV3), only you see your avatar: another client without the file draws you as the sample avatar.
With `PRIM_AVATAR_REMOTE=same` a second window on the same machine draws everyone with the same file.

`tools/test-avatar-rig.py` checks how an avatar maps onto the body solver, headless, no headset
(`--avatar PATH` for a local one); `tools/test-avatar-local.py` checks the limits above with generated fixtures.
