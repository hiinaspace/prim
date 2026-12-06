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
  crates/room-core/src/lib.rs   prim, prim-native, content, binaries, package
                                (content reads prim-native: the pack export loads the extension)
  tools/package-prim.py         binaries, package
  tools/package-finish.py       package
  README.md                     nothing
  release { shipPkgs = other }  binaries, package (content and the dev-toolchain pieces unchanged)
"""
import json, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ATTR = "packages.x86_64-linux"
CASES = [
    ("client/main.gd", "# layer-check\n", {"content", "package"}),
    ("crates/room-core/src/lib.rs", "// layer-check\n", {"prim", "prim-native", "content", "binaries", "package"}),
    ("tools/package-prim.py", "# layer-check\n", {"binaries", "package"}),
    ("tools/package-finish.py", "# layer-check\n", {"package"}),
    ("README.md", "<!-- layer-check -->\n", set()),
]


def nix_eval(*args: str) -> str:
    p = subprocess.run(["nix", "eval", *args], cwd=ROOT, text=True, capture_output=True)
    if p.returncode:
        sys.exit(f"nix eval {' '.join(args)} failed:\n{p.stderr[-3000:]}")
    return p.stdout


def drvs() -> dict[str, str]:
    # The revision recorded in `package` differs between a clean and an edited tree by design;
    # fix it so the comparison sees only the inputs under test.
    d = json.loads(nix_eval("--json", f".#lib.x86_64-linux.release", "--apply",
                            'r: builtins.mapAttrs (n: v: v.drvPath) (removeAttrs (r { sourceRev = "check"; }) [ "dev" "ship" ])'))
    for name in ("godot-prim", "video"):
        d[name] = nix_eval("--raw", f".#{ATTR}.{name}.drvPath")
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
        f = ROOT / rel
        orig = f.read_bytes()
        try:
            f.write_bytes(orig + text.encode())
            now = drvs()
        finally:
            f.write_bytes(orig)
        changed = {k for k in base if now.get(k) != base[k]}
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
            'alt = import f.inputs.nixpkgs { system = "x86_64-linux"; overlays = [ (fin: prev: { alsa-lib = prev.alsa-lib.overrideAttrs (o: { pname = o.pname + "-alt"; }); }) ]; }; '
            'r = f.lib.x86_64-linux.release { sourceRev = "check"; shipPkgs = alt; }; d = f.lib.x86_64-linux.release { sourceRev = "check"; }; '
            'in builtins.mapAttrs (n: _: d.${n}.drvPath == r.${n}.drvPath) { content = 1; binaries = 1; package = 1; prim = 1; }')
    same = json.loads(nix_eval("--impure", "--json", "--expr", expr))
    good = same == {"content": True, "binaries": False, "package": False, "prim": True}
    ok = ok and good
    print(f"{'ok  ' if good else 'FAIL'} shipPkgs swap: unchanged outputs {sorted(k for k, v in same.items() if v)} (want content, prim)")
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
