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

Tests: `python3 tools/test-prim-try-fresh.py` (a fake `gh`, no network).
