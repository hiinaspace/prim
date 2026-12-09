#!/usr/bin/env python3
"""package-prim.py's scrub of nix paths in staged ELF files: the store prefix everywhere (as before) and a short
list of known literals, nothing else. Anything else that names /nix stays as it is so that tools/check-no-nix.py
fails on it and a person looks.

    python3 tools/test-package-prim-scrub.py
"""
import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("package_prim", Path(__file__).with_name("package-prim.py"))
pp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pp)

CERT = b"/nix/var/nix/profiles/default/etc/ssl/certs/ca-bundle.crt"


class Scrub(unittest.TestCase):
    def test_store_prefix_is_still_rewritten_everywhere(self):
        data = b"\0/nix/store/aaaa-x/lib\0"
        out, n = pp.scrub_nix_paths("anything.so", data)
        self.assertEqual(out, b"\0/var/empty/aaaa-x/lib\0")
        self.assertEqual(n, 1)

    def test_a_url_with_nix_in_it_is_untouched(self):
        data = b"https://example.org/nix/plugin\0"
        self.assertEqual(pp.scrub_nix_paths("libx.so", data), (data, 0))

    def test_a_real_dlopen_path_is_not_hidden(self):
        data = b"\0/nix/profiles/default/lib/plugin.so\0"
        self.assertEqual(pp.scrub_nix_paths("libx.so", data), (data, 0))

    def test_the_openssl_certificate_fallback_in_libcrypto_is_neutralised_with_the_same_length(self):
        data = b"\0" + CERT + b"\0"
        out, n = pp.scrub_nix_paths("libcrypto.so.3", data)
        self.assertEqual(n, 1)
        self.assertEqual(len(out), len(data))
        self.assertNotIn(b"/nix", out)
        self.assertIn(b"/var/empty", out)

    def test_the_same_literal_in_another_file_is_left_alone(self):
        data = b"\0" + CERT + b"\0"
        self.assertEqual(pp.scrub_nix_paths("libother.so.1", data), (data, 0))

    def test_a_preceding_path_byte_blocks_the_known_literal(self):
        data = b"\0x" + CERT + b"\0"
        self.assertEqual(pp.scrub_nix_paths("libcrypto.so.3", data), (data, 0))

    def test_a_label_in_front_of_the_literal_blocks_it(self):
        # only the start of the file or a NUL byte may precede the literal; anything else stays and fails check-no-nix
        data = b"\0label=" + CERT + b"example\0"
        self.assertEqual(pp.scrub_nix_paths("libcrypto.so.3", data), (data, 0))

    def test_the_literal_at_the_very_start_of_the_file_is_neutralised(self):
        out, n = pp.scrub_nix_paths("libcrypto.so.3", CERT + b"\0")
        self.assertEqual(n, 1)
        self.assertNotIn(b"/nix", out)


if __name__ == "__main__":
    unittest.main()
