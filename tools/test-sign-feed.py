#!/usr/bin/env python3
"""Tests for tools/sign-feed and tools/verify-feed with throwaway keys."""
import os, subprocess, tempfile, unittest
from pathlib import Path

T = Path(__file__).resolve().parent
FEED = b'{"Assets":[]}\n'


def run(*a, **k):
    return subprocess.run([str(x) for x in a], capture_output=True, text=True, **k)


class SignFeed(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.feed = self.d / "releases.beta-linux.json"
        self.feed.write_bytes(FEED)

    def key(self, name):
        p = self.d / name
        r = run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", p)
        self.assertEqual(r.returncode, 0, r.stderr)
        return p

    def sign(self, key, pack="PrimBeta", channel="beta-linux"):
        return run(T / "sign-feed", pack, channel, self.feed, key)

    def verify(self, *keys, pack="PrimBeta", channel="beta-linux"):
        return run(T / "verify-feed", pack, channel, self.feed, *[str(k) + ".pub" for k in keys])

    def test_round_trip(self):
        k = self.key("k")
        self.assertEqual(self.sign(k).returncode, 0)
        self.assertTrue((self.d / (self.feed.name + ".sig")).exists())
        self.assertEqual(self.verify(k).returncode, 0)

    def test_other_key_fails(self):
        k, o = self.key("k"), self.key("o")
        self.sign(k)
        self.assertNotEqual(self.verify(o).returncode, 0)

    def test_backup_key_among_several(self):
        k, o = self.key("k"), self.key("o")
        self.sign(o)
        self.assertEqual(self.verify(k, o).returncode, 0)

    def test_altered_feed_fails(self):
        k = self.key("k")
        self.sign(k)
        self.feed.write_bytes(FEED.replace(b"[]", b"[ ]"))
        self.assertNotEqual(self.verify(k).returncode, 0)

    def test_other_channel_or_pack_fails(self):
        k = self.key("k")
        self.sign(k)
        self.assertNotEqual(self.verify(k, channel="beta-win").returncode, 0)
        self.assertNotEqual(self.verify(k, pack="Other").returncode, 0)

    def test_missing_signature_fails(self):
        k = self.key("k")
        self.assertNotEqual(self.verify(k).returncode, 0)

    def test_bad_names_refused(self):
        k = self.key("k")
        self.assertEqual(self.sign(k, pack="a:b").returncode, 2)
        self.assertEqual(self.sign(k, channel="x y").returncode, 2)

    def test_feed_name_must_match_the_channel(self):
        k = self.key("k")
        stable = self.d / "releases.stable.json"
        stable.write_bytes(FEED)
        # the beta feed under the stable channel's namespace, and the other way round
        r = run(T / "sign-feed", "PrimBeta", "stable", self.feed, k)
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertFalse((self.d / (self.feed.name + ".sig")).exists())
        r = run(T / "sign-feed", "PrimBeta", "beta-linux", stable, k)
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertFalse((self.d / "releases.stable.json.sig").exists())
        # verify applies the same rule
        self.sign(k)
        (self.d / "x.json").write_bytes(FEED)
        (self.d / "x.json.sig").write_bytes((self.d / (self.feed.name + ".sig")).read_bytes())
        r = run(T / "verify-feed", "PrimBeta", "beta-linux", self.d / "x.json", str(k) + ".pub")
        self.assertEqual(r.returncode, 2, r.stderr)

    def test_resigning_replaces(self):
        k = self.key("k")
        self.sign(k)
        self.feed.write_bytes(FEED + b" ")
        self.sign(k)
        self.assertEqual(self.verify(k).returncode, 0)


if __name__ == "__main__":
    unittest.main()
