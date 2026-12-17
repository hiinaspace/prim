#!/usr/bin/env python3
"""Experiment: merge each crate's tests/*.rs into one integration-test binary tests/it/main.rs.
Usage: merge_tests.py crate-dir [crate-dir ...]   (run from the repo root; uses git mv)"""
import re, subprocess, sys
from pathlib import Path

def sh(*a): subprocess.run(a, check=True)

for cd in sys.argv[1:]:
    t = Path(cd) / "tests"
    files = sorted(p for p in t.glob("*.rs"))
    if len(files) < 2: continue
    (t / "it").mkdir(exist_ok=True)
    macro_use = False
    names = []
    for p in files:
        src = p.read_text()
        if re.search(r"#\[macro_use\]\s*\nmod common;", src): macro_use = True
        src = re.sub(r"(#\[macro_use\]\s*\n)?^mod common;\s*\n", "", src, flags=re.M)
        src = re.sub(r"(?<![\w:])common::", "crate::common::", src)
        names.append(p.stem)
        sh("git", "mv", str(p), str(t / "it" / p.name))
        (t / "it" / p.name).write_text(src)
    if (t / "common").exists():
        sh("git", "mv", str(t / "common"), str(t / "it" / "common"))
    main = ("#[macro_use]\n" if macro_use else "") + ("mod common;\n" if (t / "it" / "common").exists() else "")
    main += "".join(f"mod {n};\n" for n in names)
    (t / "it" / "main.rs").write_text("//! All of this crate's integration tests in one binary (one link instead of %d).\n" % len(names) + main)
    print(cd, names, "macro_use" if macro_use else "")
