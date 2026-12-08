#!/usr/bin/env python3
"""Fail when a packaged tree still depends on a Nix store, or carries a secret.

  tools/check-no-nix.py DIR [--allow-data-strings FILE] [--strict-home]

Every regular file under DIR is looked at (symlinks are a finding: a Velopack payload holds files):
  * the bytes of EVERY file, ELF or not, for "/nix/" and "/nix" paths (compiled-in config and
    plugin directories fail at run time once /nix is gone);
  * ELF files also: interpreter, NEEDED, RPATH and RUNPATH must not name /nix (never excused);
  * Godot packs (.pck): each packed file is read out of the pack and scanned, and tokenized
    GDScript (GDSC, zstd inside) is decompressed first. A pack member that cannot be read (encrypted,
    no zstd module, a declared range outside the pack, an unparsable directory) is a finding: a
    green result means every runtime byte was looked at;
  * zip containers (.nupkg, .zip): every member is scanned;
  * key material: *.pem, *.key, *.p12, *.pfx, id_rsa*, or a PEM private key block (header plus base64 body) in any file is a finding;
  * builder home paths ("/home/<user>/" compiled in by cargo/cmake, mostly panic locations) are
    reported as warnings; --strict-home makes them findings.
A line in the allow file ("relative/path: reason") excuses the byte-string scan for that file only.
The output ends with what was NOT scanned (compressed ELF sections), so a
green result says what it covered. Exit 1 on any finding. Only compressed ELF sections are still reported as not scanned (debug data).
"""
import io
import re
import struct
import subprocess
import sys
import zipfile
from pathlib import Path

# "/nix/" anywhere, or a bare "/nix" followed by anything that is not a word character: the end of a path, a
# quote, whitespace, `&`, `$`, `{`, `*`, `.`, `-` and so on (/nix${p:-/profiles}/bin is /nix/profiles/bin once run;
# `mountpoint -q /nix&&exit 1` passes /nix itself). This is the union of the pattern main had (/nix then / or a word
# boundary) and the shell cases added since. Only a word character or a high (non-ASCII) byte right after "/nix"
# (/nixos; random binary data such as a compressed table) is data that merely spells it; main's pattern also hit a
# high byte there, which was a false positive on real binaries and is the one deliberate difference.
PAT = re.compile(rb"/nix(?:/|(?![A-Za-z0-9_\x80-\xff]))")
HOME = re.compile(rb"/(?:home|Users)/[A-Za-z0-9_.-]+/")
# the one literal exempted: a comment in mpv's bundled Lua, not a path. Only this exact string is removed
# before counting, so any other path under the same directory is still a finding.
HOME_BENIGN = b"fs-root/home/dos-drive/builtin"
KEY_NAMES = (".pem", ".key", ".p12", ".pfx")
KEY_BODY = re.compile(rb"-----BEGIN [A-Z ]*PRIVATE KEY-----\s*[A-Za-z0-9+/=\r\n]{40,}")  # the header alone appears in TLS libraries


# Libraries that carry well-known test keys of their own (self-test vectors compiled in). Matched by file
# name; anything else with a private-key block is a finding.
TEST_KEY_LIBS = ("libgnutls.so",)


def dyn(path: Path) -> list[str]:
    out = []
    for flag in ("--print-interpreter", "--print-needed", "--print-rpath"):
        p = subprocess.run(["patchelf", flag, str(path)], text=True, capture_output=True)
        if p.returncode == 0:
            out += p.stdout.split("\n")
        elif "not an ELF" not in p.stderr and "cannot find section" not in p.stderr and "no dynamic" not in p.stderr:
            out.append(f"<patchelf {flag} failed: {p.stderr.strip()[:80]}>")
    return [l for l in out if l]


def pck_entries(data: bytes):
    """Yield (path, bytes) of a Godot 4 pack. Packs may be embedded at the end of an executable;
    ours are stand-alone."""
    if data[:4] != b"GDPC":
        raise ValueError("not a GDPC pack")
    fmt, vmaj, vmin, vpat, flags = struct.unpack_from("<IIIII", data, 4)
    pos = 4 + 4 * 5
    (base,) = struct.unpack_from("<Q", data, pos)
    pos += 8
    dir_off = None
    if fmt >= 2:
        (dir_off,) = struct.unpack_from("<Q", data, pos)
        pos += 8
    pos += 16 * 4  # reserved
    if dir_off:
        pos = dir_off
    (count,) = struct.unpack_from("<I", data, pos)
    pos += 4
    if flags & 1:
        raise ValueError("encrypted pack directory")
    for _ in range(count):
        (plen,) = struct.unpack_from("<I", data, pos)
        pos += 4
        path = data[pos:pos + plen].split(b"\0")[0].decode("utf8", "replace")
        pos += plen
        off, size = struct.unpack_from("<QQ", data, pos)
        pos += 16 + 16  # offset, size, md5
        (eflags,) = struct.unpack_from("<I", data, pos)
        pos += 4
        if eflags & 1:
            yield path, None  # encrypted
            continue
        if base + off + size > len(data):
            raise ValueError(f"member {path} declares bytes {base + off}..{base + off + size} past the end of the pack ({len(data)})")
        yield path, data[base + off: base + off + size]


def gdsc(body: bytes):
    """Tokenized GDScript: 'GDSC', version, decompressed size (0: not compressed), payload."""
    if body[:4] != b"GDSC":
        return body, True
    (ver, dsize) = struct.unpack_from("<II", body, 4)
    if dsize == 0:
        return body, True
    payload = body[12:]
    try:
        from compression import zstd  # Python 3.14
        dec = zstd.decompress
    except ImportError:
        try:
            import zstandard
            dec = lambda b: zstandard.ZstdDecompressor().decompress(b, max_output_size=dsize)
        except ImportError:
            return body, False
    try:
        out = dec(payload)
    except Exception as e:  # a damaged member is unread content too
        raise ValueError(f"GDSC member does not decompress ({e})")
    if len(out) != dsize:
        raise ValueError(f"GDSC member decompresses to {len(out)} bytes, declared size is {dsize}")
    return out, True


def main() -> int:
    args = sys.argv[1:]
    allow: dict[str, str] = {}
    strict_home = "--strict-home" in args
    if strict_home:
        args.remove("--strict-home")
    if "--allow-data-strings" in args:
        i = args.index("--allow-data-strings")
        for line in Path(args[i + 1]).read_text().splitlines():
            if ":" in line and not line.startswith("#"):
                k, v = line.split(":", 1)
                allow[k.strip()] = v.strip()
        del args[i:i + 2]
    root = Path(args[0])
    bad: list[str] = []
    warn: dict[str, int] = {}
    unscanned: list[str] = []
    n = pck_files = zip_members = 0

    def scan(rel: str, data: bytes, kind: str) -> None:
        if rel not in allow:
            hits = sorted({m.group(0) + data[m.end():m.end() + 40].split(b"\0")[0] for m in PAT.finditer(data)})
            if hits:
                bad.append(f"{rel}: {len(hits)} /nix string(s) in {kind}, e.g. {hits[0][:70]!r}")
        if KEY_BODY.search(data) and not Path(rel.split("!")[0]).name.startswith(TEST_KEY_LIBS):
            bad.append(f"{rel}: contains key material ({kind})")
        h = len(HOME.findall(data.replace(HOME_BENIGN, b"")))
        if h:
            if strict_home:
                bad.append(f"{rel}: {h} builder home path(s) in {kind}")
            else:
                warn[rel] = warn.get(rel, 0) + h

    for f in sorted(root.rglob("*")):
        rel = str(f.relative_to(root))
        if f.is_symlink():
            bad.append(f"{rel}: symlink (not allowed in a Velopack payload)")
            continue
        if not f.is_file():
            continue
        n += 1
        if f.name.lower().endswith(KEY_NAMES) or f.name.startswith("id_rsa") or f.name.startswith("id_ed25519"):
            bad.append(f"{rel}: looks like a key file")
        data = f.read_bytes()
        if data[:4] == b"\x7fELF":
            for l in dyn(f):
                if "/nix" in l:
                    bad.append(f"{rel}: dynamic section names {l[:100]}")
                if l.startswith("<patchelf"):
                    bad.append(f"{rel}: {l}")
            sec = subprocess.run(["readelf", "-SW", str(f)], text=True, capture_output=True).stdout
            if re.search(r"\s[A-Z]*C[A-Z]*\s+\d+\s+\d+\s+\d+\s*$", sec, re.M):
                unscanned.append(f"{rel}: compressed ELF section(s)")
        scan(rel, data, "the file")
        if f.suffix == ".pck":
            try:
                for path, body in pck_entries(data):
                    pck_files += 1
                    if body is None:
                        bad.append(f"{rel}!{path}: encrypted pack member, its content cannot be read")
                        continue
                    body, ok = gdsc(body)
                    if not ok:
                        bad.append(f"{rel}!{path}: compressed GDScript tokens and no zstd module to read them (Python 3.14 compression.zstd or zstandard)")
                    scan(f"{rel}!{path}", body, "a packed file")
            except (ValueError, struct.error) as e:
                bad.append(f"{rel}: could not read the pack ({e})")
        elif f.suffix in (".nupkg", ".zip") or data[:2] == b"PK":
            try:
                with zipfile.ZipFile(io.BytesIO(data)) as z:
                    for m in z.infolist():
                        if not m.is_dir():
                            zip_members += 1
                            scan(f"{rel}!{m.filename}", z.read(m), "a zip member")
            except zipfile.BadZipFile:
                unscanned.append(f"{rel}: not a readable zip")
    for b in bad:
        print("FAIL", b)
    for k, v in sorted(warn.items()):
        print(f"warn {k}: {v} builder home path(s) (build with --remap-path-prefix to remove)")
    print(f"scanned: {n} files, {pck_files} packed files, {zip_members} zip members")
    if unscanned:
        print(f"NOT scanned ({len(unscanned)}):")
        for u in unscanned[:20]:
            print("  ", u)
    else:
        print("NOT scanned: nothing listed (compressed ELF sections would be)")
    print(f"check-no-nix: {n} files under {root}, {len(bad)} finding(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
