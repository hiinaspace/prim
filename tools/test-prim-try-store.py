#!/usr/bin/env python3
"""Tests for prim-try's local bundle store: lookup, checksum, fallback order.

A throwaway HTTP server stands in for the store, so no cluster, GitHub or nix is needed:

    python3 tools/test-prim-try-store.py
"""
import hashlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SHA = "ab" * 20


def load():
    loader = importlib.machinery.SourceFileLoader("prim_try", str(HERE / "prim-try"))
    spec = importlib.util.spec_from_loader("prim_try", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class FakeStore:
    """files: {"/try/<sha>/bundle.tar.gz": bytes, ...}; hits records every GET path."""

    def __init__(self, files):
        self.files, self.hits, self.truncate = files, [], set()
        outer = self

        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                outer.hits.append(self.path)
                body = outer.files.get(self.path)
                if body is None:
                    self.send_error(404)
                    return
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body[: len(body) // 2] if self.path in outer.truncate else body)

            def log_message(self, *a):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def bundle_bytes(built_sha, extra=()):
    """A minimal real bundle: a tar.gz whose prim-try.json says which commit it was built from.
    extra: more (name, bytes) members, added after the manifest."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as t:
        for name, body in (("./prim-try.json", json.dumps({"sha": built_sha}).encode()), *extra):
            info = tarfile.TarInfo(name)
            info.size = len(body)
            t.addfile(info, io.BytesIO(body))
    return buf.getvalue()


def good_files(data=None, sha=SHA, built_sha=None):
    data = bundle_bytes(built_sha or sha) if data is None else data
    digest = hashlib.sha256(data).hexdigest()
    return {
        f"/try/{sha}/bundle.tar.gz": data,
        f"/try/{sha}/bundle.sha256": f"{digest}  bundle.tar.gz\n".encode(),
    }, data


class StoreTests(unittest.TestCase):
    def setUp(self):
        self.pt = load()
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.tmp, ignore_errors=True))
        for var in ("PRIM_TRY_STORE", "XDG_CONFIG_HOME"):
            os.environ.pop(var, None)
        os.environ["XDG_CONFIG_HOME"] = str(self.tmp / "config")  # no config file by default
        self.stores = []

    def tearDown(self):
        os.environ.pop("PRIM_TRY_STORE", None)
        os.environ.pop("XDG_CONFIG_HOME", None)
        for s in self.stores:
            s.close()

    def store(self, files):
        s = FakeStore(files)
        self.stores.append(s)
        os.environ["PRIM_TRY_STORE"] = s.url
        return s

    def dest(self):
        return self.tmp / "dl" / "bundle.tar.gz"

    # --- configuration ---
    def test_no_store_configured_means_none_and_no_network(self):
        self.assertIsNone(self.pt.store_url())
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))

    def test_store_url_from_env_strips_trailing_slash(self):
        os.environ["PRIM_TRY_STORE"] = "http://example.invalid:8080/"
        self.assertEqual(self.pt.store_url(), "http://example.invalid:8080")

    def test_store_url_from_config_file(self):
        cfg = self.tmp / "config" / "prim-try"
        cfg.mkdir(parents=True)
        (cfg / "store").write_text("# comment\nhttp://example.invalid:9\n")
        self.assertEqual(self.pt.store_url(), "http://example.invalid:9")

    # --- lookup and verification ---
    def test_hit_downloads_and_verifies(self):
        files, data = good_files()
        s = self.store(files)
        got = self.pt.store_fetch(SHA, self.dest())
        self.assertEqual(got, self.dest())
        self.assertEqual(got.read_bytes(), data)
        self.assertIn(f"/try/{SHA}/bundle.sha256", s.hits)

    def test_marker_is_read_before_the_bundle(self):
        files, _ = good_files()
        s = self.store(files)
        self.pt.store_fetch(SHA, self.dest())
        self.assertEqual(s.hits[0], f"/try/{SHA}/bundle.sha256")

    def test_unknown_sha_is_a_miss(self):
        self.store({})
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertFalse(self.dest().exists())

    def test_bundle_without_marker_is_incomplete_and_skipped(self):
        files, _ = good_files()
        del files[f"/try/{SHA}/bundle.sha256"]
        s = self.store(files)
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertNotIn(f"/try/{SHA}/bundle.tar.gz", s.hits)

    def test_checksum_mismatch_is_rejected_and_leaves_no_file(self):
        files, _ = good_files()
        files[f"/try/{SHA}/bundle.tar.gz"] = b"corrupted" * 1000
        self.store(files)
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertFalse(self.dest().exists())

    def test_another_commits_bundle_under_this_sha_is_rejected(self):
        # An intact bundle of commit B with a matching marker, filed under commit A's URL.
        files, _ = good_files(built_sha="cd" * 20)
        self.store(files)
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertFalse(self.dest().exists())
        self.assertEqual(list(self.dest().parent.glob("*")), [])

    def test_a_bundle_that_is_not_a_tar_is_rejected(self):
        files, _ = good_files(data=b"not a tarball" * 100)
        self.store(files)
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertEqual(list(self.dest().parent.glob("*")), [])

    def test_a_wrong_digest_on_a_valid_bundle_of_this_commit_is_rejected(self):
        files, _ = good_files()
        files[f"/try/{SHA}/bundle.sha256"] = ("0" * 64 + "  bundle.tar.gz\n").encode()
        self.store(files)
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertEqual(list(self.dest().parent.glob("*")), [])

    def test_two_manifests_in_one_bundle_are_rejected(self):
        other = json.dumps({"sha": "cd" * 20}).encode()
        for second in ("prim-try.json", "./prim-try.json", "x/../prim-try.json"):
            files, _ = good_files(data=bundle_bytes(SHA, extra=[(second, other)]))
            self.store(files)
            self.assertIsNone(self.pt.store_fetch(SHA, self.dest()), second)
            self.assertEqual(list(self.dest().parent.glob("*")), [], second)

    def test_a_download_cut_short_is_a_miss_and_leaves_no_file(self):
        files, _ = good_files()
        s = self.store(files)
        s.truncate.add(f"/try/{SHA}/bundle.tar.gz")
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))
        self.assertEqual(list(self.dest().parent.glob("*")), [])

    def test_a_config_file_that_is_not_text_means_no_store(self):
        cfg = self.tmp / "config" / "prim-try" / "store"
        cfg.parent.mkdir(parents=True)
        cfg.write_bytes(b"\xff\xfe\x00bad")
        self.assertIsNone(self.pt.store_url())

    def test_malformed_marker_is_rejected(self):
        files, _ = good_files()
        files[f"/try/{SHA}/bundle.sha256"] = b"not a hash\n"
        self.store(files)
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))

    def test_unreachable_store_is_a_miss_not_a_crash(self):
        os.environ["PRIM_TRY_STORE"] = "http://127.0.0.1:9"  # discard port: refused
        self.assertIsNone(self.pt.store_fetch(SHA, self.dest()))

    # --- fallback order in fetch ---
    def stub_github(self, find=None, build=123):
        calls = []
        self.pt.find_artifact = lambda sha: (calls.append("find"), find)[1]
        self.pt.build_on_ci = lambda sha, repo: (calls.append("build"), build)[1]

        def download(sha, rid, dl):
            calls.append(f"download:{rid}")
            Path(dl).mkdir(parents=True, exist_ok=True)
            (Path(dl) / "bundle.tar.gz").write_bytes(b"from github")
            return Path(dl) / "bundle.tar.gz"

        self.pt.github_download = download
        return calls

    def test_obtain_prefers_the_store_and_never_touches_github(self):
        files, data = good_files()
        self.store(files)
        calls = self.stub_github(find=7)
        got = self.pt.obtain_tarball(SHA, "prim", self.tmp / "dl")
        self.assertEqual(got.read_bytes(), data)
        self.assertEqual(calls, [])

    def test_obtain_falls_back_to_the_github_artifact_on_a_miss(self):
        self.store({})
        calls = self.stub_github(find=7)
        got = self.pt.obtain_tarball(SHA, "prim", self.tmp / "dl")
        self.assertEqual(got.read_bytes(), b"from github")
        self.assertEqual(calls, ["find", "download:7"])

    def test_obtain_falls_back_on_a_bad_checksum(self):
        files, _ = good_files()
        files[f"/try/{SHA}/bundle.tar.gz"] = b"corrupted"
        self.store(files)
        calls = self.stub_github(find=7)
        got = self.pt.obtain_tarball(SHA, "prim", self.tmp / "dl")
        self.assertEqual(got.read_bytes(), b"from github")
        self.assertEqual(calls, ["find", "download:7"])

    def test_obtain_without_a_store_is_the_old_behaviour(self):
        calls = self.stub_github(find=7)
        self.pt.obtain_tarball(SHA, "prim", self.tmp / "dl")
        self.assertEqual(calls, ["find", "download:7"])

    def test_after_a_ci_build_the_store_is_asked_again(self):
        # The first lookup misses; CI builds and uploads to the store only (the GitHub quota is full).
        files, data = good_files()
        s = self.store({})
        calls = self.stub_github(find=None, build=99)
        orig = self.pt.build_on_ci

        def build(sha, repo):
            s.files.update(files)  # the run finished and stored its bundle
            return orig(sha, repo)

        self.pt.build_on_ci = build
        got = self.pt.obtain_tarball(SHA, "prim", self.tmp / "dl")
        self.assertEqual(got.read_bytes(), data)
        self.assertEqual(calls, ["find", "build"])  # no download from GitHub


class FetchTests(StoreTests):
    """fetch() end to end: the path prim-try really takes."""

    def setUp(self):
        super().setUp()
        self.pt.BUILDS = self.tmp / "builds"
        self.pt.CACHE = self.tmp

    def github_bundle(self):
        good = bundle_bytes(SHA, extra=[("./from", b"github")])
        calls = self.stub_github(find=7)

        def download(sha, rid, dl):
            calls.append(f"download:{rid}")
            Path(dl).mkdir(parents=True, exist_ok=True)
            (Path(dl) / "bundle.tar.gz").write_bytes(good)
            return Path(dl) / "bundle.tar.gz"

        self.pt.github_download = download
        return calls

    def test_fetch_uses_the_store(self):
        files, _ = good_files(data=bundle_bytes(SHA, extra=[("./from", b"store")]))
        self.store(files)
        calls = self.github_bundle()
        build = self.pt.fetch(SHA, "prim", "main")
        self.assertEqual((build / "from").read_bytes(), b"store")
        self.assertEqual(calls, [])

    def test_a_store_bundle_that_will_not_extract_falls_back_to_github(self):
        # Right checksum, right manifest, but a later member needs a directory where a file already is.
        bad = bundle_bytes(SHA, extra=[("./a", b"file"), ("./a/b", b"under a file")])
        files, _ = good_files(data=bad)
        self.store(files)
        calls = self.github_bundle()
        build = self.pt.fetch(SHA, "prim", "main")
        self.assertEqual((build / "from").read_bytes(), b"github")
        self.assertEqual(calls, ["find", "download:7"])
        self.assertEqual([p.name for p in (self.tmp / "builds").iterdir()], [SHA[:12]])


if __name__ == "__main__":
    unittest.main()
