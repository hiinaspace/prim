#!/usr/bin/env python3
"""Fail when a packaged tree needs a newer glibc (or libstdc++) than the floor we promise hosts.

  tools/check-glibc-floor.py DIR --floor 2.31 [--glibcxx-floor 3.4.28] [--cxxabi-floor 1.3.12]
                             [--allow-needed LIST] [--expect NAME ...] [--only-expected] [--allow-weak] [--json] [--quiet]

Every ELF file under DIR (symlinks are not followed; the target is seen under its own name) is read
the way the loader reads it, with no external tools: PT_DYNAMIC and the tables its DT_* entries name
(section headers are not used, so a file with none is checked the same). DT_VERNEED gives the versions
the file asks of GLIBC (libc, libm, ...), GLIBCXX / CXXABI (libstdc++) and others; the dynamic symbol
table with DT_VERSYM names the undefined symbols that need each one, so a failure points at what to
rebuild or shim.

Fails closed: an ELF file that cannot be read completely, is not ELF64 little-endian, or names a glibc
version it does not understand (GLIBC_PRIVATE, ...) is a finding, never a skip; so is a symbolic link
that leaves the tree. --expect NAME (repeatable) says which files must be there: each must exist, be a
regular file inside the tree (a symlink is followed only while it stays inside) and be an ELF file with a
dynamic section that was checked, so a gate cannot pass because the file it is about was never looked at.
--only-expected limits the check to those files (for a tree that also holds libraries held to another floor).

A requirement above its floor is a finding. That includes a requirement marked WEAK in .gnu.version_r:
a weak tag lets an old loader start the program but the symbol then fails at first use, so it is
flagged "weak" and still fails unless --allow-weak is given (it stays listed either way).
GLIBC_ABI_DT_RELR (what `-z pack-relative-relocs` asks of the loader) counts as GLIBC 2.36.
--allow-needed takes comma-separated sonames or fnmatch patterns (libc.so.6,libasound.so.2,libstdc++.so.*):
any other library a file depends on (DT_NEEDED, or the file name of one of its version needs; an absolute
path such as a /nix/store one never matches a bare name) is a finding. This is the host-library allowlist.
GLIBCXX and CXXABI are enforced only when their floor option is given; they are always printed.

Exit 0 clean, 1 on a finding or an unreadable ELF, 2 on a usage problem or when DIR holds no ELF file.
What is not covered is printed at the end: dlopen()ed libraries, whose names are not in the file at all.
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

PT_LOAD, PT_DYNAMIC, PT_INTERP = 1, 2, 3
DT_NULL, DT_NEEDED, DT_HASH, DT_STRTAB, DT_SYMTAB, DT_STRSZ = 0, 1, 4, 5, 6, 10
DT_VERNEED, DT_VERNEEDNUM, DT_VERSYM, DT_GNU_HASH = 0x6FFFFFFE, 0x6FFFFFFF, 0x6FFFFFF0, 0x6FFFFEF5
VER_FLG_WEAK = 2
FAMILY = re.compile(r"^(GLIBCXX|GLIBC|CXXABI|GCC)_(\d+(?:\.\d+)*)$")
ABI_TAGS = {"GLIBC_ABI_DT_RELR": ("GLIBC", (2, 36))}
# A version name from these libraries that is not in a family we understand (GLIBC_PRIVATE, a new tag) is an error,
# not something to skip: the loader enforces it either way. Other libraries (ALSA_0.9, ...) use their own names.
GLIBC_FILES = re.compile(r"^(libc\.so\.\d+|libm\.so\.\d+|libdl\.so\.\d+|libpthread\.so\.\d+|librt\.so\.\d+|libutil\.so\.\d+|libresolv\.so\.\d+|ld-linux.*\.so\.\d+)$")
OWN_PREFIX = re.compile(r"^(GLIBCXX|GLIBC|CXXABI|GCC)")
Version = tuple


@dataclass
class Info:
    path: Path
    max: dict = field(default_factory=dict)       # family -> highest version tuple
    needs: dict = field(default_factory=dict)     # (family, version) -> set of version names (string form)
    weak: set = field(default_factory=set)        # {(family, version)} marked weak in verneed
    symbols: dict = field(default_factory=dict)   # (family, version) -> [undefined symbol names]
    libs: set = field(default_factory=set)        # sonames the file depends on (DT_NEEDED, and the file names of its version needs)
    other: list = field(default_factory=list)     # version names of non-glibc libraries (listed, not enforced)
    dynamic: bool = False                         # the file has a PT_DYNAMIC that was read to the end
    error: str = ""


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
    """Info for an ELF file, or None when it is not an ELF file. Anything that is an ELF file and cannot be read
    completely comes back with `error` set: it never counts as clean."""
    try:
        with open(path, "rb") as fh:
            head = fh.read(64)
            if head[:4] != b"\x7fELF":
                return None
            info = Info(path)
            if len(head) < 64 or head[4] != 2 or head[5] != 1:
                info.error = "not ELF64 little-endian: not checked"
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
    """Read what the loader reads: the program headers, PT_DYNAMIC and the tables its DT_* entries point at
    (section headers are not used, so a file with none is checked the same)."""
    phoff, = struct.unpack_from("<Q", head, 0x20)
    phentsize, phnum = struct.unpack_from("<HH", head, 0x36)
    if phnum == 0:
        return info  # relocatable or static object without program headers: nothing the loader resolves
    if phentsize != 56:
        raise ValueError("odd program header size")
    fh.seek(phoff)
    raw = fh.read(phentsize * phnum)
    if len(raw) != phentsize * phnum:
        raise ValueError("program headers cut off")
    phs = [struct.unpack_from("<IIQQQQQQ", raw, i * phentsize) for i in range(phnum)]  # type flags off vaddr paddr filesz memsz align
    loads = [p for p in phs if p[0] == PT_LOAD]
    dyn = [p for p in phs if p[0] == PT_DYNAMIC]
    if not dyn:
        if any(p[0] == PT_INTERP for p in phs):
            raise ValueError("an executable with an interpreter but no PT_DYNAMIC")
        return info  # static
    if len(dyn) != 1:
        raise ValueError("more than one PT_DYNAMIC")

    def read_at(vaddr, size):
        # Read like the loader sees memory: a table may begin in one PT_LOAD and end in the next (patchelf
        # lays out its moved tables that way). Every byte must be file-backed by some PT_LOAD; a gap is an error.
        out, pos, end = bytearray(), vaddr, vaddr + size
        while pos < end:
            for _t, _f, off, va, _pa, filesz, _ms, _al in loads:
                if va <= pos < va + filesz:
                    take = min(end, va + filesz) - pos
                    fh.seek(off + pos - va)
                    blob = fh.read(take)
                    if len(blob) != take:
                        raise ValueError("table cut off")
                    out += blob
                    pos += take
                    break
            else:
                raise ValueError(f"address {pos:#x} is not in a loaded segment")
        return bytes(out)

    _t, _f, doff, _va, _pa, dfilesz, _ms, _al = dyn[0]
    fh.seek(doff)
    dblob = fh.read(dfilesz)
    if len(dblob) != dfilesz:
        raise ValueError("PT_DYNAMIC cut off")
    tags, needed, terminated = {}, [], False
    for i in range(len(dblob) // 16):
        tag, val = struct.unpack_from("<qQ", dblob, i * 16)
        if tag == DT_NULL:
            terminated = True
            break
        if tag == DT_NEEDED:
            needed.append(val)
        else:
            tags.setdefault(tag, val)
    if not terminated:
        raise ValueError("the dynamic section has no end marker")
    if DT_STRTAB not in tags or DT_STRSZ not in tags:
        raise ValueError("no string table in the dynamic section")
    strs = read_at(tags[DT_STRTAB], tags[DT_STRSZ])

    def cstr(off: int) -> str:
        if off >= len(strs):
            raise ValueError("string offset out of range")
        return strs[off:strs.index(0, off)].decode("ascii", "replace")

    info.dynamic = True
    for off in needed:
        info.libs.add(cstr(off))

    by_index = {}  # version index -> (family, version)
    nverneed = tags.get(DT_VERNEEDNUM, 0)
    if nverneed:
        if DT_VERNEED not in tags:
            raise ValueError("DT_VERNEEDNUM without DT_VERNEED")
        vaddr = tags[DT_VERNEED]
        pos = 0
        for _ in range(nverneed):
            _v, cnt, vfile, aux, nxt = struct.unpack("<HHIII", read_at(vaddr + pos, 16))
            vfile_name = cstr(vfile)
            info.libs.add(vfile_name)
            ap = pos + aux
            for _ in range(cnt):
                _h, flags, other, name, anext = struct.unpack("<IHHII", read_at(vaddr + ap, 16))
                vname = cstr(name)
                cls = classify(vname)
                if cls is None:
                    if GLIBC_FILES.match(vfile_name) or OWN_PREFIX.match(vname):
                        raise ValueError(f"version name {vname} (from {vfile_name}) is not one this checker understands")
                    if vname not in info.other:
                        info.other.append(vname)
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

    # Symbol names, to point a failure at what to rebuild. Best effort: the floor does not depend on it.
    try:
        if by_index and DT_VERSYM in tags and DT_SYMTAB in tags:
            nsyms = 0
            if DT_HASH in tags:
                nsyms = struct.unpack("<II", read_at(tags[DT_HASH], 8))[1]
            elif DT_GNU_HASH in tags:
                g = tags[DT_GNU_HASH]
                nb, symoff, bloom, _sh = struct.unpack("<IIII", read_at(g, 16))
                buckets = struct.unpack(f"<{nb}I", read_at(g + 16 + bloom * 8, nb * 4))
                last = max(buckets, default=0)
                if last >= symoff:
                    chain = g + 16 + bloom * 8 + nb * 4
                    while True:
                        if struct.unpack("<I", read_at(chain + (last - symoff) * 4, 4))[0] & 1:
                            break
                        last += 1
                    nsyms = last + 1
                else:
                    nsyms = symoff
            syms = read_at(tags[DT_SYMTAB], nsyms * 24)
            vs = read_at(tags[DT_VERSYM], nsyms * 2)
            for i in range(1, nsyms):
                name_off, _i, _o, shndx, _v, _s = struct.unpack_from("<IBBHQQ", syms, i * 24)
                if shndx != 0:
                    continue
                idx, = struct.unpack_from("<H", vs, 2 * i)
                key = by_index.get(idx & 0x7FFF)
                if key:
                    info.symbols.setdefault(key, []).append(cstr(name_off))
    except (struct.error, ValueError, IndexError):
        pass
    return info


def find_files(root: Path):
    """Regular files under root. Symlinks are not followed (the target is seen under its own name); a symlink that
    leaves the tree is reported through `outside` because whatever it points at ships unchecked."""
    outside = []
    files = []
    base = root.resolve()
    for dirpath, dirs, names in os.walk(root, followlinks=False):
        for n in sorted(dirs + names):
            p = Path(dirpath) / n
            if p.is_symlink():
                tgt = Path(os.path.realpath(p))
                if tgt != base and base not in tgt.parents:
                    outside.append(p)
        for n in sorted(names):
            p = Path(dirpath) / n
            if p.is_symlink() or not p.is_file():
                continue
            files.append(p)
    return files, outside


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("directory")
    ap.add_argument("--floor", required=True, help="highest GLIBC version allowed, e.g. 2.31")
    ap.add_argument("--glibcxx-floor", help="enforce GLIBCXX, e.g. 3.4.28 (omit to only report)")
    ap.add_argument("--cxxabi-floor", help="enforce CXXABI, e.g. 1.3.12 (omit to only report)")
    ap.add_argument("--allow-needed", help="comma-separated sonames/patterns a file may depend on; anything else is a finding")
    ap.add_argument("--allow-weak", action="store_true", help="do not fail on weak-tagged requirements above the floor")
    ap.add_argument("--expect", action="append", default=[], metavar="NAME",
                    help="a file (path inside DIR) that must exist, be a regular file inside the tree and be an ELF file that was read completely; repeatable")
    ap.add_argument("--only-expected", action="store_true",
                    help="check only the --expect files (the rest of DIR, such as bundled libraries held to another floor, is out of scope)")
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

    if a.only_expected and not a.expect:
        print("--only-expected needs at least one --expect", file=sys.stderr)
        return 2
    allow = [x.strip() for x in a.allow_needed.split(",") if x.strip()] if a.allow_needed is not None else None
    infos = []
    files, outside = find_files(root)
    if a.only_expected:
        want = {os.path.realpath(root / n) for n in a.expect}
        files = [f for f in files if os.path.realpath(f) in want]
        outside = []
    for p in files:
        info = analyze(p)
        if info is not None:
            info.path = p.relative_to(root)
            infos.append(info)
    if not infos and not a.expect:
        print(f"{root}: no ELF files found", file=sys.stderr)
        return 2

    findings, rows = [], []
    for p in outside:
        findings.append(f"{p.relative_to(root)}: a symbolic link that leaves the tree (what it points at ships unchecked)")
    base = root.resolve()
    for name in a.expect:
        q = root / name
        real = Path(os.path.realpath(q))
        if not q.exists() and not q.is_symlink():
            findings.append(f"{name}: expected file is missing")
        elif q.is_symlink() and base not in real.parents:
            findings.append(f"{name}: expected file is a symbolic link that leaves the tree")
        elif not real.is_file():
            findings.append(f"{name}: expected file is not a regular file")
        else:
            rel = str(real.relative_to(base))
            hit = next((i for i in infos if str(i.path) == rel), None)
            if hit is None:
                findings.append(f"{name}: expected file is not an ELF file")
            elif hit.error:
                findings.append(f"{name}: expected file could not be checked ({hit.error})")
            elif not hit.dynamic:
                findings.append(f"{name}: expected file has no dynamic section, so there is nothing to check")
    for info in infos:
        row = {"path": str(info.path), "max": {k: fmt(v) for k, v in sorted(info.max.items())}}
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
    skipped = []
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
          + ".")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
