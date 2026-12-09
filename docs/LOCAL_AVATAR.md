# Wearing your own avatar (AV2)

The client can wear an avatar file that lives outside the repository. Nothing here ships an avatar: purchased
or private avatars stay on your machine, never in the tree, a bundle or a package.

    PRIM_AVATAR=/path/to/avatar-folder-or-file.vrm  prim ...        # or {"path": "..."} in local_avatar.json
    PRIM_AVATAR_REMOTE=same                                          # builds with a debug native library only: draw the other windows' members with it

The path is a `.vrm` file or a folder holding one. Optional files beside the VRM:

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
