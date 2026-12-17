#!/usr/bin/env python3
"""Classification tests for tools/ci-select.py (no cargo needed): python3 tools/test-ci-select.py"""
import importlib.util
import os
import unittest

spec = importlib.util.spec_from_file_location("ci_select", os.path.join(os.path.dirname(__file__), "ci-select.py"))
cs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cs)

DIRS = [("native/", "prim_native"), ("crates/room-core/", "room-core"), ("crates/prim-room/", "prim-room"),
        ("crates/prim-sys/", "prim-sys"), ("crates/prim-viseme/", "prim-viseme"), ("crates/prim-movie/", "prim-movie"),
        ("tools/plc-spike/", "plc-spike"), ("tools/iroh-hello/", "iroh-hello")]


def sel(*files):
    return cs.select(list(files), DIRS)


class Select(unittest.TestCase):
    def test_everything_inputs_select_all(self):
        for f in ["Cargo.lock", "Cargo.toml", "flake.nix", "flake.lock", "rust-toolchain.toml", "rust-toolchain",
                  "nix/sdk.nix", ".config/nextest.toml", ".cargo/config.toml", "dependencies/godot-network-audio",
                  ".gitmodules", "tools/ci-select.py", "build.sh"]:
            self.assertEqual(sel(f), "all", f)
            self.assertEqual(sel("docs/a.md", f), "all", f)

    def test_unclassified_paths_select_all(self):
        for f in ["newdir/x.rs", "mystery.toml", "rust-toolchain.bak", "Makefile"]:
            self.assertEqual(sel(f), "all", f)

    def test_no_rust_selects_none(self):
        self.assertEqual(sel("docs/a.md", "tools/x.py", "launcher/Prim.Launcher/Commands.cs", "project/a.gd",
                             "scripts/a.sh", "README.md", "build-support/x.nix"), "none")
        self.assertEqual(sel(), "none")

    def test_client_gd_selects_the_scanning_test(self):
        self.assertEqual(sel("client/main.gd"), "rdeps(prim-sys)")

    def test_package_file_selects_rdeps(self):
        self.assertEqual(sel("crates/prim-room/src/lib.rs"), "rdeps(prim-room)")
        self.assertEqual(sel("crates/prim-room/src/lib.rs", "docs/a.md"), "rdeps(prim-room)")
        self.assertEqual(sel("tools/plc-spike/src/main.rs"), "rdeps(plc-spike)")

    def test_files_read_across_packages(self):
        self.assertEqual(sel("native/viseme-model/model.onnx"), "rdeps(prim-viseme) | rdeps(prim_native)")

    def test_slow_room_core_binaries(self):
        self.assertEqual(sel("crates/room-core/src/rt.rs"),
                         "(rdeps(room-core)) - (binary_id(room-core::sim) | binary_id(room-core::authority_model))")
        self.assertEqual(sel("crates/room-core/src/sim.rs"), "(rdeps(room-core)) - (binary_id(room-core::authority_model))")
        self.assertEqual(sel("crates/room-core/src/wire.rs"), "rdeps(room-core)")


if __name__ == "__main__":
    unittest.main()
