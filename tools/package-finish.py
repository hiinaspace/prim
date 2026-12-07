#!/usr/bin/env python3
"""Complete a binaries-layer tree (package-prim.py --layer binaries) with the client pack.

  tools/package-finish.py BINARIES_DIR OUT_DIR --pck prim.pck --source-sha SHA

OUT_DIR gets a copy of the binaries tree, client/prim.pck, and package-info.json with the source
revision, the pack's presence and the byte count filled in. Then tools/check-no-nix.py --strict-home runs over the
result (it scans the pack's entries too), so the finished package passes the same gate as one made
in a single step. Nothing here changes a byte of the binaries layer.
"""
import argparse, json, os, shutil, subprocess, sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("binaries")
    ap.add_argument("out")
    ap.add_argument("--pck", required=True)
    ap.add_argument("--source-sha", help="record this revision (the flake leaves it to tools/package-stamp.py)")
    ap.add_argument("--sample-avatar", action="store_true", help="the pack carries the sample avatar (recorded in package-info.json only)")
    a = ap.parse_args()
    src, dest = Path(a.binaries), Path(a.out)
    if dest.exists():
        sys.exit(f"{dest} exists")
    shutil.copytree(src, dest, symlinks=True)
    for f in [dest, *dest.rglob("*")]:
        if not f.is_symlink():
            f.chmod(f.stat().st_mode | 0o200)
    (dest / "client").mkdir(exist_ok=True)
    shutil.copy2(a.pck, dest / "client/prim.pck")
    (dest / "client/prim.pck").chmod(0o644)
    info_path = dest / "package-info.json"
    info = json.loads(info_path.read_text())
    if info.get("source_sha") not in (None, ""):
        sys.exit("package-info.json already names a source revision: not a binaries-layer tree")
    if a.source_sha:
        info["source_sha"] = a.source_sha
    info["sample_avatar_in_pack"] = bool(a.sample_avatar)
    info["bytes"] = sum(f.stat().st_size for f in dest.rglob("*") if f.is_file() and f != info_path)
    info_path.write_text(json.dumps(info, indent=1, sort_keys=True) + "\n")
    chk = subprocess.run([sys.executable, str(HERE / "check-no-nix.py"), "--strict-home", str(dest)], text=True, capture_output=True)
    sys.stdout.write("\n".join(l for l in chk.stdout.splitlines() if not l.startswith("warn ")) + "\n")
    if chk.returncode != 0:
        sys.stderr.write(chk.stderr)
        sys.exit("check-no-nix failed on the finished package")
    print(f"finished {dest}: {info['bytes'] / 1e6:.0f} MB")


if __name__ == "__main__":
    main()
# layer-check
