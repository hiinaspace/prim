#!/usr/bin/env python3
"""Fail when a packaged tree needs a newer glibc (or libstdc++) than the floor we promise hosts.

  tools/check-glibc-floor.py DIR --floor 2.31 [--glibcxx-floor 3.4.28] [--cxxabi-floor 1.3.12]
                             [--allow-needed LIST] [--allow-weak] [--json] [--quiet]

Every ELF file under DIR (symlinks are not followed; the target is seen under its own name) is read
from its section headers, with no external tools: .gnu.version_r gives the versions the file asks of
GLIBC (libc, libm, ...), GLIBCXX / CXXABI (libstdc++) and others; .dynsym with .gnu.version names the
undefined symbols that need each one, so a failure points at what to rebuild or shim.

A requirement above its floor is a finding. That includes a requirement marked WEAK in .gnu.version_r:
a weak tag lets an old loader start the program but the symbol then fails at first use, so it is
flagged "weak" and still fails unless --allow-weak is given (it stays listed either way).
GLIBC_ABI_DT_RELR (what `-z pack-relative-relocs` asks of the loader) counts as GLIBC 2.36.
--allow-needed takes comma-separated sonames or fnmatch patterns (libc.so.6,libasound.so.2,libstdc++.so.*):
any other library a file depends on (DT_NEEDED, or the file name of one of its version needs; an absolute
path such as a /nix/store one never matches a bare name) is a finding. This is the host-library allowlist.
GLIBCXX and CXXABI are enforced only when their floor option is given; they are always printed.

Exit 0 clean, 1 on a finding or an unreadable ELF, 2 on a usage problem or when DIR holds no ELF file.
What is not covered is printed at the end: files of other ELF classes or byte orders, and
dlopen()ed libraries, whose names are not in the file at all.
"""
import argparse
import fnmatch
import json
import os
import re
import struct
import sys
from dataclasses import dataclass, field
from pathlib import Path

SHT_DYNSYM, SHT_VERSYM, SHT_VERNEED, SHT_DYNAMIC = 11, 0x6FFFFFFF, 0x6FFFFFFE, 6
DT_NEEDED = 1
VER_FLG_WEAK = 2
FAMILY = re.compile(r"^(GLIBCXX|GLIBC|CXXABI|GCC)_(\d+(?:\.\d+)*)$")
ABI_TAGS = {"GLIBC_ABI_DT_RELR": ("GLIBC", (2, 36))}
Version = tuple


@dataclass
class Info:
    path: Path
    max: dict = field(default_factory=dict)       # family -> highest version tuple
    needs: dict = field(default_factory=dict)     # (family, version) -> set of version names (string form)
    weak: set = field(default_factory=set)        # {(family, version)} marked weak in verneed
    symbols: dict = field(default_factory=dict)   # (family, version) -> [undefined symbol names]
    libs: set = field(default_factory=set)        # sonames the file depends on (DT_NEEDED, and the file names of its version needs)
    unknown: list = field(default_factory=list)   # version names that are not in a known family
    error: str = ""
    skipped: str = ""


def fmt(v: Version) -> str:
    return ".".join(map(str, v))


def parse_version(text: str) -> Version:
    return tuple(int(x) for x in text.split("."))


def classify(name: str):
    if name in ABI_TAGS:
        return ABI_TAGS[name]
    m = FAMILY.match(name)
    if m:
        return m.group(1), parse_version(m.group(2))
    return None


def analyze(path: Path):
    """Info for an ELF file, or None when it is not an ELF file."""
    try:
        with open(path, "rb") as fh:
            head = fh.read(64)
            if head[:4] != b"\x7fELF":
                return None
            info = Info(path)
            if head[4] != 2 or head[5] != 1:
                info.skipped = "not ELF64 little-endian"
                return info
            try:
                return _analyze64(fh, head, info)
            except (struct.error, ValueError, IndexError, OSError) as e:
                info.error = f"unreadable ELF structure ({e})"
                return info
    except OSError as e:
        i = Info(path)
        i.error = f"cannot read ({e})"
        return i


def _analyze64(fh, head, info: Info) -> Info:
    if len(head) < 64:
        raise ValueError("short ELF header")
    shoff, = struct.unpack_from("<Q", head, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", head, 0x3A)
    if shoff == 0 or shnum == 0:
        return info  # no section headers (stripped of them): nothing recorded to read
    if shentsize != 64:
        raise ValueError("odd section header size")
    fh.seek(shoff)
    raw = fh.read(shentsize * shnum)
    if len(raw) != shentsize * shnum:
        raise ValueError("section headers cut off")
    secs = [struct.unpack_from("<IIQQQQIIQQ", raw, i * shentsize) for i in range(shnum)]

    def data(sec):
        _n, _t, _f, _a, off, size, *_ = sec
        fh.seek(off)
        blob = fh.read(size)
        if len(blob) != size:
            raise ValueError("section cut off")
        return blob

    def cstr(strs: bytes, off: int) -> str:
        end = strs.index(0, off)
        return strs[off:end].decode("ascii", "replace")

    by_index = {}  # version index -> (family, version, name, weak)
    for sec in secs:
        if sec[1] != SHT_VERNEED:
            continue
        blob, strs = data(sec), data(secs[sec[6]])
        pos = 0
        for _ in range(sec[7]):
            _v, cnt, vfile, aux, nxt = struct.unpack_from("<HHIII", blob, pos)
            info.libs.add(cstr(strs, vfile))
            ap = pos + aux
            for _ in range(cnt):
                _h, flags, other, name, anext = struct.unpack_from("<IHHII", blob, ap)
                vname = cstr(strs, name)
                cls = classify(vname)
                if cls is None:
                    if vname not in info.unknown:
                        info.unknown.append(vname)
                else:
                    fam, ver = cls
                    info.needs.setdefault((fam, ver), set()).add(vname)
                    if ver > info.max.get(fam, ()):
                        info.max[fam] = ver
                    if flags & VER_FLG_WEAK:
                        info.weak.add((fam, ver))
                    by_index[other & 0x7FFF] = (fam, ver)
                ap += anext
                if not anext:
                    break
            pos += nxt
            if not nxt:
                break

    for sec in secs:
        if sec[1] != SHT_DYNAMIC:
            continue
        blob, strs = data(sec), data(secs[sec[6]])
        for i in range(len(blob) // 16):
            tag, val = struct.unpack_from("<qQ", blob, i * 16)
            if tag == 0:
                break
            if tag == DT_NEEDED:
                info.libs.add(cstr(strs, val))

    versym = next((s for s in secs if s[1] == SHT_VERSYM), None)
    dynsym = next((s for s in secs if s[1] == SHT_DYNSYM), None)
    if by_index and versym and dynsym:
        syms, strs, vs = data(dynsym), data(secs[dynsym[6]]), data(versym)
        for i in range(len(syms) // 24):
            name_off, _info, _other, shndx, _val, _size = struct.unpack_from("<IBBHQQ", syms, i * 24)
            if shndx != 0 or i == 0 or 2 * i + 2 > len(vs):
                continue  # defined here, or the null symbol, or no version slot
            idx, = struct.unpack_from("<H", vs, 2 * i)
            key = by_index.get(idx & 0x7FFF)
            if key:
                info.symbols.setdefault(key, []).append(cstr(strs, name_off))
    return info


def find_files(root: Path):
    for dirpath, _dirs, names in os.walk(root, followlinks=False):
        for n in sorted(names):
            p = Path(dirpath) / n
            if p.is_symlink() or not p.is_file():
                continue
            yield p


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("directory")
    ap.add_argument("--floor", required=True, help="highest GLIBC version allowed, e.g. 2.31")
    ap.add_argument("--glibcxx-floor", help="enforce GLIBCXX, e.g. 3.4.28 (omit to only report)")
    ap.add_argument("--cxxabi-floor", help="enforce CXXABI, e.g. 1.3.12 (omit to only report)")
    ap.add_argument("--allow-needed", help="comma-separated sonames/patterns a file may depend on; anything else is a finding")
    ap.add_argument("--allow-weak", action="store_true", help="do not fail on weak-tagged requirements above the floor")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--quiet", action="store_true", help="print findings only")
    a = ap.parse_args(argv)
    root = Path(a.directory)
    if not root.is_dir():
        print(f"{root}: not a directory", file=sys.stderr)
        return 2
    try:
        floors = {"GLIBC": parse_version(a.floor)}
        if a.glibcxx_floor:
            floors["GLIBCXX"] = parse_version(a.glibcxx_floor)
        if a.cxxabi_floor:
            floors["CXXABI"] = parse_version(a.cxxabi_floor)
    except ValueError:
        print("floors look like 2.31 or 3.4.28", file=sys.stderr)
        return 2

    allow = [x.strip() for x in a.allow_needed.split(",") if x.strip()] if a.allow_needed is not None else None
    infos = []
    for p in find_files(root):
        info = analyze(p)
        if info is not None:
            info.path = p.relative_to(root)
            infos.append(info)
    if not infos:
        print(f"{root}: no ELF files found", file=sys.stderr)
        return 2

    findings, rows = [], []
    for info in infos:
        row = {"path": str(info.path), "max": {k: fmt(v) for k, v in sorted(info.max.items())}}
        if info.skipped:
            row["skipped"] = info.skipped
        if info.error:
            row["error"] = info.error
            findings.append(f"{info.path}: {info.error}")
        bad = []
        for (fam, ver), names in sorted(info.needs.items()):
            floor = floors.get(fam)
            if floor is None or ver <= floor:
                continue
            weak = (fam, ver) in info.weak
            if weak and a.allow_weak:
                continue
            bad.append({"family": fam, "version": fmt(ver), "name": sorted(names)[0], "weak": weak,
                        "symbols": sorted(set(info.symbols.get((fam, ver), [])))})
        if allow is not None:
            extra = sorted(l for l in info.libs if not any(fnmatch.fnmatchcase(l, pat) for pat in allow))
            if extra:
                row["not_allowed_needed"] = extra
                for l in extra:
                    findings.append(f"{info.path}: depends on {l}, which is not in the allowed host-library list")
        weak_all = sorted(f"{f}_{fmt(v)}" for f, v in info.weak if f in floors and v > floors[f])
        if weak_all:
            row["weak"] = weak_all
        if bad:
            row["over"] = bad
            for b in bad:
                syms = ", ".join(b["symbols"][:6]) + (" ..." if len(b["symbols"]) > 6 else "")
                findings.append(f"{info.path}: needs {b['name']} (floor {fmt(floors[b['family']])})"
                                + (" [weak tag]" if b["weak"] else "")
                                + (f" for: {syms}" if syms else ""))
        rows.append(row)

    ok = not findings
    skipped = [str(i.path) for i in infos if i.skipped]
    if a.json:
        print(json.dumps({"floor": a.floor, "ok": ok, "files": rows, "findings": findings, "not_covered": skipped}, indent=1))
        return 0 if ok else 1
    if not a.quiet:
        for r in rows:
            parts = " ".join(f"{k} {v}" for k, v in r["max"].items()) or "no versioned libc symbols"
            flag = " weak-tagged: " + ",".join(r["weak"]) if r.get("weak") else ""
            print(f"  {r['path']}: {parts}{flag}")
    for f in findings:
        print("FAIL " + f)
    overall = {}
    for i in infos:
        for k, v in i.max.items():
            overall[k] = max(overall.get(k, ()), v)
    print(f"{len(infos)} ELF files; highest " + (", ".join(f"{k} {fmt(v)}" for k, v in sorted(overall.items())) or "none")
          + f"; floor GLIBC {a.floor}: " + ("PASS" if ok else f"FAIL ({len(findings)} findings)"))
    print("Not covered: libraries opened with dlopen() at run time (their names are not in the file)"
          + (f"; skipped, not ELF64 little-endian: {', '.join(skipped)}" if skipped else "") + ".")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
