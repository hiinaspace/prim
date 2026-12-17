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

import os
TOOL = Path(os.environ.get("CHECK_GLIBC_FLOOR_TOOL") or Path(__file__).resolve().parent / "check-glibc-floor.py")


def build_elf(needs, undefined=(), little=True, elf_class=2, dt_needed=None, ptdyn=True, interp=False, end_marker=True, split=False,
              defined=(), machine=62, verneednum=None, cnt_override=None, versym_index=None):
    """A minimal ELF64 shared object laid out the way the loader reads it: program headers (one PT_LOAD over the
    whole file, vaddr = file offset, and a PT_DYNAMIC) and the tables its DT_* entries name. There is no section
    header table at all, which is what a hostile or stripped file may look like.

    needs: list of (soname, [(version name, weak flag)]); the i-th version gets index 2 + i overall.
    undefined: list of (symbol name, version name or None).
    dt_needed: list of DT_NEEDED sonames (None for none).
    ptdyn: False drops the PT_DYNAMIC program header; interp adds a PT_INTERP.
    defined: names of defined dynamic symbols. machine: e_machine. verneednum / cnt_override: lie about DT_VERNEEDNUM
    (False omits the entry) or the first record's vn_cnt. versym_index: {symbol name: raw VERSYM value}.
    split: two adjacent PT_LOADs (cut inside the string table), the way patchelf lays a file out after set-rpath.
    """
    assert little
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
        verneed += struct.pack("<HHIII", 1, cnt_override if (cnt_override is not None and fi == 0) else len(versions), file_off, aux_off, vn_next)
        for vi, (vname, weak) in enumerate(versions):
            index[vname] = other
            anext = 16 if vi < len(versions) - 1 else 0
            verneed += struct.pack("<IHHII", 0, 2 if weak else 0, other, s(vname), anext)
            other += 1
    needed_offs = [s(so) for so in (dt_needed or ())]
    dynsym = bytearray(struct.pack("<IBBHQQ", 0, 0, 0, 0, 0, 0))
    versym = bytearray(struct.pack("<H", 0))
    for name, ver in undefined:
        dynsym += struct.pack("<IBBHQQ", s(name), 0x12, 0, 0, 0, 0)  # GLOBAL FUNC, shndx 0 = undefined
        versym += struct.pack("<H", (versym_index or {}).get(name, index[ver] if ver else 1))
    for name in defined:
        dynsym += struct.pack("<IBBHQQ", s(name), 0x12, 0, 1, 0x1000, 0)
        versym += struct.pack("<H", 1)
    nsyms = 1 + len(undefined) + len(defined)
    hashtab = struct.pack("<II", 1, nsyms) + struct.pack("<I", 0) + struct.pack("<I", 0) * nsyms  # nbucket 1, nchain nsyms

    phnum = 1 + (1 if split else 0) + (1 if ptdyn else 0) + (1 if interp else 0)
    body_start = 64 + 56 * phnum
    body = bytearray()
    where = {}

    def place(name, data, align=8):
        while (body_start + len(body)) % align:
            body.append(0)
        where[name] = body_start + len(body)
        body.extend(data)

    place("dynstr", strtab, 1)
    place("dynsym", dynsym)
    place("versym", versym, 2)
    place("verneed", verneed)
    place("hash", hashtab, 4)
    ndyn = len(needed_offs) + 8
    place("dynamic", bytes(16 * ndyn))
    dynamic = bytearray()
    for off in needed_offs:
        dynamic += struct.pack("<qQ", 1, off)
    for tag, val in ((4, where["hash"]), (5, where["dynstr"]), (10, len(strtab)), (6, where["dynsym"]),
                     (0x6FFFFFF0, where["versym"]), (0x6FFFFFFE, where["verneed"]), (0x6FFFFFFF, len(needs) if verneednum is None else verneednum)):
        if tag == 0x6FFFFFFF and (verneednum is False or (verneednum is None and not needs)):
            continue
        if tag == 0x6FFFFFFE and not needs:
            continue
        dynamic += struct.pack("<qQ", tag, val)
    dynamic += struct.pack("<qQ", 0 if end_marker else 0x7FFFFFFF, 0)
    off = where["dynamic"] - body_start
    body[off:off + len(dynamic)] = dynamic
    total = body_start + len(body)
    if split:
        cut = where["dynstr"] + 5
        phs = struct.pack("<IIQQQQQQ", 1, 5, 0, 0, 0, cut, cut, 0x1000)
        phs += struct.pack("<IIQQQQQQ", 1, 5, cut, cut, cut, total - cut, total - cut, 0x1000)
    else:
        phs = struct.pack("<IIQQQQQQ", 1, 5, 0, 0, 0, total, total, 0x1000)  # PT_LOAD, R+X, whole file
    if ptdyn:
        phs += struct.pack("<IIQQQQQQ", 2, 6, where["dynamic"], where["dynamic"], where["dynamic"], len(dynamic), len(dynamic), 8)
    if interp:
        phs += struct.pack("<IIQQQQQQ", 3, 4, 0, 0, 0, 0, 0, 1)
    header = bytearray(b"\x7fELF" + bytes([elf_class, 1, 1, 0]) + bytes(8))
    header += struct.pack("<HHIQQQIHHHHHH", 3, machine, 1, 0, 64, 0, 0, 64, 56, phnum, 64, 0, 0)
    return bytes(header) + phs + bytes(body)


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

    def test_table_spanning_two_adjacent_load_segments_is_read(self):
        # patchelf --set-rpath moves the tables into new PT_LOADs that sit next to each other; a table may
        # start in one and end in the next. The loader maps both, so the checker must read across them.
        tool = load_tool()
        data = build_elf([("libc.so.6", [("GLIBC_2.38", False)])], [("x", "GLIBC_2.38")], split=True)
        info = tool.analyze(self.write("s.so", data))
        self.assertFalse(info.error)
        self.assertEqual(info.max["GLIBC"], (2, 38))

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


class FailsClosed(Fixtures):
    """A file the loader reads but this checker could not may never count as clean."""

    def test_a_file_with_no_section_table_is_still_checked(self):
        self.write("libprim_native.so", build_elf([("libc.so.6", [("GLIBC_2.38", False)])], [("__isoc23_strtol", "GLIBC_2.38")]))
        r = run(self.dir, "--floor", "2.34")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("__isoc23_strtol", r.stdout)

    def test_glibc_private_and_unknown_glibc_names_are_errors(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.17", False), ("GLIBC_PRIVATE", False)])]))
        r = run(self.dir, "--floor", "2.34")
        self.assertEqual(r.returncode, 1)
        self.assertIn("GLIBC_PRIVATE", r.stdout)

    def test_other_libraries_own_version_names_are_listed_not_errors(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)]), ("libasound.so.2", [("ALSA_0.9", False)])]))
        self.assertEqual(run(self.dir, "--floor", "2.34").returncode, 0)

    def test_an_elf32_file_is_an_error_not_a_skip(self):
        self.write("x32.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)])], elf_class=1))
        r = run(self.dir, "--floor", "2.34")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("x32.so", r.stdout)

    def test_a_dynamic_section_without_an_end_marker_is_an_error(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.17", False)])], end_marker=False))
        self.assertEqual(run(self.dir, "--floor", "2.34").returncode, 1)

    def test_an_interpreter_without_a_dynamic_segment_is_an_error(self):
        self.write("a", build_elf([("libc.so.6", [("GLIBC_2.38", False)])], ptdyn=False, interp=True))
        self.assertEqual(run(self.dir, "--floor", "2.34").returncode, 1)

    def test_a_symlink_that_leaves_the_tree_is_a_finding(self):
        out = tempfile.TemporaryDirectory()
        try:
            real = Path(out.name) / "libbad.so"
            real.write_bytes(build_elf([("libc.so.6", [("GLIBC_2.38", False)])]))
            self.write("prim", build_elf([("libc.so.6", [("GLIBC_2.17", False)])]))
            (self.dir / "libbad.so").symlink_to(real)
            r = run(self.dir, "--floor", "2.34")
            self.assertEqual(r.returncode, 1, r.stdout)
            self.assertIn("libbad.so", r.stdout)
            self.assertIn("leaves the tree", r.stdout)
        finally:
            out.cleanup()


class Expect(Fixtures):
    def good(self):
        return build_elf([("libc.so.6", [("GLIBC_2.17", False)])], dt_needed=["libc.so.6"])

    def test_expected_files_that_are_present_pass(self):
        self.write("prim", self.good())
        self.write("engine/libprim_native.so", self.good())
        r = run(self.dir, "--floor", "2.34", "--expect", "prim", "--expect", "engine/libprim_native.so")
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_a_missing_expected_file_fails(self):
        self.write("prim", self.good())
        r = run(self.dir, "--floor", "2.34", "--expect", "prim", "--expect", "libprim_native.so")
        self.assertEqual(r.returncode, 1)
        self.assertIn("libprim_native.so: expected file is missing", r.stdout)

    def test_an_expected_file_that_is_text_fails(self):
        self.write("prim", self.good())
        self.write("libprim_native.so", b"not an elf file")
        r = run(self.dir, "--floor", "2.34", "--expect", "libprim_native.so")
        self.assertEqual(r.returncode, 1)
        self.assertIn("not an ELF file", r.stdout)

    def test_an_expected_symlink_to_outside_the_tree_fails(self):
        out = tempfile.TemporaryDirectory()
        try:
            real = Path(out.name) / "libprim_native.so"
            real.write_bytes(self.good())
            self.write("prim", self.good())
            (self.dir / "libprim_native.so").symlink_to(real)
            r = run(self.dir, "--floor", "2.34", "--expect", "libprim_native.so")
            self.assertEqual(r.returncode, 1)
            self.assertIn("leaves the tree", r.stdout)
        finally:
            out.cleanup()

    def test_an_expected_symlink_inside_the_tree_is_checked_as_its_target(self):
        self.write("real/libprim_native.so", build_elf([("libc.so.6", [("GLIBC_2.38", False)])]))
        (self.dir / "libprim_native.so").symlink_to("real/libprim_native.so")
        r = run(self.dir, "--floor", "2.34", "--expect", "libprim_native.so")
        self.assertEqual(r.returncode, 1)
        self.assertIn("GLIBC_2.38", r.stdout)

    def test_only_expected_leaves_other_files_out_of_scope(self):
        self.write("prim", self.good())
        self.write("video/libbig.so", build_elf([("libc.so.6", [("GLIBC_2.44", True)])]))
        self.assertEqual(run(self.dir, "--floor", "2.34", "--expect", "prim").returncode, 1)  # the whole tree is checked
        r = run(self.dir, "--floor", "2.34", "--expect", "prim", "--only-expected")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("1 ELF files", r.stdout)
        self.assertEqual(run(self.dir, "--floor", "2.34", "--only-expected").returncode, 2)  # nothing named: a usage error

    def test_only_expected_with_a_missing_file_names_it(self):
        self.write("other.so", self.good())
        r = run(self.dir, "--floor", "2.34", "--expect", "prim", "--only-expected")
        self.assertEqual(r.returncode, 1)
        self.assertIn("prim: expected file is missing", r.stdout)

    def test_only_expected_still_fails_a_named_file_over_the_floor(self):
        self.write("prim", build_elf([("libc.so.6", [("GLIBC_2.38", False)])]))
        self.assertEqual(run(self.dir, "--floor", "2.34", "--expect", "prim", "--only-expected").returncode, 1)

    def test_an_expected_file_that_cannot_be_read_fails_and_says_so(self):
        self.write("prim", self.good()[:100])
        r = run(self.dir, "--floor", "2.34", "--expect", "prim")
        self.assertEqual(r.returncode, 1)
        self.assertIn("could not be checked", r.stdout)


class LoaderWalk(Fixtures):
    """What the loader would do with the file, where the first reviewers' hand-built files differ from a clean one."""

    def info(self, name, **kw):
        return load_tool().analyze(self.write(name, build_elf(**kw)))

    def test_a_non_x86_64_file_is_an_error(self):
        i = self.info("arm.so", needs=OK2, machine=183)  # EM_AARCH64
        self.assertIn("x86-64", i.error)

    def test_aux_chain_longer_than_vn_cnt_is_an_error(self):
        # vn_cnt says 1 (GLIBC_2.34) but vna_next leads on to GLIBC_2.38: the loader follows the link
        i = self.info("c.so", needs=[("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_2.38", False)])], cnt_override=1)
        self.assertTrue(i.error)

    def test_record_chain_longer_than_verneednum_is_an_error(self):
        i = self.info("n.so", needs=[("libc.so.6", [("GLIBC_2.34", False)]), ("libm.so.6", [("GLIBC_2.38", False)])], verneednum=1)
        self.assertTrue(i.error)

    def test_verneed_without_a_count_is_an_error(self):
        for count in (False, 0):
            with self.subTest(count=count):
                i = self.info("z.so", needs=OK2, verneednum=count)
                self.assertTrue(i.error)

    def test_a_consistent_chain_still_reads(self):
        i = self.info("ok.so", needs=[("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_2.17", False)]), ("libm.so.6", [("GLIBC_2.2.5", False)])])
        self.assertFalse(i.error)
        self.assertEqual(i.max["GLIBC"], (2, 34))

    def test_undefined_symbol_with_unresolvable_version_index_is_an_error(self):
        i = self.info("v.so", needs=OK2, undefined=[("foo", "GLIBC_2.34")], versym_index={"foo": 7})
        self.assertIn("version index 7", i.error)

    def test_hidden_bit_is_masked_when_resolving(self):
        i = self.info("h.so", needs=OK2, undefined=[("foo", "GLIBC_2.34")], versym_index={"foo": 0x8002})
        self.assertFalse(i.error)
        self.assertEqual(i.symbols[("GLIBC", (2, 34))], ["foo"])

    def test_defined_symbols_are_listed(self):
        i = self.info("d.so", needs=OK2, defined=["main", "x"], undefined=[("foo", "GLIBC_2.34")])
        self.assertEqual(i.defined, ["main", "x"])


SYMBOLS = Path(__file__).resolve().parent / "data" / "glibc-2.39-symbols.txt"


class LoweredSymbols(Fixtures):
    """The bug that shipped: libglib.so carried `free_aligned_sized` with no version (a glibc 2.43 symbol whose tag a
    packer removed), so every version-need check passed and Ubuntu 24.04's loader said `undefined symbol`."""

    LIBC = [("libc.so.6", [("GLIBC_2.34", False)])]

    def run_tree(self, *extra):
        return run(self.dir, "--floor", "2.39", "--glibc-symbols", str(SYMBOLS), "--allow-needed", "libc.so.6", "--tree-needed-ok", *extra)

    def test_the_version_check_alone_misses_it(self):
        self.write("bin/libglib.so", build_elf(self.LIBC, [("free_aligned_sized", None)], dt_needed=["libc.so.6"]))
        self.assertEqual(run(self.dir, "--floor", "2.39", "--allow-needed", "libc.so.6").returncode, 0)

    def test_a_lowered_symbol_glibc_at_the_floor_lacks_fails(self):
        self.write("bin/libglib.so", build_elf(self.LIBC, [("free_aligned_sized", None), ("memcpy", "GLIBC_2.34")], dt_needed=["libc.so.6"]))
        r = self.run_tree()
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("libglib.so", r.stdout)
        self.assertIn("free_aligned_sized", r.stdout)
        self.assertNotIn("memcpy", r.stdout)

    def test_it_passes_when_a_file_of_the_tree_defines_the_symbol(self):
        self.write("bin/libglib.so", build_elf(self.LIBC, [("free_aligned_sized", None)], dt_needed=["libc.so.6", "libprim-compat.so"]))
        self.write("lib/libprim-compat.so", build_elf(self.LIBC, defined=["free_aligned_sized"], dt_needed=["libc.so.6"]))
        r = self.run_tree()
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_a_definition_in_a_file_the_library_does_not_depend_on_does_not_count(self):
        self.write("bin/libglib.so", build_elf(self.LIBC, [("free_aligned_sized", None)], dt_needed=["libc.so.6"]))
        self.write("lib/libprim-compat.so", build_elf(self.LIBC, defined=["free_aligned_sized"], dt_needed=["libc.so.6"]))
        r = self.run_tree()
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("free_aligned_sized", r.stdout)

    def test_a_definition_reached_through_a_dependency_counts(self):
        self.write("bin/libglib.so", build_elf(self.LIBC, [("free_aligned_sized", None)], dt_needed=["libc.so.6", "libmid.so"]))
        self.write("bin/libmid.so", build_elf(self.LIBC, dt_needed=["libc.so.6", "libprim-compat.so"]))
        self.write("lib/libprim-compat.so", build_elf(self.LIBC, defined=["free_aligned_sized"], dt_needed=["libc.so.6"]))
        self.assertEqual(self.run_tree().returncode, 0)

    def test_it_passes_for_a_symbol_glibc_at_the_floor_exports(self):
        self.write("bin/liba.so", build_elf(self.LIBC, [("strlcpy", None), ("inet_pton", None)], dt_needed=["libc.so.6"]))
        self.assertEqual(self.run_tree().returncode, 0)

    def test_an_unknown_symbol_is_left_to_a_host_library_the_file_names(self):
        self.write("bin/libmpv.so", build_elf(self.LIBC, [("vkCreateInstance", None)], dt_needed=["libc.so.6", "libvulkan.so.1"]))
        self.assertEqual(self.run_tree("--allow-needed", "libc.so.6,libvulkan.so.1").returncode, 0)
        self.write("bin/libmpv.so", build_elf(self.LIBC, [("vkCreateInstance", None)], dt_needed=["libc.so.6"]))
        r = self.run_tree()
        self.assertEqual(r.returncode, 1)
        self.assertIn("vkCreateInstance", r.stdout)

    def test_a_symbol_left_to_a_host_library_must_be_one_it_exports_on_the_oldest_host(self):
        """libass built against fontconfig 2.17 asked for FcConfigSetDefaultSubstitute; Ubuntu 24.04 has 2.15."""
        host = SYMBOLS.parent / "ubuntu-24.04-host-symbols.txt"
        allow = "libc.so.6,libfontconfig.so.1"
        self.write("bin/libass.so", build_elf(self.LIBC, [("FcDefaultSubstitute", None), ("FcInit", None)], dt_needed=["libc.so.6", "libfontconfig.so.1"]))
        self.assertEqual(self.run_tree("--allow-needed", allow, "--host-symbols", str(host)).returncode, 0)
        self.write("bin/libass.so", build_elf(self.LIBC, [("FcDefaultSubstitute", None), ("FcConfigSetDefaultSubstitute", None)], dt_needed=["libc.so.6", "libfontconfig.so.1"]))
        r = self.run_tree("--allow-needed", allow, "--host-symbols", str(host))
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("FcConfigSetDefaultSubstitute", r.stdout)
        self.assertNotIn("FcDefaultSubstitute,", r.stdout)
        self.assertEqual(self.run_tree("--allow-needed", allow).returncode, 0, "without the list a host library is trusted")

    def test_a_bundled_library_defines_what_its_neighbour_needs(self):
        self.write("bin/libass.so", build_elf(self.LIBC, [("hb_buffer_create", None)], dt_needed=["libc.so.6", "libharfbuzz.so.0"]))
        self.assertEqual(self.run_tree().returncode, 1, "a library that is neither bundled nor allowed is a finding")
        self.write("bin/libharfbuzz.so.0", build_elf(self.LIBC, defined=["hb_buffer_create"], dt_needed=["libc.so.6"]))
        self.assertEqual(self.run_tree().returncode, 0)

    def test_an_unreadable_manifest_is_a_usage_error(self):
        self.write("a.so", build_elf(self.LIBC, dt_needed=["libc.so.6"]))
        small = self.dir / "small.txt"
        small.write_text("memcpy\n")
        self.assertEqual(run(self.dir, "--floor", "2.39", "--glibc-symbols", str(small)).returncode, 2)
        self.assertEqual(run(self.dir, "--floor", "2.39", "--glibc-symbols", str(self.dir / "missing")).returncode, 2)


class Scope(Fixtures):
    def test_only_files_under_scope_are_reported_but_all_resolve(self):
        self.write("video/a.so", build_elf([("libc.so.6", [("GLIBC_2.34", False)])], dt_needed=["libc.so.6"]))
        self.write("other/b.so", build_elf([("libc.so.6", [("GLIBC_2.38", False)])], dt_needed=["libc.so.6"]))
        self.assertEqual(run(self.dir, "--floor", "2.34", "--scope", "video").returncode, 0)
        self.assertEqual(run(self.dir, "--floor", "2.34", "--scope", "other").returncode, 1)

    def test_a_scope_with_no_elf_file_fails(self):
        self.write("video/a.so", build_elf([("libc.so.6", [("GLIBC_2.34", False)])], dt_needed=["libc.so.6"]))
        (self.dir / "empty").mkdir()
        r = run(self.dir, "--floor", "2.34", "--scope", "empty")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("holds no ELF file", r.stdout)

    def test_a_scope_outside_the_tree_fails(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.34", False)])], dt_needed=["libc.so.6"]))
        self.assertEqual(run(self.dir, "--floor", "2.34", "--scope", "../x").returncode, 1)


class WeakMarkers(Fixtures):
    def test_a_weak_marker_nothing_is_bound_to_passes_only_with_the_flag(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_2.44", True)])], [("memcpy", "GLIBC_2.34")], dt_needed=["libc.so.6"]))
        self.assertEqual(run(self.dir, "--floor", "2.39").returncode, 1)
        self.assertEqual(run(self.dir, "--floor", "2.39", "--weak-markers-ok").returncode, 0)

    def test_a_weak_requirement_with_a_symbol_bound_to_it_still_fails(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_2.43", True)])], [("free_sized", "GLIBC_2.43")], dt_needed=["libc.so.6"]))
        r = run(self.dir, "--floor", "2.39", "--weak-markers-ok")
        self.assertEqual(r.returncode, 1)
        self.assertIn("free_sized", r.stdout)

    def test_gnu2_tls_abi_tag_counts_as_a_new_requirement(self):
        self.write("a.so", build_elf([("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_ABI_GNU2_TLS", False)])], dt_needed=["libc.so.6"]))
        r = run(self.dir, "--floor", "2.39")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertNotIn("not one this checker understands", r.stdout)


OK2 = [("libc.so.6", [("GLIBC_2.34", False)])]


if __name__ == "__main__":
    unittest.main()
