# Wearing your own avatar (AV2)

The client can wear an avatar file that lives outside the repository. Nothing here ships an avatar: purchased
or private avatars stay on your machine, never in the tree, a bundle or a package.

    PRIM_AVATAR=/path/to/avatar-folder-or-file.vrm  prim ...        # or {"path": "..."} in local_avatar.json
    PRIM_AVATAR_REMOTE=same                                          # also draw the other windows' members with it

The path is a `.vrm` file or a folder holding one. Optional files beside the VRM:

- `<name>.prim.json` (or `prim.json`): the lilToon material sidecar from the avatar exporter. With it the avatar gets
  liltoon-godot toon materials and its own eye point. Texture paths inside it are relative to its folder (`tex/`).
- Without a sidecar the VRM's own materials and eye bones are used.

Problems (file missing, not a VRM, no humanoid bones, too large) are printed, shown for a few seconds in front of the
owner, and the sample avatar is worn instead.

Until avatars travel (AV3), only you see your avatar: another client without the file draws you as the sample avatar.
With `PRIM_AVATAR_REMOTE=same` a second window on the same machine draws everyone with the same file.

`tools/test-avatar-rig.py` checks how an avatar maps onto the body solver, headless, no headset
(`--avatar PATH` for a local one).
