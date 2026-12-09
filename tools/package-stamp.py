#!/usr/bin/env python3
"""Record the source revision in a finished package (the flake's `package-stamped` output).

  tools/package-stamp.py PACKAGE_DIR OUT_DIR --source-sha SHA

The revision changes with every commit, so it is kept out of the cached `package`: a commit that
touches nothing the package reads does not rebuild it. This step copies the tree and fills
`source_sha` in package-info.json; nothing else changes (the tree was already checked).
"""
import argparse, json, shutil, sys
from pathlib import Path


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("package")
    ap.add_argument("out")
    ap.add_argument("--source-sha", required=True)
    a = ap.parse_args()
    dest = Path(a.out)
    if dest.exists():
        sys.exit(f"{dest} exists")
    shutil.copytree(a.package, dest, symlinks=True)
    for f in [dest, *dest.rglob("*")]:
        if not f.is_symlink():
            f.chmod(f.stat().st_mode | 0o200)
    p = dest / "package-info.json"
    info = json.loads(p.read_text())
    if info.get("source_sha") not in (None, ""):
        sys.exit("package-info.json already names a source revision")
    info["source_sha"] = a.source_sha
    p.write_text(json.dumps(info, indent=1, sort_keys=True) + "\n")
    print(f"stamped {dest} with {a.source_sha}")


if __name__ == "__main__":
    main()
