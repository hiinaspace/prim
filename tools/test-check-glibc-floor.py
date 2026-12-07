#!/usr/bin/env python3
"""Tests for tools/check-glibc-floor.py, on tiny synthetic ELF files (no compiler needed).

  python3 tools/test-check-glibc-floor.py
"""
import importlib.util
import json
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parent / "check-glibc-floor.py"


def build_elf(needs, undefined=(), little=True, elf_class=2, dt_needed=None):
    """A minimal ELF64 shared object with .dynsym/.gnu.version/.gnu.version_r.

    needs: list of (soname, [(version name, weak flag)]); the i-th version gets index 2 + i overall.
    undefined: list of (symbol name, version name or None).
    dt_needed: None for no .dynamic section, else a list of DT_NEEDED sonames.
    """
    assert little and elf_class == 2
    strtab = bytearray(b"\0")

    def s(text):
        off = len(strtab)
        strtab.extend(text.encode() + b"\0")
        return off

    index = {}
    verneed = bytearray()
    other = 2
    for fi, (soname, versions) in enumerate(needs):
        file_off = s(soname)
        aux_off = 16
        vn_next = 16 + 16 * len(versions) if fi < len(needs) - 1 else 0
        verneed += struct.pack("<HHIII", 1, len(versions), file_off, aux_off, vn_next)
        for vi, (vname, weak) in enumerate(versions):
            index[vname] = other
            anext = 16 if vi < len(versions) - 1 else 0
            verneed += struct.pack("<IHHII", 0, 2 if weak else 0, other, s(vname), anext)
            other += 1
    dynamic = bytearray()
    for so in dt_needed or ():
        dynamic += struct.pack("<qQ", 1, s(so))  # DT_NEEDED
    dynamic += struct.pack("<qQ", 0, 0)
    dynsym = bytearray(struct.pack("<IBBHQQ", 0, 0, 0, 0, 0, 0))
    versym = bytearray(struct.pack("<H", 0))
    for name, ver in undefined:
        dynsym += struct.pack("<IBBHQQ", s(name), 0x12, 0, 0, 0, 0)  # GLOBAL FUNC, shndx 0 = undefined
        versym += struct.pack("<H", index[ver] if ver else 1)
    shstr = bytearray(b"\0")
    names = {}
    for n in (".dynsym", ".gnu.version", ".gnu.version_r", ".dynstr", ".shstrtab", ".dynamic"):
        names[n] = len(shstr)
        shstr += n.encode() + b"\0"

    body = bytearray()
    layout = {}

    def place(name, data, align=8):
        while (0x40 + len(body)) % align:
            body.append(0)
        layout[name] = (0x40 + len(body), len(data))
        body.extend(data)

    place(".dynstr", strtab, 1)
    place(".dynsym", dynsym)
    place(".gnu.version", versym, 2)
    place(".gnu.version_r", verneed)
    place(".shstrtab", shstr, 1)
    if dt_needed is not None:
        place(".dynamic", dynamic)
    while (0x40 + len(body)) % 8:
        body.append(0)
    shoff = 0x40 + len(body)
    # section indexes: 0 null, 1 dynstr, 2 dynsym, 3 versym, 4 verneed, 5 shstrtab
    spec = [
        (".dynstr", 3, 0, 0, 0, 1, 0),
        (".dynsym", 11, 1, 1, 24, 8, 8),  # info: first non-local symbol index 1
        (".gnu.version", 0x6FFFFFFF, 2, 0, 2, 2, 0),
        (".gnu.version_r", 0x6FFFFFFE, 1, len(needs), 0, 8, 0),
        (".shstrtab", 3, 0, 0, 0, 1, 0),
    ]
    if dt_needed is not None:
        spec.append((".dynamic", 6, 1, 0, 16, 8, 0))
    sh = bytearray(64)
    for name, typ, link, info, entsize, align, _ in spec:
        off, size = layout[name]
        sh += struct.pack("<IIQQQQIIQQ", names[name], typ, 2, 0, off, size, link, info, align, entsize)
    # .dynsym's sh_link is .dynstr (1); .gnu.version links to .dynsym (2)
    header = bytearray(b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8))
    header += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, 0, shoff, 0, 64, 0, 0, 64, len(spec) + 1, 5)
    return bytes(header) + bytes(body) + bytes(sh)


def load_tool():
    spec = importlib.util.spec_from_file_location("check_glibc_floor", TOOL)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def run(directory, *args):
    return subprocess.run([sys.executable, "-I", str(TOOL), str(directory), *args], text=True, capture_output=True)


class Fixtures(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, name, data):
        p = self.dir / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
        return p


class Parse(Fixtures):
    def test_reports_max_per_family_and_symbols(self):
        tool = load_tool()
        elf = build_elf(
            [("libc.so.6", [("GLIBC_2.2.5", False), ("GLIBC_2.38", False), ("GLIBC_2.17", False)]),
             ("libstdc++.so.6", [("GLIBCXX_3.4.29", False), ("CXXABI_1.3.13", False)])],
            [("memcpy", "GLIBC_2.17"), ("__isoc23_strtol", "GLIBC_2.38"), ("_ZNSt6thread6_StateD1Ev", "GLIBCXX_3.4.29")])
        p = self.write("a.so", elf)
        info = tool.analyze(p)
        self.assertEqual(info.max["GLIBC"], (2, 38))
        self.assertEqual(info.max["GLIBCXX"], (3, 4, 29))
        self.assertEqual(info.max["CXXABI"], (1, 3, 13))
        self.assertEqual(info.symbols[("GLIBC", (2, 38))], ["__isoc23_strtol"])

    def test_weak_tag_is_flagged(self):
        tool = load_tool()
        p = self.write("w.so", build_elf([("libc.so.6", [("GLIBC_2.42", True)])]))
        info = tool.analyze(p)
        self.assertEqual(info.max["GLIBC"], (2, 42))
        self.assertIn(("GLIBC", (2, 42)), info.weak)

    def test_non_elf_and_text_are_skipped(self):
        tool = load_tool()
        self.assertIsNone(tool.analyze(self.write("t.txt", b"hello GLIBC_2.99")))

    def test_truncated_elf_is_an_error_not_a_pass(self):
        tool = load_tool()
        data = build_elf([("libc.so.6", [("GLIBC_2.38", False)])])
        info = tool.analyze(self.write("cut.so", data[:100]))
        self.assertTrue(info.error)


class Cli(Fixtures):
    def test_passes_at_or_below_floor(self):
        self.write("ok.so", build_elf([("libc.so.6", [("GLIBC_2.31", False)])]))
        r = run(self.dir, "--floor", "2.31")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_fails_above_floor_and_names_file_and_symbol(self):
        self.write("sub/bad.so", build_elf([("libc.so.6", [("GLIBC_2.38", False)])], [("__isoc23_strtol", "GLIBC_2.38")]))
        r = run(self.dir, "--floor", "2.31")
        self.assertEqual(r.returncode, 1)
        self.assertIn("sub/bad.so", r.stdout)
        self.assertIn("GLIBC_2.38", r.stdout)
        self.assertIn("__isoc23_strtol", r.stdout)

    def test_weak_tag_above_floor_fails_by_default_and_passes_with_allow_weak(self):
        self.write("w.so", build_elf([("libc.so.6", [("GLIBC_2.42", True)])]))
        r = run(self.dir, "--floor", "2.31")
        self.assertEqual(r.returncode, 1)
        self.assertIn("weak", r.stdout)
        r = run(self.dir, "--floor", "2.31", "--allow-weak")
        self.assertEqual(r.returncode, 0)
        self.assertIn("weak", r.stdout)  # still listed

    def test_glibcxx_and_cxxabi_floors(self):
        self.write("cxx.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)]),
                                        ("libstdc++.so.6", [("GLIBCXX_3.4.30", False), ("CXXABI_1.3.13", False)])]))
        self.assertEqual(run(self.dir, "--floor", "2.31").returncode, 0)  # C++ families not enforced unless asked
        r = run(self.dir, "--floor", "2.31", "--glibcxx-floor", "3.4.28")
        self.assertEqual(r.returncode, 1)
        self.assertIn("GLIBCXX_3.4.30", r.stdout)
        r = run(self.dir, "--floor", "2.31", "--glibcxx-floor", "3.4.30", "--cxxabi-floor", "1.3.12")
        self.assertEqual(r.returncode, 1)
        self.assertIn("CXXABI_1.3.13", r.stdout)

    def test_relr_abi_tag_counts_as_2_36(self):
        self.write("relr.so", build_elf([("libc.so.6", [("GLIBC_2.2.5", False), ("GLIBC_ABI_DT_RELR", False)])]))
        self.assertEqual(run(self.dir, "--floor", "2.35").returncode, 1)
        self.assertEqual(run(self.dir, "--floor", "2.36").returncode, 0)

    def test_corrupt_elf_fails(self):
        data = build_elf([("libc.so.6", [("GLIBC_2.17", False)])])
        self.write("cut.so", data[:100])
        r = run(self.dir, "--floor", "2.31")
        self.assertEqual(r.returncode, 1)
        self.assertIn("cut.so", r.stdout)

    def test_empty_directory_and_no_elf_is_an_error(self):
        self.write("a.txt", b"x")
        r = run(self.dir, "--floor", "2.31")
        self.assertEqual(r.returncode, 2)

    def test_json_output(self):
        self.write("ok.so", build_elf([("libc.so.6", [("GLIBC_2.31", False)])]))
        r = run(self.dir, "--floor", "2.31", "--json")
        data = json.loads(r.stdout)
        self.assertEqual(data["files"][0]["max"]["GLIBC"], "2.31")
        self.assertTrue(data["ok"])

    def test_symlinks_are_not_followed_twice(self):
        real = self.write("real.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)])]))
        (self.dir / "link.so").symlink_to(real)
        r = run(self.dir, "--floor", "2.31", "--json")
        self.assertEqual(len(json.loads(r.stdout)["files"]), 1)

    def test_allow_needed_rejects_a_library_outside_the_host_list(self):
        self.write("bin/prim", build_elf([("libc.so.6", [("GLIBC_2.17", False)])],
                                         dt_needed=["libasound.so.2", "libm.so.6", "libc.so.6", "libstdc++.so.6"]))
        allow = "libc.so.6,libm.so.6,libasound.so.2"
        self.assertEqual(run(self.dir, "--floor", "2.34").returncode, 0)  # not enforced unless asked
        r = run(self.dir, "--floor", "2.34", "--allow-needed", allow)
        self.assertEqual(r.returncode, 1)
        self.assertIn("libstdc++.so.6", r.stdout)
        self.assertIn("bin/prim", r.stdout)
        self.assertNotIn("FAIL bin/prim: needs library libasound", r.stdout)
        r = run(self.dir, "--floor", "2.34", "--allow-needed", allow + ",libstdc++.so.*")
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_allow_needed_rejects_an_absolute_store_path_needed(self):
        self.write("x.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)])],
                                     dt_needed=["/nix/store/aaaa-alsa/lib/libasound.so.2", "libc.so.6"]))
        r = run(self.dir, "--floor", "2.34", "--allow-needed", "libc.so.6,libasound.so.2")
        self.assertEqual(r.returncode, 1)
        self.assertIn("/nix/store/aaaa-alsa/lib/libasound.so.2", r.stdout)

    def test_allow_needed_with_no_dynamic_section_in_a_file_with_dependencies_is_not_silent(self):
        # a file whose version needs name libstdc++ but has no .dynamic is read from the verneed file names
        self.write("y.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)]),
                                      ("libstdc++.so.6", [("GLIBCXX_3.4.20", False)])]))
        r = run(self.dir, "--floor", "2.34", "--allow-needed", "libc.so.6")
        self.assertEqual(r.returncode, 1)
        self.assertIn("libstdc++.so.6", r.stdout)

    def test_symbol_needing_a_newer_version_fails_the_floor_even_when_needed_list_is_clean(self):
        self.write("z.so", build_elf([("libc.so.6", [("GLIBC_2.17", False), ("GLIBC_2.38", False)])],
                                     [("__isoc23_strtol", "GLIBC_2.38")], dt_needed=["libc.so.6"]))
        r = run(self.dir, "--floor", "2.34", "--allow-needed", "libc.so.6")
        self.assertEqual(r.returncode, 1)
        self.assertIn("__isoc23_strtol", r.stdout)


if __name__ == "__main__":
    unittest.main()
