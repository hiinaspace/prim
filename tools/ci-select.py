#!/usr/bin/env python3
"""Pick the Rust tests a change needs, as a cargo-nextest filterset.

    python3 tools/ci-select.py [BASE [HEAD]]   # BASE defaults to the merge-base with origin/main

Prints one line: `all`, `none`, or a nextest filterset for `cargo nextest run -E`.

Rules, safest first:
- Anything that changes how every crate builds means `all`: the lockfile, the root
  Cargo.toml, the flake, .cargo/, .config/nextest.toml, submodules under dependencies/,
  nextest config, and this script.
- A changed file inside a workspace package selects that package's tests and the tests of
  every package that depends on it (nextest `rdeps`). Files outside every package (GDScript,
  docs, Python tools) need no cargo test.
- The slow room-core binaries (`sim`, `authority_model`) are left out unless a file that can
  reach them changed. Each lists the room-core files that cannot (an exemption list, so a
  new module counts as an input until someone exempts it).
A full run on a schedule and on main is the backstop for anything this misses.
"""
import json
import os
import subprocess
import sys

FULL = ("Cargo.lock", "Cargo.toml", "flake.nix", "flake.lock", "rust-toolchain", "rust-toolchain.toml")
# .github/ is not here: every prim-ci branch carries its own copy of ci.yml.
FULL_DIRS = (".cargo/", ".config/", "dependencies/")
SELF = "tools/ci-select.py"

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


def main():
    head = sys.argv[2] if len(sys.argv) > 2 else "HEAD"
    base = sys.argv[1] if len(sys.argv) > 1 else git("merge-base", head, "origin/main")
    files = [f for f in git("diff", "--name-only", base, head).splitlines() if f]
    if any(f in FULL or f.startswith(FULL_DIRS) or f == SELF for f in files):
        print("all")
        return
    top = git("rev-parse", "--show-toplevel")
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        capture_output=True, text=True, check=True).stdout)
    dirs = sorted(
        ((os.path.relpath(os.path.dirname(p["manifest_path"]), top) + "/", p["name"]) for p in meta["packages"]),
        key=lambda d: -len(d[0]))
    pkgs = set()
    for f in files:
        for d, name in dirs:
            if f.startswith(d):
                pkgs.add(name)
                break
    if not pkgs:
        print("none")
        return
    expr = " | ".join(f"rdeps({p})" for p in sorted(pkgs))
    rc_files = [f[len(RC):] for f in files if f.startswith(RC)]
    skip = [b for b, exempt in SLOW.items()
            if not any(not any(f == e or (e.endswith("/") and f.startswith(e)) for e in exempt) for f in rc_files)]
    if skip:
        expr = f"({expr}) - (" + " | ".join(f"binary_id(room-core::{b})" for b in skip) + ")"
    print(expr)


if __name__ == "__main__":
    main()
