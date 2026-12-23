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
GLIBC_ABI_DT_RELR (what `-z pack-relative-relocs` asks of the loader) counts as GLIBC 2.36, GLIBC_ABI_GNU2_TLS as 2.42.
--weak-markers-ok relaxes the weak rule for a packer that tags version requirements above the floor weak after it
removed the symbols that really needed them (tools/package-prim.py): a weak requirement no undefined symbol is bound
to passes, one that still has symbols is a finding.
--tree-needed-ok adds the bundled libraries (names of files or links in DIR) to what a file may depend on.
--allow-needed takes comma-separated sonames or fnmatch patterns (libc.so.6,libasound.so.2,libstdc++.so.*):
any other library a file depends on (DT_NEEDED, or the file name of one of its version needs; an absolute
path such as a /nix/store one never matches a bare name) is a finding. This is the host-library allowlist.
GLIBCXX and CXXABI are enforced only when their floor option is given; they are always printed.

Scope: the gate guards against accidents of our own toolchain, not against hand-crafted hostile ELF files.
Inconsistent mappings (PT_DYNAMIC p_offset disagreeing with p_vaddr, overlapping PT_LOADs) are out of scope; the
file is read through its PT_LOAD segments by virtual address, as for a consistently laid-out file.

--glibc-symbols FILE (one name per line, `#` comments) adds the check a version tag cannot give. A glibc symbol newer
than the floor that a packer "lowered" (version tag removed so the file loads anywhere) is an undefined symbol with
no version, and it fails at run time on a host whose glibc lacks it ("undefined symbol: free_aligned_sized"). Each
non-weak undefined symbol without a version must then be defined by a bundled library the file depends on (directly or
through others; a shim counts only for files that name it), be in FILE
(what glibc at the floor exports), or belong to a file that depends on a library outside the tree and outside the
glibc family (the host library, such as libvulkan or libdrm, is where it comes from); anything else is a finding.
--host-symbols FILE then holds what is left to host libraries to the names those libraries export on the oldest host.
--scope PATH (repeatable) limits which files are reported on to those under PATH while resolution still sees all of
DIR; a scope that holds no ELF file is a finding. Together they let one run hold the video runtime to its floor.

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
EM_X86_64 = 62
DT_NULL, DT_NEEDED, DT_HASH, DT_STRTAB, DT_SYMTAB, DT_STRSZ = 0, 1, 4, 5, 6, 10
DT_VERNEED, DT_VERNEEDNUM, DT_VERSYM, DT_GNU_HASH = 0x6FFFFFFE, 0x6FFFFFFF, 0x6FFFFFF0, 0x6FFFFEF5
VER_FLG_WEAK = 2
FAMILY = re.compile(r"^(GLIBCXX|GLIBC|CXXABI|GCC)_(\d+(?:\.\d+)*)$")
ABI_TAGS = {"GLIBC_ABI_DT_RELR": ("GLIBC", (2, 36)), "GLIBC_ABI_GNU2_TLS": ("GLIBC", (2, 42))}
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
    plain: list = field(default_factory=list)     # non-weak undefined symbols with no version tag (a lowered glibc symbol looks like this)
    defined: list = None                          # names of the defined dynamic symbols (None: the symbol table could not be sized)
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
            if struct.unpack_from("<H", head, 0x12)[0] != EM_X86_64:
                info.error = "not an x86-64 ELF file: not checked"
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

    by_index = {}  # version index -> (family, version) for the families we classify
    all_index = set()  # every version index a VERNEED record defines (ALSA_0.9 and the like too)
    nverneed = tags.get(DT_VERNEEDNUM, 0)
    if DT_VERNEED in tags and not nverneed:
        raise ValueError("DT_VERNEED without DT_VERNEEDNUM (or a zero count)")
    if nverneed and DT_VERNEED not in tags:
        raise ValueError("DT_VERNEEDNUM without DT_VERNEED")
    if nverneed:
        # Follow the chains as the loader does (vn_next, vna_next until zero); a count that disagrees is an error.
        vaddr = tags[DT_VERNEED]
        pos, nrec = 0, 0
        while True:
            nrec += 1
            if nrec > 100000:
                raise ValueError("version-need chain does not end")
            _v, cnt, vfile, aux, nxt = struct.unpack("<HHIII", read_at(vaddr + pos, 16))
            vfile_name = cstr(vfile)
            info.libs.add(vfile_name)
            ap, naux = pos + aux, 0
            while True:
                naux += 1
                if naux > 100000:
                    raise ValueError("version-need auxiliary chain does not end")
                _h, flags, other, name, anext = struct.unpack("<IHHII", read_at(vaddr + ap, 16))
                vname = cstr(name)
                all_index.add(other & 0x7FFF)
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
                if not anext:
                    break
                ap += anext
            if naux != cnt:
                raise ValueError(f"version-need record for {vfile_name} says {cnt} versions but its chain has {naux}")
            if not nxt:
                break
            pos += nxt
        if nrec != nverneed:
            raise ValueError(f"DT_VERNEEDNUM says {nverneed} records but the chain has {nrec}")

    # The dynamic symbols: each undefined one's version index must resolve to a record, and the names of the
    # undefined ones are kept per version (to point a failure at what to rebuild) and of the defined ones (exports).
    # Nothing here is best effort: a table that cannot be read is an error.
    nsyms = None
    if DT_SYMTAB in tags:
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
    if nsyms is not None:
        syms = read_at(tags[DT_SYMTAB], nsyms * 24)
        vs = read_at(tags[DT_VERSYM], nsyms * 2) if DT_VERSYM in tags else None
        info.defined = []
        for i in range(1, nsyms):
            name_off, st_info, _o, shndx, _v, _s = struct.unpack_from("<IBBHQQ", syms, i * 24)
            if shndx != 0:
                info.defined.append(cstr(name_off))
                continue
            idx = (struct.unpack_from("<H", vs, 2 * i)[0] & 0x7FFF) if vs is not None else 1
            if idx <= 1:
                if st_info >> 4 != 2 and st_info & 0xF != 3:  # not weak, not a section symbol
                    info.plain.append(cstr(name_off))
                continue
            if vs is None:
                continue
            if idx not in all_index:
                raise ValueError(f"undefined symbol {cstr(name_off)} has version index {idx}, which no version record defines")
            key = by_index.get(idx)
            if key:
                info.symbols.setdefault(key, []).append(cstr(name_off))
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
    ap.add_argument("--tree-needed-ok", action="store_true",
                    help="with --allow-needed, a library that is itself a file or link of DIR (a bundled one) is allowed too")
    ap.add_argument("--allow-weak", action="store_true", help="do not fail on weak-tagged requirements above the floor")
    ap.add_argument("--weak-markers-ok", action="store_true",
                    help="a weak-tagged requirement above the floor passes when no undefined symbol is bound to it (a version marker an "
                         "older loader skips); one that still binds a symbol fails")
    ap.add_argument("--expect", action="append", default=[], metavar="NAME",
                    help="a file (path inside DIR) that must exist, be a regular file inside the tree and be an ELF file that was read completely; repeatable")
    ap.add_argument("--only-expected", action="store_true",
                    help="check only the --expect files (the rest of DIR, such as bundled libraries held to another floor, is out of scope)")
    ap.add_argument("--glibc-symbols", metavar="FILE", help="names glibc at the floor exports; enables the check of unversioned undefined symbols")
    ap.add_argument("--host-symbols", metavar="FILE",
                    help="with --glibc-symbols: names the host libraries export on the oldest host; a symbol left to a host library must be listed")
    ap.add_argument("--scope", action="append", default=[], metavar="PATH",
                    help="only files under PATH (inside DIR) are reported on; symbols are still resolved against all of DIR; repeatable")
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
    glibc_names = None
    if a.glibc_symbols:
        try:
            glibc_names = {l.strip() for l in Path(a.glibc_symbols).read_text().splitlines() if l.strip() and not l.startswith("#")}
        except OSError as e:
            print(f"--glibc-symbols: {e}", file=sys.stderr)
            return 2
        if len(glibc_names) < 1000:
            print(f"--glibc-symbols {a.glibc_symbols}: only {len(glibc_names)} names, which cannot be a glibc export list", file=sys.stderr)
            return 2
    host_names = None
    if a.host_symbols:
        if glibc_names is None:
            print("--host-symbols needs --glibc-symbols", file=sys.stderr)
            return 2
        try:
            host_names = {l.strip() for l in Path(a.host_symbols).read_text().splitlines() if l.strip() and not l.startswith("#")}
        except OSError as e:
            print(f"--host-symbols: {e}", file=sys.stderr)
            return 2
        if len(host_names) < 100:
            print(f"--host-symbols {a.host_symbols}: only {len(host_names)} names, which cannot be a host library export list", file=sys.stderr)
            return 2
    tree_names = {n for _d, dirs, names in os.walk(root, followlinks=False) for n in dirs + names}
    # A symbol is only resolved by what the loader puts in the file's own scope: the bundled libraries it names
    # (DT_NEEDED), transitively. A definition elsewhere in the tree (a shim nothing depends on) does not count.
    by_real = {str(root.resolve() / i.path): i for i in infos}
    by_name = {}
    for dirpath, dirs, names in os.walk(root, followlinks=False):
        for n in dirs + names:
            hit = by_real.get(os.path.realpath(Path(dirpath) / n))
            if hit is not None:
                by_name.setdefault(n, hit)

    def scope_defined(info):
        seen, todo, out = set(), [info], set()
        while todo:
            cur = todo.pop()
            if id(cur) in seen:
                continue
            seen.add(id(cur))
            out.update(cur.defined or ())
            todo.extend(by_name[l] for l in cur.libs if l in by_name)
        return out
    reported = infos
    if a.scope:
        reported = []
        for sc in a.scope:
            sp = os.path.realpath(root / sc)
            if not (sp == str(root.resolve()) or sp.startswith(str(root.resolve()) + os.sep)):
                findings.append(f"--scope {sc}: outside the tree")
                continue
            hits = [i for i in infos if str(root.resolve() / i.path) == sp or str(root.resolve() / i.path).startswith(sp + os.sep)]
            if not hits:
                findings.append(f"--scope {sc}: holds no ELF file, so nothing was checked there (a gate that looks at nothing proves nothing)")
            reported += [i for i in hits if i not in reported]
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
    for info in reported:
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
            if weak and a.weak_markers_ok and not info.symbols.get((fam, ver)):
                continue
            bad.append({"family": fam, "version": fmt(ver), "name": sorted(names)[0], "weak": weak,
                        "symbols": sorted(set(info.symbols.get((fam, ver), [])))})
        if allow is not None:
            extra = sorted(l for l in info.libs if not any(fnmatch.fnmatchcase(l, pat) for pat in allow)
                           and not (a.tree_needed_ok and l in tree_names))
            if extra:
                row["not_allowed_needed"] = extra
                for l in extra:
                    findings.append(f"{info.path}: depends on {l}, which is not in the allowed host-library list")
        if glibc_names is not None and info.dynamic:
            if info.defined is None:
                findings.append(f"{info.path}: its symbol table could not be sized, so its undefined symbols were not resolved")
            host_libs = [l for l in info.libs if not GLIBC_FILES.match(l) and l not in tree_names]  # may be where an unresolved symbol comes from
            provided = scope_defined(info) if info.plain else ()
            unresolved = sorted({n for n in info.plain if n not in provided and n not in glibc_names})
            if unresolved and not host_libs:
                row["unresolved"] = unresolved
                findings.append(f"{info.path}: {len(unresolved)} undefined symbol(s) with no version that no library it depends on defines and glibc {a.floor} does not export "
                                f"(a glibc symbol newer than the floor, lowered; fails at run time with 'undefined symbol'): {', '.join(unresolved[:8])}" + (" ..." if len(unresolved) > 8 else ""))
            elif unresolved and host_names is not None:
                missing = [n for n in unresolved if n not in host_names]
                row["from_host_libs"] = {"libs": sorted(host_libs), "symbols": len(unresolved)}
                if missing:
                    findings.append(f"{info.path}: {len(missing)} undefined symbol(s) left to the host libraries ({', '.join(sorted(host_libs))}) "
                                    f"that the reference host does not export (loading fails with 'undefined symbol' there): {', '.join(missing[:8])}" + (" ..." if len(missing) > 8 else ""))
            elif unresolved:
                row["from_host_libs"] = {"libs": sorted(host_libs), "symbols": len(unresolved)}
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
    for i in reported:
        for k, v in i.max.items():
            overall[k] = max(overall.get(k, ()), v)
    print(f"{len(reported)} ELF files; highest " + (", ".join(f"{k} {fmt(v)}" for k, v in sorted(overall.items())) or "none")
          + f"; floor GLIBC {a.floor}: " + ("PASS" if ok else f"FAIL ({len(findings)} findings)"))
    print("Not covered: libraries opened with dlopen() at run time (their names are not in the file)"
          + ".")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
