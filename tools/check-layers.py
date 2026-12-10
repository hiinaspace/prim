#!/usr/bin/env python3
"""Check the flake's layering: an edit changes the derivation of exactly the outputs that read it.

  tools/check-layers.py [--keep-going]

For each case below the script edits one tracked file (appends a comment line), evaluates the drv
path of every flake package and of the dev shell, restores the file, and compares with the unedited
tree. The set of outputs whose drv path changed must be exactly the expected set. Evaluation only:
nothing is built. Run from a checkout with the submodules initialised and the tree otherwise clean
(a dirty tree is fine, but the cases edit the named files and put them back byte for byte).

  edit                          changes
  client/main.gd                content, package        (a script edit rebuilds only the content layer)
  crates/room-core/src/lib.rs   prim, prim-native, content, binaries, package, and the portable (zig, glibc 2.34) twins of
                                prim, prim-native, binaries and package, plus portable-floor-check
  tools/check-glibc-floor.py    the three floor gates (portable-floor-check, engine-floor-check, sdk-hello-check) and package-portable,
                                which runs the checker on the finished package (tools/check-portable-package.py: package-portable, and engine-floor-check for the export check)
  client/main.gd (also)         package-portable follows content like package does
                                (content reads prim-native: the pack export loads the extension)
  tools/package-prim.py         binaries, package
  tools/package-finish.py       package
  README.md                     nothing
  crates/prim-voice/README.md   nothing                (docs are not cargo inputs)
  opus-sys/.../README.md        nothing                (same filter on the opus-sys subtree)
  release { shipPkgs = other }  binaries, package, and the compat shim (content and the dev-toolchain pieces unchanged)

The public default outputs are compared, with the revision the flake really bakes in. Every edit
here may also change the tree's revision, so `package-stamped` (the only output that carries the
revision) follows `package` and is otherwise ignored; "nothing" above means nothing else. Known limit: a CLI-only edit
in crates/prim still rebuilds prim-native (and so content): the workspace shares one source tree
and one lockfile, so splitting the inputs needs per-crate stub sources.
"""
import json, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ATTR = "packages.x86_64-linux"
CASES = [
    ("client/main.gd", "# layer-check\n", {"content", "package", "package-portable"}),
    ("crates/room-core/src/lib.rs", "// layer-check\n", {"prim", "prim-native", "content", "binaries", "package", "binaries-portable", "package-portable", "portable-prim", "portable-prim-native", "portable-floor-check"}),
    ("tools/check-glibc-floor.py", "# layer-check\n", {"portable-floor-check", "engine-floor-check", "sdk-hello-check", "package-portable"}),
    ("tools/check-portable-package.py", "# layer-check\n", {"package-portable", "engine-floor-check"}),
    ("tools/test-check-glibc-floor.py", "# layer-check\n", set()),
    ("tools/package-prim.py", "# layer-check\n", {"binaries", "package", "binaries-portable", "package-portable"}),
    ("tools/package-finish.py", "# layer-check\n", {"package", "package-portable"}),
    ("tools/package-stamp.py", "# layer-check\n", set()),
    ("README.md", "<!-- layer-check -->\n", set()),
    ("crates/prim-voice/README.md", "<!-- layer-check -->\n", set()),
    ("dependencies/godot-network-audio/opus-sys/opus/cmake/README.md", "<!-- layer-check -->\n", set()),
]


def nix_eval(*args: str) -> str:
    p = subprocess.run(["nix", "eval", *args], cwd=ROOT, text=True, capture_output=True)
    if p.returncode:
        sys.exit(f"nix eval {' '.join(args)} failed:\n{p.stderr[-3000:]}")
    return p.stdout


def drvs() -> dict[str, str]:
    # The public default outputs (the revision the flake bakes in is part of `package-stamped` only).
    d = json.loads(nix_eval("--json", f".#{ATTR}", "--apply", "ps: builtins.mapAttrs (n: v: v.drvPath) ps"))
    d["compat"] = nix_eval("--raw", ".#lib.x86_64-linux.release", "--apply", "r: (r { }).ship.compat.drvPath")
    d["devShell"] = nix_eval("--raw", ".#devShells.x86_64-linux.default.drvPath")
    return d


def main() -> int:
    keep_going = "--keep-going" in sys.argv
    base = drvs()
    print("base:")
    for k, v in sorted(base.items()):
        print(f"  {k:12} {v}")
    ok = True
    for rel, text, expect in CASES:
        if not (ROOT / rel).exists():
            sys.exit(f"{rel}: not found")
        f = ROOT / rel
        orig = f.read_bytes()
        try:
            f.write_bytes(orig + text.encode())
            now = drvs()
        finally:
            f.write_bytes(orig)
        changed = {k for k in base if now.get(k) != base[k]}
        # package-stamped follows `package`; on its own it only moves when the commit does (a clean tree
        # committed vs edited), which this check cannot assert either way.
        if "package" in expect:
            expect = expect | {"package-stamped"}
        else:
            changed -= {"package-stamped"}
        good = changed == expect
        ok = ok and good
        print(f"{'ok  ' if good else 'FAIL'} {rel}: changed {sorted(changed) or 'nothing'}" + ("" if good else f", expected {sorted(expect) or 'nothing'}"))
        for k in sorted(changed):
            print(f"       {k:12} {base[k].split('/')[-1]} -> {now[k].split('/')[-1]}")
        if not good and not keep_going:
            break
    # The toolchain swap point: shipping binaries built with another package set must change
    # `binaries` and `package` and leave `content` alone.
    expr = ('let f = builtins.getFlake (toString ./.); '
            'alt = import f.inputs.nixpkgs { system = "x86_64-linux"; overlays = [ (fin: prev: { alsa-lib = prev.alsa-lib.overrideAttrs (o: { pname = o.pname + "-alt"; }); runCommandCC = name: env: cmd: prev.runCommandCC name (env // { ALT_TOOLCHAIN = "1"; }) cmd; }) ]; }; '
            'r = f.lib.x86_64-linux.release { sourceRev = "check"; shipPkgs = alt; }; d = f.lib.x86_64-linux.release { sourceRev = "check"; }; '
            'in builtins.mapAttrs (n: g: g d == g r) { content = x: x.content.drvPath; binaries = x: x.binaries.drvPath; package = x: x.package.drvPath; prim = x: x.dev.prim.drvPath; compat = x: x.ship.compat.drvPath; }')
    same = json.loads(nix_eval("--impure", "--json", "--expr", expr))
    good = same == {"content": True, "binaries": False, "package": False, "prim": True, "compat": False}
    ok = ok and good
    print(f"{'ok  ' if good else 'FAIL'} shipPkgs swap: unchanged outputs {sorted(k for k, v in same.items() if v)} (want content, prim; binaries, package and the compat shim must change)")
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
