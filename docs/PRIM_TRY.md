# prim-try: trying a pushed commit without a checkout

`prim-try REF [--xr] [-- client args]` fetches the CI-built bundle of any pushed commit of the
public repository and starts its room client. `prim-try --help` lists every mode (`--check`,
`--pair`, `--profile`, `--ctl`, `--tool`, `--fetch`, `--list`).

## What is installed, and why it does not go stale

A test machine holds only a small **stub**, `tools/prim-try-stub`, installed as
`~/.local/bin/prim-try`. The launcher logic is `tools/prim-try` in the repository's `main`. The stub
keeps it in `~/.cache/prim-try/launcher`, asks `main` again when the last check is more than 10
minutes old, and runs it. Every run says which launcher it is using:

    prim-try: launcher main@abc1234 (checked 3 min ago)

Offline it runs the cached launcher and says how old that is. An old ref is also started by the
current launcher, not by the `tools/prim-try` inside that old commit's bundle.

- Integrity: the launcher is read through `gh api` from `hiinaspace/prim` only, and used only if its
  git blob hash matches the entry in the commit's `tools/` tree (whose own hash is recomputed from
  the listing). One that does not hash, does not compile or was cut short is dropped and the
  previous one stays. The cache is replaced atomically, under a lock, and the launcher is hashed
  again before every run.
- Trust: this runs `main`'s launcher on your machine automatically. prim-try already runs engine
  bundles of any pushed commit of the same repository, so no new party is trusted. The commit to
  tree link comes from GitHub's API, not from a signature check.
- Stub too old: the launcher declares the oldest stub it works with (`MIN_STUB_VERSION`) and, if
  yours is older, refuses and prints the one-command reinstall. Stub changes are meant to be rare.
- Bundle too old or too new: a commit whose client cannot start a session, or that was written for
  a newer launcher protocol than main's, is refused in one sentence.

## Starting in a chosen world

`prim-try REF --world NAME` starts in that world, on the desktop, with `--xr`, with `--profile` and with
`--pair`. NAME is the name on the menu's Worlds page, the file name, or a part that only one world has
(`--world r3tc`). A name that fits none, or more than one, starts nothing and lists the worlds this
build can show, with the date of each file. The list comes from the commit's own catalog
(`client/world/world_catalog.gd`), so it is what its menu would show.

It does what a pick on the Worlds page does: it writes the room's world (`client/world/world_state.gd`)
over the room daemon's local socket, so the room moves there for everyone in it, and `--pair` comes back
to it next time. The default room shows for a moment while the world loads. The client needs no option
for this, so it works for older commits too, back to 2026-12-08 when a room's world became room state;
an earlier commit is refused in one sentence. (`-- --world PATH` is something else: the client's
developer option for a file that is only on this machine, which a room's world replaces.)

## The engine

A bundle names the engine it needs (a nix store path in `prim-try.json`'s `engine`). The engine
changes rarely, when an engine patch lands, and each change costs each machine one build (about 9
minutes with 8 build jobs). When this machine lacks it, `prim-try` does this by itself:

1. Asks nix for the path (`nix-store --realise`; works where a substituter or a trusted copy has it,
   never bypasses signature checks).
2. Otherwise builds it from the bundle's own tree (`tools/build-godot.sh`), after one line saying
   what is missing, how long it takes, where the log is and that Ctrl-C stops it safely. It first
   evaluates the recipe and refuses (before building) if it would not make the path the manifest
   names; after the build it checks that again and refuses to start with a different engine.
3. The build runs through `local-job --cpus N --wait 20m` when that exists (half the cores, two on
   battery; local-job's refusal, for example a low battery, is printed and prim-try stops), else
   at `nice 19` on half the cores. One build per engine per machine: a second `prim-try` (for
   example `--pair` starts) says it is waiting and then uses the result. A progress line comes
   every 30 s, the log is in `~/.cache/prim-try/logs`, a failure shows its last 20 lines, and the
   build time is recorded in `~/.cache/prim-try/engine-builds.json` and used for the next estimate.
   Then the GC root is registered and prim-try carries on.

On a terminal this starts without a question. Without one (agents, scripts) and with `--check`, it
only prints the command and exits 1 unless you add `--build-engine`. `--no-build-engine` or
`PRIM_TRY_BUILD_ENGINE=0` never builds; `PRIM_TRY_BUILD_ENGINE=1` always may.
`prim-try REF --engine-status` says which engine REF needs and whether this machine has it (exit 0
or 1), building nothing. `PRIM_GODOT=PATH` still overrides all of it.

## Install or reinstall

Once per machine (needs `gh` logged in; replaces an old full copy, leaves no backup):

    gh api -H 'Accept: application/vnd.github.raw' repos/hiinaspace/prim/contents/tools/prim-try-stub \
      | install -m 755 /dev/stdin ~/.local/bin/prim-try.new && mv -f ~/.local/bin/prim-try.new ~/.local/bin/prim-try

After that, `prim-try --install` rewrites the stub from the repository's current one (idempotent).

## Looking at it

- `prim-try --self-check`: stub version, launcher revision and age, whether it is the tip of main.
- `prim-try --refresh-launcher [ARGS]`: ask main now, then run ARGS if given.
- `prim-try --launcher PATH ARGS`: run another launcher file, such as a bundle's own
  `~/.cache/prim-try/builds/<sha12>/tools/prim-try` or a checkout's. `PRIM_TRY_LAUNCHER=PATH` does the
  same; `PRIM_TRY_LAUNCHER_REF=BRANCH` takes the launcher from another branch.

Tests: `python3 tools/test-prim-try-fresh.py` (a fake `gh`, no network) and
`python3 tools/test-prim-try-engine.py` (a fake `nix`, `nix-store` and `local-job`; no engine is built).
`python3 tools/test-prim-try-world.py` covers `--world` (a fake room daemon and a fake engine).
