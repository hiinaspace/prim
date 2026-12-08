#!/usr/bin/env python3
"""Fixture tests for tools/check-no-nix.py: a green result must mean every runtime byte was read.

  python3 tools/test-check-no-nix.py        (needs patchelf and readelf on PATH, and Python 3.14
                                             compression.zstd or the zstandard module)
Exit 0 when every case behaves as stated.
"""
import struct, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
try:
    from compression import zstd
    compress = zstd.compress
except ImportError:
    import zstandard
    compress = lambda b: zstandard.ZstdCompressor().compress(b)

STORE = b"/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-hello/bin/hello"


def pck(members: list[tuple[str, bytes, int]], lie: int = 0) -> bytes:
    """A format-3 Godot pack. members: (path, bytes, entry flags). lie: add to the declared size."""
    dir_ = struct.pack("<I", len(members))
    body = b""
    for path, data, flags in members:
        pb = path.encode() + b"\0"
        pb += b"\0" * (-len(pb) % 4)
        dir_ += struct.pack("<I", len(pb)) + pb + struct.pack("<QQ", len(body), len(data) + lie) + b"\0" * 16 + struct.pack("<I", flags)
        body += data
    head = b"GDPC" + struct.pack("<IIIII", 3, 4, 7, 0, 0)
    base_pos = len(head)
    # header: base (Q), dir offset (Q), 16 reserved u32
    hdr_len = len(head) + 8 + 8 + 64
    dir_off = hdr_len + len(body)
    return head + struct.pack("<QQ", hdr_len, dir_off) + b"\0" * 64 + body + dir_


def gdsc(src: bytes) -> bytes:
    return b"GDSC" + struct.pack("<II", 100, len(src)) + compress(src)


NO_ZSTD = ("import sys, runpy; sys.modules['compression.zstd'] = None; sys.modules['zstandard'] = None; "
           "sys.argv = sys.argv[1:]; runpy.run_path(sys.argv[0], run_name='__main__')")


def check(files: dict[str, bytes], zstd_available: bool = True, flags: tuple = ()) -> tuple[int, str]:
    with tempfile.TemporaryDirectory() as t:
        for name, data in files.items():
            (Path(t) / name).write_bytes(data)
        cmd = [sys.executable, str(HERE / "check-no-nix.py"), *flags, t] if zstd_available else [sys.executable, "-c", NO_ZSTD, str(HERE / "check-no-nix.py"), *flags, t]
        p = subprocess.run(cmd, text=True, capture_output=True)
        return p.returncode, p.stdout + p.stderr


def main() -> int:
    ok = True

    def case(name, files, want_fail, needle="", zstd_available=True, flags=()):
        nonlocal ok
        rc, out = check(files, zstd_available, flags)
        good = (rc != 0) == want_fail and needle in out
        ok = ok and good
        print(f"{'ok  ' if good else 'FAIL'} {name}" + ("" if good else f"\n{out}"))

    case("four bytes that read /nix followed by a non-path byte in binary data pass", {"data.bin": b"\x00\x01/nix\xbbg Uk\xd2##\x00"}, False)
    case("/nixos-style words pass", {"x.txt": b"see /nixos for details\0"}, False)
    case("a bare /nix path ending a string is caught", {"x.bin": b"abc\0/nix\0def"}, True, "/nix")
    case("a /nix directory in a search list is caught", {"x.bin": b"/usr/lib:/nix:/opt\0"}, True, "/nix")
    case("the nix profile directory is caught", {"x.bin": b"/nix/profiles/default/etc/ssl/certs/ca-bundle.crt\0"}, True, "/nix")
    case("a shell expansion that builds /nix/profiles is caught", {"run.sh": b"#!/bin/sh\nexec /nix${p:-/profiles/default}/bin/tool\n"}, True, "/nix")
    case("a /nix followed by a command substitution is caught", {"run.sh": b"cd /nix$(echo)/x\n"}, True, "/nix")
    case("a /nix followed by a variable is caught", {"x.bin": b"\0/nix$PROFILE/bin\0"}, True, "/nix")
    case("a /nix followed by a glob is caught", {"x.bin": b"\0/nix*\0"}, True, "/nix")
    case("a shell test that passes exactly /nix to a command is caught", {"run.sh": b"#!/bin/sh\nmountpoint -q /nix&&exit 1\n"}, True, "/nix")
    case("markdown that ends a path with emphasis marks is caught, as on main", {"README.md": b"**See example.org/nix**\n"}, True, "/nix")
    case("a /nix followed by a dot or dash is caught, as on main", {"x.txt": b"\0/nix.\0/nix-\0"}, True, "/nix")
    case("clean pack passes", {"a.pck": pck([("res://x.gd", b"print(1)", 0)])}, False)
    case("plain store path in a packed file is caught", {"a.pck": pck([("res://x.txt", STORE, 0)])}, True, "/nix")
    case("store path inside compressed GDScript tokens is caught", {"a.pck": pck([("res://x.gdc", gdsc(b"load('" + STORE + b"')"), 0)])}, True, "/nix")
    case("clean compressed GDScript passes", {"a.pck": pck([("res://x.gdc", gdsc(b"print('hello world, long enough to compress ' * 4)"), 0)])}, False)
    case("compressed GDScript with no zstd module fails", {"a.pck": pck([("res://x.gdc", gdsc(b"print('hello world, long enough to compress ' * 4)"), 0)])}, True, "no zstd module", zstd_available=False)
    case("a compressed member that decompresses to the wrong size fails", {"a.pck": pck([("res://x.gdc", b"GDSC" + struct.pack("<II", 100, 5) + compress(b"print('hello world, long enough to compress ' * 4)"), 0)])}, True, "size")
    case("a compressed member shorter than declared fails", {"a.pck": pck([("res://x.gdc", b"GDSC" + struct.pack("<II", 100, 5000) + compress(b"print(1)"), 0)])}, True, "size")
    LUA = b"-- fs-root/home/dos-drive/builtin\n"
    case("the mpv Lua comment is not a strict-home finding", {"libmpv.txt": LUA}, False, flags=("--strict-home",))
    case("another path under the same directory is a strict-home finding", {"x.txt": b"/home/dos-drive/private/build.c\0"}, True, "home path", flags=("--strict-home",))
    case("the Lua comment does not hide a second path next to it", {"x.txt": LUA + b"/home/dos-drive/private/build.c\0"}, True, "home path", flags=("--strict-home",))
    case("a damaged compressed member fails", {"a.pck": pck([("res://x.gdc", b"GDSC" + struct.pack("<II", 100, 50) + b"not zstd at all", 0)])}, True)
    case("an encrypted member fails", {"a.pck": pck([("res://x.bin", b"\x01" * 32, 1)])}, True, "encrypted")
    case("a member whose range does not fit the pack fails", {"a.pck": pck([("res://x.gd", b"print(1)", 0)], lie=100000)}, True, "past the end")
    case("a truncated pack fails", {"a.pck": pck([("res://x.gd", b"print(1)" * 50, 0)])[:-40]}, True)
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
