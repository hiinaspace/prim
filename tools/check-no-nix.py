#!/usr/bin/env python3
"""Fail when a packaged tree still depends on a Nix store.

  tools/check-no-nix.py DIR [--allow-data-strings FILE]

Every file under DIR is looked at:
  * ELF files: the interpreter, every NEEDED entry, RPATH and RUNPATH must not name /nix, and the
    file's bytes must not contain "/nix/store" or "/nix/" paths either (a compiled-in config or
    plugin directory fails at run time once /nix is gone).
  * text files (scripts, json, gdextension, ...): must not contain "/nix".
A line in the allow file ("relative/path: reason") excuses the byte-string scan for that file only;
the dynamic section is never excused. Exit 1 on any finding, printing each one.
"""
import re
import subprocess
import sys
from pathlib import Path

PAT = re.compile(rb"/nix(/|\b)")


def elf(path: Path) -> bool:
    with path.open("rb") as f:
        return f.read(4) == b"\x7fELF"


def dyn(path: Path) -> list[str]:
    out = []
    for flag in ("--print-interpreter", "--print-needed", "--print-rpath"):
        p = subprocess.run(["patchelf", flag, str(path)], text=True, capture_output=True)
        out += p.stdout.split("\n") if p.returncode == 0 else []
    return [l for l in out if l]


def main() -> int:
    args = sys.argv[1:]
    allow: dict[str, str] = {}
    if "--allow-data-strings" in args:
        i = args.index("--allow-data-strings")
        for line in Path(args[i + 1]).read_text().splitlines():
            if ":" in line and not line.startswith("#"):
                k, v = line.split(":", 1)
                allow[k.strip()] = v.strip()
        del args[i:i + 2]
    root = Path(args[0])
    bad: list[str] = []
    n = 0
    for f in sorted(root.rglob("*")):
        if f.is_symlink():
            bad.append(f"{f.relative_to(root)}: symlink (not allowed in a Velopack payload)")
            continue
        if not f.is_file():
            continue
        n += 1
        rel = str(f.relative_to(root))
        data = f.read_bytes()
        if data[:4] == b"\x7fELF":
            for l in dyn(f):
                if "/nix" in l:
                    bad.append(f"{rel}: dynamic section names {l[:100]}")
            if rel not in allow:
                hits = sorted({m.group(0) + data[m.end():m.end() + 40].split(b"\0")[0] for m in PAT.finditer(data)})
                if hits:
                    bad.append(f"{rel}: {len(hits)} /nix string(s) in the file, e.g. {hits[0][:70]!r}")
        elif b"\0" not in data[:4096]:
            if PAT.search(data):
                bad.append(f"{rel}: text mentions /nix")
    for b in bad:
        print("FAIL", b)
    print(f"check-no-nix: {n} files under {root}, {len(bad)} finding(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
