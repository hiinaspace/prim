#!/usr/bin/env python3
"""Tests for the prim-try stub (tools/prim-try-stub) and the launcher's side of it.

The property: running `prim-try REF` on a machine runs the current launcher logic, never an old
installed copy. A fake `gh` serves a made-up repository (real git object hashes), so no network,
GitHub account, nix or GPU is needed, and nothing is started but small throwaway scripts:

    python3 tools/test-prim-try-fresh.py
"""
import hashlib
import http.server
import io
import json
import os
import pty
import signal
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
import importlib.machinery
import importlib.util
from pathlib import Path

HERE = Path(__file__).resolve().parent
STUB = Path(os.environ.get("PRIM_TRY_TEST_STUB") or HERE / "prim-try-stub")  # the env names are for seeded-fault runs
LAUNCHER = Path(os.environ.get("PRIM_TRY_TEST_LAUNCHER") or HERE / "prim-try")


def load(path, name):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    mod = importlib.util.module_from_spec(importlib.util.spec_from_loader(name, loader))
    loader.exec_module(mod)
    return mod


FAKE_GH = r'''#!%(py)s
import json, os, sys, time
st = json.load(open(os.path.join(os.environ["FAKE_GH_DIR"], "state.json")))
args = sys.argv[1:]
with open(os.path.join(os.environ["FAKE_GH_DIR"], "calls.log"), "a") as f:
    f.write(" ".join(args) + "\n")
time.sleep(st.get("delay", 0))
if st.get("offline"):
    sys.stderr.write("error connecting to api.github.com\n"); sys.exit(1)
assert args[0] == "api", args
path = args[1]
accept = args[args.index("-H") + 1] if "-H" in args else ""
pre = "repos/hiinaspace/prim/"
if not path.startswith(pre):
    sys.stderr.write("fake gh: refusing " + path + "\n"); sys.exit(1)
p = path[len(pre):]
if p.startswith("commits/"):
    ref = p[len("commits/"):]
    sha = st["refs"].get(ref)
    if not sha:
        sys.stderr.write("HTTP 404\n"); sys.exit(1)
    sys.stdout.write(sha if ("--jq" in args or "sha" in accept) else json.dumps({"sha": sha}))
elif p.startswith("git/commits/"):
    sys.stdout.write(json.dumps({"tree": {"sha": st["commits"][p.split("/")[2]]}}))
elif p.startswith("git/trees/"):
    sys.stdout.write(json.dumps({"tree": st["trees"][p.split("/")[2]], "truncated": False}))
elif p.startswith("git/blobs/"):
    sha = p.split("/")[2]
    data = bytes.fromhex(st["blobs"][sha])
    if sha in st.get("serve_instead", {}):
        data = bytes.fromhex(st["serve_instead"][sha])
    sys.stdout.buffer.write(data)
else:
    sys.stderr.write("fake gh: no route " + p + "\n"); sys.exit(1)
'''

FAKE_NIX_STORE = "#!/bin/sh\nexit 0\n"


def launcher_src(version, extra=""):
    """A tiny launcher: what it does is picked by its first argument."""
    return f'''import json, os, signal, sys, time
V = {version!r}
a = sys.argv[1:]
{extra}
if a[:1] == ["echo"]:
    print(json.dumps({{"v": V, "argv": a, "stub": os.environ.get("PRIM_TRY_STUB_VERSION"), "file": os.path.abspath(__file__),
                      "commit": os.environ.get("PRIM_TRY_LAUNCHER_COMMIT")}}))
elif a[:1] == ["exit"]:
    sys.exit(int(a[1]))
elif a[:1] == ["stdin"]:
    sys.stdout.write("got:" + sys.stdin.read())
elif a[:1] == ["tty"]:
    print(os.isatty(0), os.ttyname(0))
elif a[:1] == ["sigint"]:
    signal.signal(signal.SIGINT, lambda *x: (print("SIGINT seen", flush=True), sys.exit(42)))
    print("ready", flush=True)
    time.sleep(30)
'''.encode()


class Repo:
    """A fake public repository whose launcher and stub are real git blobs in real git trees."""

    def __init__(self, d, py_stub):
        self.dir, self.st = Path(d), {"refs": {}, "commits": {}, "trees": {}, "blobs": {}}
        self.stub = py_stub
        self.n = 0
        self.save()

    def save(self):
        (self.dir / "state.json").write_text(json.dumps(self.st))

    def blob(self, data):
        sha = self.stub.blob_sha(data)
        self.st["blobs"][sha] = data.hex()
        return sha

    def tree(self, entries):
        entries = sorted(entries, key=lambda e: e["path"] + ("/" if e["type"] == "tree" else ""))
        sha = self.stub.tree_sha(entries)
        self.st["trees"][sha] = entries
        return sha

    def commit(self, launcher, stub=b"#stub\n", ref="main", extra_tools=()):
        files = [("prim-try", launcher), ("prim-try-stub", stub)] + list(extra_tools)
        tools = self.tree([{"mode": "100755", "path": n, "type": "blob", "sha": self.blob(b)} for n, b in files])
        root = self.tree([{"mode": "040000", "path": "tools", "type": "tree", "sha": tools},
                          {"mode": "100644", "path": "README.md", "type": "blob", "sha": self.blob(b"hi\n")}])
        self.n += 1
        c = hashlib.sha1(f"commit {self.n} {root}".encode()).hexdigest()
        self.st["commits"][c] = root
        self.st["refs"][ref] = c
        self.save()
        return c, self.stub.blob_sha(launcher)

    def calls(self):
        p = self.dir / "calls.log"
        return p.read_text().splitlines() if p.exists() else []

    def clear_calls(self):
        (self.dir / "calls.log").unlink(missing_ok=True)

    def set(self, **kw):
        self.st.update(kw)
        self.save()


class Base(unittest.TestCase):
    def setUp(self):
        self.stubmod = load(STUB, "prim_try_stub")
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.tmp, ignore_errors=True))
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.fake = self.tmp / "fakegh"
        self.fake.mkdir()
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        (self.bin / "gh").write_text(FAKE_GH % {"py": sys.executable})
        (self.bin / "nix-store").write_text(FAKE_NIX_STORE)
        for f in self.bin.iterdir():
            f.chmod(0o755)
        self.repo = Repo(self.fake, self.stubmod)
        self.cache = self.home / ".cache/prim-try"

    def env(self, **extra):
        e = {k: v for k, v in os.environ.items() if not k.startswith("PRIM_TRY") and k not in ("XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME")}
        e.update(HOME=str(self.home), PATH=f"{self.bin}:{e['PATH']}", FAKE_GH_DIR=str(self.fake),
                 XDG_RUNTIME_DIR=str(self.tmp / "run"))
        e.update(extra)
        return e

    def run_stub(self, *args, stdin=None, **env):
        return subprocess.run([sys.executable, str(STUB), *args], env=self.env(**env), input=stdin,
                              capture_output=True, text=True, timeout=60)

    def meta(self):
        return json.loads((self.cache / "launcher/current.json").read_text())

    def backdate(self, secs):
        m = self.meta()
        m["checked"] -= secs
        (self.cache / "launcher/current.json").write_text(json.dumps(m))


class HashTests(unittest.TestCase):
    def test_blob_and_tree_hashes_are_gits(self):
        stub = load(STUB, "prim_try_stub")
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            (Path(d) / "x").write_bytes(b"abc\n\x00\xff")
            b = subprocess.run(["git", "-C", d, "hash-object", "-w", "x"], capture_output=True, text=True, check=True).stdout.strip()
            self.assertEqual(stub.blob_sha(b"abc\n\x00\xff"), b)
            sub = subprocess.run(["git", "-C", d, "mktree"], input=f"100644 blob {b}\tf\n", capture_output=True,
                                 text=True, check=True).stdout.strip()
            mk = subprocess.run(["git", "-C", d, "mktree"], input=f"100755 blob {b}\tz-file\n040000 tree {sub}\ta-dir\n",
                                capture_output=True, text=True, check=True).stdout.strip()
            ents = [{"mode": "040000", "path": "a-dir", "type": "tree", "sha": sub}, {"mode": "100755", "path": "z-file", "type": "blob", "sha": b}]
            self.assertEqual(stub.tree_sha(ents), mk)


class FetchTests(Base):
    def test_first_run_fetches_verifies_prints_revision_and_runs_it(self):
        c, _ = self.repo.commit(launcher_src("one"))
        r = self.run_stub("echo", "a b", "--xr")
        self.assertEqual(r.returncode, 0, r.stderr)
        out = json.loads(r.stdout)
        self.assertEqual((out["v"], out["argv"], out["stub"], out["commit"]), ("one", ["echo", "a b", "--xr"], "1", c))
        self.assertIn(f"prim-try: launcher main@{c[:7]} (checked", r.stderr)
        self.assertTrue(out["file"].startswith(str(self.cache / "launcher")))
        # pinned to the canonical repository, nothing else is asked
        self.assertTrue(self.repo.calls())
        for call in self.repo.calls():
            self.assertTrue(call.startswith("api repos/hiinaspace/prim/"), call)

    def test_fresh_cache_asks_nobody(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.repo.clear_calls()
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "one")
        self.assertEqual(self.repo.calls(), [])

    def test_stale_cache_refreshes_to_the_new_launcher(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        c2, _ = self.repo.commit(launcher_src("two"))
        r = self.run_stub("echo")  # not stale yet: still one, no network
        self.assertEqual(json.loads(r.stdout)["v"], "one")
        self.backdate(11 * 60)
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "two", r.stderr)
        self.assertIn(f"main@{c2[:7]}", r.stderr)
        self.assertEqual(self.meta()["commit"], c2)

    def test_stale_but_unchanged_is_one_cheap_call(self):
        c, _ = self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.backdate(3600)
        self.repo.clear_calls()
        r = self.run_stub("echo")
        self.assertEqual(len(self.repo.calls()), 1, self.repo.calls())
        self.assertIn("checked", r.stderr)
        self.assertLess(time.time() - self.meta()["checked"], 30)

    def test_commit_that_leaves_tools_alone_does_not_refetch_files(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        # a newer commit with the very same tools/ tree
        st = self.repo.st
        old = st["refs"]["main"]
        new = hashlib.sha1(b"newer").hexdigest()
        st["commits"][new] = st["commits"][old]
        st["refs"]["main"] = new
        self.repo.save()
        self.backdate(3600)
        self.repo.clear_calls()
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "one")
        self.assertFalse([c for c in self.repo.calls() if "/git/blobs/" in c], self.repo.calls())
        self.assertIn(f"main@{new[:7]}", r.stderr)

    def test_max_age_env_and_refresh_flag(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.repo.commit(launcher_src("two"))
        r = self.run_stub("--refresh-launcher", "echo")
        self.assertEqual(json.loads(r.stdout)["v"], "two")
        self.repo.commit(launcher_src("three"))
        r = self.run_stub("echo", PRIM_TRY_LAUNCHER_MAX_AGE="0")
        self.assertEqual(json.loads(r.stdout)["v"], "three")
        r = self.run_stub("--refresh-launcher")  # only refreshes
        self.assertEqual((r.returncode, r.stdout), (0, ""))

    def test_other_ref_by_env(self):
        self.repo.commit(launcher_src("main-one"))
        self.repo.commit(launcher_src("branch-one"), ref="claude/x")
        r = self.run_stub("echo", PRIM_TRY_LAUNCHER_REF="claude/x")
        self.assertEqual(json.loads(r.stdout)["v"], "branch-one")
        r = self.run_stub("echo")  # back on main: the cached claude/x launcher is not main's
        self.assertEqual(json.loads(r.stdout)["v"], "main-one")

    def test_launcher_flag_runs_that_file_and_says_so(self):
        self.repo.commit(launcher_src("one"))
        mine = self.tmp / "mine"
        mine.write_bytes(launcher_src("mine"))
        r = self.run_stub("--launcher", str(mine), "echo")
        self.assertEqual(json.loads(r.stdout)["v"], "mine")
        self.assertIn("chosen by you", r.stderr)
        self.assertEqual(self.repo.calls(), [])
        r = self.run_stub("echo", PRIM_TRY_LAUNCHER=str(mine))
        self.assertEqual(json.loads(r.stdout)["v"], "mine")


class OfflineAndCorruptionTests(Base):
    def test_offline_uses_the_cached_launcher_and_says_how_old(self):
        c, _ = self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.backdate(3 * 3600)
        self.repo.set(offline=True)
        r = self.run_stub("echo")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(json.loads(r.stdout)["v"], "one")
        line = [l for l in r.stderr.splitlines() if "launcher main@" in l]
        self.assertEqual(len(line), 1, r.stderr)
        self.assertIn(f"main@{c[:7]}", line[0])
        self.assertIn("last checked 3 h ago", line[0])
        self.assertIn("could not refresh", line[0])

    def test_offline_with_no_cache_refuses_plainly(self):
        self.repo.commit(launcher_src("one"))
        self.repo.set(offline=True)
        r = self.run_stub("echo")
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout, "")
        self.assertIn("no launcher is cached yet", r.stderr)
        self.assertNotIn("Traceback", r.stderr)

    def test_truncated_launcher_is_rejected_and_the_previous_one_kept(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        before = self.meta()
        c2, blob2 = self.repo.commit(launcher_src("two"))
        self.repo.set(serve_instead={blob2: launcher_src("two")[:40].hex()})
        self.backdate(3600)
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "one", r.stderr)
        self.assertIn("does not hash to itself", r.stderr)
        self.assertEqual(self.meta()["blob"], before["blob"])
        self.assertEqual(self.meta()["commit"], before["commit"])
        self.assertEqual([p.name for p in (self.cache / "launcher").iterdir() if p.name.startswith(".new")], [])

    def test_a_corrupted_tree_listing_is_rejected(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.repo.commit(launcher_src("two"))
        st = self.repo.st
        tools = [e for e in st["trees"][st["commits"][st["refs"]["main"]]] if e["path"] == "tools"][0]["sha"]
        st["trees"][tools][0]["sha"] = "0" * 40  # a listing that points somewhere else
        self.repo.save()
        self.backdate(3600)
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "one")
        self.assertIn("does not hash to itself", r.stderr)

    def test_a_launcher_that_hashes_but_does_not_compile_is_rejected(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.repo.commit(b"def (:\n")
        self.backdate(3600)
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "one")
        self.assertIn("does not compile", r.stderr)

    def test_a_damaged_cached_file_is_never_run(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        f = self.cache / "launcher" / self.meta()["dir"] / "prim-try"
        f.write_bytes(f.read_bytes()[:30])  # a half-written file
        self.repo.set(offline=True)
        r = self.run_stub("echo")
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(r.stdout, "")
        self.assertIn("no launcher is cached yet", r.stderr)
        self.repo.set(offline=False)  # online: it heals from the repository, with a fresh check not required
        r = self.run_stub("echo")
        self.assertEqual(json.loads(r.stdout)["v"], "one", r.stderr)

    def test_concurrent_first_runs_fetch_once_and_all_run(self):
        self.repo.commit(launcher_src("one"))
        self.repo.set(delay=0.3)
        ps = [subprocess.Popen([sys.executable, str(STUB), "echo"], env=self.env(), stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, text=True) for _ in range(6)]
        outs = [p.communicate(timeout=120) for p in ps]
        for p, (o, e) in zip(ps, outs):
            self.assertEqual(p.returncode, 0, e)
            self.assertEqual(json.loads(o)["v"], "one")
        blob_calls = [c for c in self.repo.calls() if "/git/blobs/" in c]
        self.assertEqual(len(blob_calls), 2, blob_calls)  # the launcher and the stub, once
        self.assertEqual(sorted(p.name for p in (self.cache / "launcher").iterdir() if p.name != ".lock"),
                         sorted([self.meta()["dir"], "current.json"]))

    def test_concurrent_refreshes_of_a_stale_cache_do_not_tear_it(self):
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")
        self.repo.commit(launcher_src("two"))
        self.backdate(3600)
        self.repo.set(delay=0.2)
        ps = [subprocess.Popen([sys.executable, str(STUB), "echo"], env=self.env(), stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, text=True) for _ in range(6)]
        for p in ps:
            o, e = p.communicate(timeout=120)
            self.assertEqual(p.returncode, 0, e)
            self.assertIn(json.loads(o)["v"], ("one", "two"))
        self.assertEqual(json.loads(self.run_stub("echo").stdout)["v"], "two")


class PassThroughTests(Base):
    def setUp(self):
        super().setUp()
        self.repo.commit(launcher_src("one"))
        self.run_stub("echo")  # warm the cache

    def test_exit_code_and_args_pass_unchanged(self):
        for code in (0, 3, 7, 130):
            self.assertEqual(self.run_stub("exit", str(code)).returncode, code)
        r = self.run_stub("echo", "--", "--stop", "x y", "")
        self.assertEqual(json.loads(r.stdout)["argv"], ["echo", "--", "--stop", "x y", ""])

    def test_stdin_passes_through(self):
        r = self.run_stub("stdin", stdin="hello\nworld\n")
        self.assertEqual(r.stdout, "got:hello\nworld\n")

    def test_a_tty_stays_a_tty(self):
        master, slave = pty.openpty()
        p = subprocess.run([sys.executable, str(STUB), "tty"], env=self.env(), stdin=slave, capture_output=True, text=True, timeout=30)
        os.close(master)
        os.close(slave)
        self.assertTrue(p.stdout.startswith("True /dev/pts/"), p.stdout)

    def test_sigint_reaches_the_launcher_and_its_exit_code_comes_back(self):
        p = subprocess.Popen([sys.executable, str(STUB), "sigint"], env=self.env(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(p.stdout.readline().strip(), "ready")
        p.send_signal(signal.SIGINT)  # the stub became the launcher by exec: same pid
        out, err = p.communicate(timeout=30)
        self.assertEqual(p.returncode, 42, err)
        self.assertIn("SIGINT seen", out)

    def test_sigterm_ends_it_like_any_process(self):
        p = subprocess.Popen([sys.executable, str(STUB), "sigint"], env=self.env(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        p.stdout.readline()
        p.send_signal(signal.SIGTERM)
        p.communicate(timeout=30)
        self.assertEqual(p.returncode, -signal.SIGTERM)


class LauncherSideTests(Base):
    """The real launcher, run as the stub would run it."""

    def launcher(self, *args, version="1", **env):
        e = self.env(**env)
        if version is not None:
            e["PRIM_TRY_STUB_VERSION"] = version
            e["PRIM_TRY_STUB_PATH"] = str(self.home / ".local/bin/prim-try")
        return subprocess.run([sys.executable, str(LAUNCHER), *args], env=e, capture_output=True, text=True, timeout=60)

    def test_a_stub_that_is_too_old_gets_the_reinstall_command_and_a_refusal(self):
        r = self.launcher("--list", version="0")
        self.assertEqual(r.returncode, 1)
        self.assertIn("version 0", r.stderr)
        self.assertIn("needs version 1 or newer", r.stderr)
        self.assertIn("prim-try --install", r.stderr)
        self.assertEqual(r.stdout, "")
        self.assertEqual(self.launcher("--list", version="1").returncode, 0)
        self.assertEqual(self.launcher("--list", version=None).returncode, 0)  # run directly: no stub to judge

    def test_reinstall_and_self_check_work_even_with_a_too_old_stub(self):
        dest = self.tmp / "installed"
        r = self.launcher("--install", version="0", PRIM_TRY_INSTALL_PATH=str(dest))
        self.assertEqual(r.returncode, 0, r.stderr)
        r = self.launcher("--self-check", version="0")
        self.assertEqual(r.returncode, 1)
        self.assertIn("FAIL stub version 0", r.stdout)

    def test_install_writes_the_stub_atomically_idempotently_without_backups(self):
        dest = self.tmp / "bin2/prim-try"
        env = dict(PRIM_TRY_INSTALL_PATH=str(dest))
        r = self.launcher("--install", version=None, **env)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(dest.read_bytes(), STUB.read_bytes())
        self.assertTrue(os.access(dest, os.X_OK))
        ino = dest.stat().st_ino
        r = self.launcher("--install", version=None, **env)
        self.assertIn("already the current stub", r.stderr)
        self.assertEqual(dest.stat().st_ino, ino)
        dest.write_text("#!/bin/sh\necho an old complete copy\n")  # a stale hand-installed copy
        r = self.launcher("--install", version=None, **env)
        self.assertEqual(dest.read_bytes(), STUB.read_bytes())
        self.assertEqual(sorted(p.name for p in dest.parent.iterdir()), ["prim-try"])  # no .bak, no temp
        # a symlink (into a checkout, say) is replaced by the file, never written through
        target = self.tmp / "target"
        target.write_text("keep me")
        dest.unlink()
        dest.symlink_to(target)
        self.launcher("--install", version=None, **env)
        self.assertFalse(dest.is_symlink())
        self.assertEqual(target.read_text(), "keep me")

    def test_self_check_through_the_stub_names_the_revision_and_whether_it_is_main(self):
        real = LAUNCHER.read_bytes()
        stub_bytes = STUB.read_bytes()
        c, _ = self.repo.commit(real, stub=stub_bytes)
        installed = self.home / ".local/bin/prim-try"
        installed.parent.mkdir(parents=True)
        installed.write_bytes(stub_bytes)
        run = lambda: subprocess.run([sys.executable, str(installed), "--self-check"], env=self.env(), capture_output=True, text=True, timeout=60)
        r = run()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("ok   stub version 1", r.stdout)
        self.assertIn(f"launcher main@{c[:7]}", r.stdout)
        self.assertIn("ok   launcher is the tip of main", r.stdout)
        self.assertIn("ok   installed stub is the repository's current stub", r.stdout)
        c2, _ = self.repo.commit(real, stub=stub_bytes + b"# newer\n")
        r = run()  # still inside the 10 minutes: main has moved, and it says so
        self.assertIn(f"main has moved to {c2[:7]}", r.stdout)
        self.repo.set(offline=True)
        self.backdate(3600)
        r = run()
        self.assertEqual(r.returncode, 1)
        self.assertIn("FAIL launcher is up to date: could not refresh", r.stdout)


def bundle(root, run_client=None, room_session=None, own_launcher=None):
    (root / "tools").mkdir(parents=True)
    (root / "client/net").mkdir(parents=True)
    if run_client is not None:
        (root / "tools/run-client").write_text(run_client)
    if room_session is not None:
        (root / "client/net/room_session.gd").write_text(room_session)
    if own_launcher is not None:
        (root / "tools/prim-try").write_text(own_launcher)
    return root


class BundleCompatTests(unittest.TestCase):
    def setUp(self):
        self.pt = load(LAUNCHER, "prim_try")
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.tmp, ignore_errors=True))

    def test_the_mid_rework_bundle_gets_a_plain_sentence(self):
        b = bundle(self.tmp / "abc123", run_client='exec "$godot" --path client\n',
                   room_session='_gone("No Prim session to attach to: %s")\n')
        msg = self.pt.bundle_problem(b)
        self.assertIsNotNone(msg)
        self.assertIn("will not start a Prim session", msg)
        self.assertIn("abc123", msg)
        self.assertNotIn("log", msg.lower().split("with any launcher")[0])

    def test_bundles_the_launcher_can_start_pass(self):
        ok = [bundle(self.tmp / "new", run_client="exec prim open --wait\n", room_session='"No Prim session to attach to"'),
              bundle(self.tmp / "old", run_client="exec godot\n", room_session="# always ensures\n"),
              bundle(self.tmp / "dev", run_client="exec godot\n", room_session='"No Prim session to attach to" "PRIM_DEV_ENSURE_SESSION"'),
              bundle(self.tmp / "nogd", run_client="exec godot\n")]
        for b in ok:
            self.assertIsNone(self.pt.bundle_problem(b), b.name)

    def test_a_bundle_written_for_a_newer_launcher_says_so_and_names_the_escape(self):
        b = bundle(self.tmp / "future", run_client="exec prim open --wait\n", own_launcher="LAUNCHER_PROTOCOL = 99\n")
        msg = self.pt.bundle_problem(b)
        self.assertIn("protocol 99", msg)
        self.assertIn(f"prim-try --launcher {b}/tools/prim-try", msg)

    def test_an_old_bundles_own_launcher_is_not_what_decides(self):
        b = bundle(self.tmp / "old", run_client="exec prim open --wait\n", own_launcher="# an old prim-try, no protocol\n")
        self.assertIsNone(self.pt.bundle_problem(b))


class OldRefTests(Base):
    """`prim-try OLD_REF` through the stub: the repository's current launcher runs, never the old commit's own."""

    def test_old_ref_is_launched_by_the_current_launcher(self):
        sha = "cd" * 20
        marker = self.tmp / "old-launcher-ran"
        old_launcher = f"#!/bin/sh\ntouch {marker}\n"
        data = json.dumps({"sha": sha}).encode()
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:gz") as t:
            for name, body in (("prim-try.json", data), ("tools/prim-try", old_launcher.encode()),
                               ("tools/run-client", b'exec "$godot" --path client\n'),
                               ("client/net/room_session.gd", b'"No Prim session to attach to"\n')):
                info = tarfile.TarInfo(name)
                info.size = len(body)
                t.addfile(info, io.BytesIO(body))
        tar = buf.getvalue()
        files = {f"/try/{sha}/bundle.tar.gz": tar,
                 f"/try/{sha}/bundle.sha256": (hashlib.sha256(tar).hexdigest() + "  bundle.tar.gz\n").encode()}

        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                body = files.get(self.path)
                if body is None:
                    return self.send_error(404)
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *a):
                pass

        srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        c, _ = self.repo.commit(LAUNCHER.read_bytes())
        self.repo.st["refs"]["old-ref"] = sha
        self.repo.save()
        env = dict(PRIM_TRY_STORE=f"http://127.0.0.1:{srv.server_port}")
        r = self.run_stub("old-ref", "--fetch", **env)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"launcher main@{c[:7]}", r.stderr)
        self.assertIn("from the local store", r.stderr)
        self.assertTrue((self.cache / "builds" / sha[:12] / "tools/prim-try").exists())
        self.assertFalse(marker.exists(), "the old commit's own tools/prim-try ran")
        # and a bundle that cannot start a session is refused in one sentence, not started
        r = self.run_stub("old-ref", "--check", **env)
        self.assertEqual(r.returncode, 1)
        self.assertIn("will not start a Prim session and it has no `prim open`", r.stderr)
        self.assertNotIn("Traceback", r.stderr)
        self.assertFalse(marker.exists())


if __name__ == "__main__":
    unittest.main(verbosity=1)
