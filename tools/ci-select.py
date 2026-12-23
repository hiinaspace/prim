#!/usr/bin/env python3
"""Pick the Rust tests a change needs, as a cargo-nextest filterset.

    python3 tools/ci-select.py [BASE [HEAD]]   # BASE defaults to the merge-base with origin/main

Prints one line: `all`, `none`, or a nextest filterset for `cargo nextest run -E`.

Rules, safest first:
- Anything that changes how every crate builds means `all`: the lockfile, the root
  Cargo.toml, the flake, .cargo/, .config/nextest.toml, submodules under dependencies/,
  nextest config, and this script.
- A changed file inside a workspace package selects that package's tests and the tests of
  every package that depends on it (nextest `rdeps`). EXTRA lists files outside a package that
  a package's tests read anyway (include_bytes!, a test that scans client/*.gd).
- A file outside every package selects no test only if it is on the NONE list (GDScript, docs,
  Python tools, packaging, the C# launcher). Any other path means `all`, so a new top-level
  file or directory is an input until someone classifies it.
- The slow room-core binaries (`sim`, `authority_model`) are left out unless a file that can
  reach them changed. Each lists the room-core files that cannot (an exemption list, so a
  new module counts as an input until someone exempts it).
A full run on a schedule and on main is the backstop for anything this misses.
"""
import json
import os
import subprocess
import sys

FULL = ("Cargo.lock", "Cargo.toml", "flake.nix", "flake.lock", "rust-toolchain", "rust-toolchain.toml",
        ".gitmodules", "build.sh", "run.sh")
# .github/ is not here: every prim-ci branch carries its own copy of ci.yml.
FULL_DIRS = (".cargo/", ".config/", "dependencies/", "nix/")
SELF = "tools/ci-select.py"
# Outside every package, and no cargo test reads it (checked 2026-12-17 against include_*!, CARGO_MANIFEST_DIR
# and build.rs uses) except through EXTRA.
NONE_DIRS = ("client/", "project/", "docs/", "launcher/", "scripts/", "build-support/", "tools/", ".github/")
NONE_FILES = ("AGENTS.md", "CONTRIBUTING.md", "README.md", "LICENSES.md", "UNLICENSE", ".gitignore", ".gitleaks.toml")
# (path prefix, package whose tests read it): files a test reads from outside its own package.
EXTRA = (
    ("client/", "prim-sys"),                    # tests/godot_paths.rs scans client/*.gd
    ("native/viseme-model/", "prim-viseme"),    # include_bytes! and the model tests
    ("crates/prim-voice/data/", "prim-movie"),  # include_bytes! of the HRTF
)

RC = "crates/room-core/"
# room-core files that cannot change the outcome of each slow binary (checked against the
# `use crate::` graph of src/ on 2026-12-04: only rt.rs is outside the simulator's reach;
# the authority check uses grants, record, ids and wire).
SLOW = {
    "sim": {
        "src/rt.rs",
        "tests/golden.rs", "tests/grants.rs", "tests/authority_model.rs",
        "tests/vectors/", "model/",
    },
    "authority_model": {
        "src/rt.rs", "src/room.rs", "src/sim.rs", "src/state.rs", "src/staterec.rs",
        "src/subs.rs", "src/token.rs", "src/voice.rs", "src/frame.rs", "src/api.rs",
        "tests/golden.rs", "tests/grants.rs", "tests/sim.rs", "tests/vectors/",
    },
}


def git(*a):
    return subprocess.run(["git", *a], capture_output=True, text=True, check=True).stdout.strip()


def select(files, dirs):
    """files: changed paths (a rename is a delete plus an add). dirs: [(package dir with trailing /, name)].
    Returns "all", "none" or a nextest filterset."""
    dirs = sorted(dirs, key=lambda d: -len(d[0]))
    if any(f in FULL or f.startswith(FULL_DIRS) or f == SELF for f in files):
        return "all"
    pkgs = set()
    for f in files:
        for d, name in dirs:
            if f.startswith(d):
                pkgs.add(name)
                break
        else:
            if not (f.startswith(NONE_DIRS) or f in NONE_FILES):
                return "all"
        pkgs.update(n for pre, n in EXTRA if f.startswith(pre))
    if not pkgs:
        return "none"
    expr = " | ".join(f"rdeps({p})" for p in sorted(pkgs))
    rc_files = [f[len(RC):] for f in files if f.startswith(RC)]
    skip = [] if not rc_files else [b for b, exempt in SLOW.items()
            if not any(not any(f == e or (e.endswith("/") and f.startswith(e)) for e in exempt) for f in rc_files)]
    if skip:
        expr = f"({expr}) - (" + " | ".join(f"binary_id(room-core::{b})" for b in skip) + ")"
    return expr


def main():
    head = sys.argv[2] if len(sys.argv) > 2 else "HEAD"
    base = sys.argv[1] if len(sys.argv) > 1 else git("merge-base", head, "origin/main")
    # --no-renames: a moved file counts as a delete in the old place and an add in the new one.
    files = [f for f in git("diff", "--no-renames", "--name-only", base, head).splitlines() if f]
    top = git("rev-parse", "--show-toplevel")
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        capture_output=True, text=True, check=True).stdout)
    dirs = [(os.path.relpath(os.path.dirname(p["manifest_path"]), top) + "/", p["name"]) for p in meta["packages"]]
    print(select(files, dirs))


if __name__ == "__main__":
    main()
