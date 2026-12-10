#!/usr/bin/env python3
"""Gate for the in-app updater: an installed beta.1 started alone updates itself, and every bad feed leaves it alone.

  nix-shell -p dotnet-sdk_8 squashfsTools openssl patchelf binutils --run \
    'tools/test-update.py --pkg 0.4.0-beta.1=DIR --pkg 0.4.0-beta.2=DIR --pkg 0.4.0-beta.10=DIR \
        --key .local/keys/beta-test.pem --other-key .local/keys/other.pem --rootfs .local/ubuntu/root'

The packages are test builds from tools/build-test-package.sh: they pin the throwaway public key and the loopback
feed http://127.0.0.1:PORT/ at compile time (the binary reads neither from the environment). Everything here runs
on 127.0.0.1: the feed server is this process; the apps run in a bwrap sandbox on a clean distro root, with a
read-only root and a fresh HOME, started with `prim play` and nothing else. Versions are read from the running
binary (the supervisor's own status) and from `prim --version` of the AppImage on disk afterwards. Nothing is
published; no real key is involved.

Cases: update; start again when current; update again from a cache that holds the base (a delta, beta.2 to
beta.10, which also orders beta.10 above beta.2); beta.1 straight to beta.10; --no-update does not touch the
network; tampered package, tampered feed, unsigned feed (missing and empty signature), feed signed by another key,
wrong channel, a server that dies mid-download, a 404 feed, no server at all: each of these must leave beta.1 on
disk and running, and still start.
"""
import argparse, base64, hashlib, http.server, importlib.util, json, shutil, subprocess, sys, threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
CHANNEL = "beta-linux"
MARKER = ".prim-update-test-work"


def load_signer():
    spec = importlib.util.spec_from_file_location("pack_launcher", HERE / "pack-launcher.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m.signed_feed


class Feed:
    """A loopback-only feed server. `cut` names a file to serve half of and then drop the connection."""

    def __init__(self, port: int):
        self.dir: Path | None = None
        self.cut: str | None = None
        self.requests: list[str] = []
        self.sig_dirs: list[Path] = []   # if set: the Nth signed-feed request is served from sig_dirs[min(N, last)]
        self.hold: tuple[str, str] | None = None  # (file to hold, file whose service releases it)
        self.gate = threading.Event()
        outer = self

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                name = self.path.lstrip("/").split("?")[0]
                outer.requests.append(name)
                f = outer.dir / name if outer.dir and "/" not in name else None
                if f and outer.sig_dirs and name.endswith(".signed.json"):
                    n = sum(1 for x in outer.requests if x.endswith(".signed.json")) - 1
                    f = outer.sig_dirs[min(n, len(outer.sig_dirs) - 1)] / name
                if outer.hold and name == outer.hold[0]:
                    outer.gate.wait(90)
                if not f or not f.is_file():
                    self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers(); return
                data = f.read_bytes()
                self.send_response(200)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                if outer.cut and name == outer.cut:
                    self.wfile.write(data[: len(data) // 2])
                    self.wfile.flush()
                    self.connection.close()  # the server "dies" here
                    return
                self.wfile.write(data)
                if outer.hold and name == outer.hold[1]:
                    outer.gate.set()

        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", port), H)
        assert self.srv.server_address[0] == "127.0.0.1"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown(); self.srv.server_close()


class Run:
    def __init__(self, a):
        self.a = a
        self.fails: list[str] = []

    def check(self, ok: bool, msg: str):
        print(("  ok   " if ok else "  FAIL ") + msg, flush=True)
        if not ok:
            self.fails.append(msg)

    def sandbox(self, inst: Path, home: Path, rt: Path, args: str, timeout: int = 300, ro: bool = False, extra: list[str] | None = None,
                env: dict[str, str] | None = None):
        cmd = ["bwrap", "--unshare-user", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--die-with-parent", "--new-session",
               "--uid", "1000", "--gid", "1000",
               "--ro-bind", str(self.a.rootfs), "/", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/var/tmp",  # Velopack's apply works in /var/tmp/velopack, whatever --packageDir says
               "--ro-bind" if ro else "--bind", str(inst), "/opt/app", "--bind", str(home), "/home/prim", "--bind", str(rt), "/run/user/1000",
               "--ro-bind", str(HERE / "test-update-inner.sh"), "/opt/test-inner.sh",
               "--clearenv", "--setenv", "HOME", "/home/prim", "--setenv", "XDG_RUNTIME_DIR", "/run/user/1000",
               "--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin", "--setenv", "OUT", "/home/prim/out",
               "--setenv", "APP", "/opt/app/PrimBeta.AppImage", "--setenv", "ARGS", args, "--setenv", "LANG", "C.UTF-8",
               *(extra or []), *[x for k, v in (env or {}).items() for x in ("--setenv", k, v)],
               "--share-net", "/bin/bash", "/opt/test-inner.sh"]
        try:
            subprocess.run(cmd, text=True, capture_output=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            print("  (sandbox timed out)")
        o = home / "out"
        read = lambda n: (o / n).read_text(errors="replace") if (o / n).exists() else ""
        st = {}
        try:
            st = json.loads(read("status.json"))
        except ValueError:
            pass
        return {"started": (o / "started").exists(), "running": st.get("version"), "disk": read("version.txt").strip(),
                "log": read("play.log"), "log_v": read("play-v.log"), "leftover": read("leftover").strip(), "leftover_cmd": read("leftover.txt").strip()}


def sha(p: Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pkg", action="append", required=True, help="VERSION=DIR of a test package, oldest first (beta.1, beta.2, beta.10)")
    ap.add_argument("--key", type=Path, required=True)
    ap.add_argument("--other-key", type=Path, required=True)
    ap.add_argument("--rootfs", type=Path, required=True)
    ap.add_argument("--work", type=Path, default=Path.home() / ".cache/prim-update-test")
    ap.add_argument("--port", type=int, default=18741, help="the loopback port the test builds have baked in")
    ap.add_argument("--notes", type=Path, default=Path(".local/notes.md"))
    a = ap.parse_args()
    pkgs = [p.split("=", 1) for p in a.pkg]
    v1, v2, v10 = [v for v, _ in pkgs]
    r = Run(a)
    work = a.work.resolve()
    # only ever remove a directory this tool made (it carries the marker) or an empty one
    if work.exists() and any(work.iterdir()):
        if not (work / MARKER).exists():
            sys.exit(f"{work} is not empty and was not made by this tool (no {MARKER}); refusing to remove it. Pass another --work.")
        shutil.rmtree(work)
    work.mkdir(parents=True, exist_ok=True)
    (work / MARKER).write_text("made by tools/test-update.py\n")
    (work / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n# regenerable test output\n")
    for d in ("opt/app", "opt/other", "home/prim", "run/user/1000"):
        (a.rootfs / d).mkdir(parents=True, exist_ok=True)

    # feeds: pack the three versions in order with Velopack, snapshot after beta.2 and after beta.10
    feed = work / "feed"
    snaps = {}
    app1 = work / "PrimBeta-b1.AppImage"
    for i, (v, d) in enumerate(pkgs):
        p = subprocess.run([sys.executable, str(HERE / "pack-prim.py"), "--dir", d, "--version", v, "--output", str(feed),
                            "--key", str(a.key), "--notes", str(a.notes)], text=True, capture_output=True)
        if p.returncode:
            sys.exit(f"pack {v} failed:\n{p.stdout[-1500:]}\n{p.stderr[-1500:]}")
        if i == 0:
            shutil.copy2(feed / "PrimBeta-beta-linux.AppImage", app1)
        if i == 1:
            snaps["12"] = work / "feed-12"; shutil.copytree(feed, snaps["12"])
    snaps["123"] = work / "feed-123"; shutil.copytree(feed, snaps["123"])
    mb = lambda p: p.stat().st_size >> 20
    print(f"packed {v1}, {v2}, {v10}; AppImage {mb(app1)} MB, full beta.2 {mb(feed / f'PrimBeta-{v2}-{CHANNEL}-full.nupkg')} MB, "
          f"delta beta.2 {mb(feed / f'PrimBeta-{v2}-{CHANNEL}-delta.nupkg')} MB, delta beta.10 {mb(feed / f'PrimBeta-{v10}-{CHANNEL}-delta.nupkg')} MB")
    signed_feed = load_signer()
    sig_name = f"releases.{CHANNEL}.signed.json"

    def variant(name: str, base: str, edit) -> Path:
        d = work / f"feed-{name}"
        shutil.copytree(snaps[base], d)
        edit(d)
        return d

    def resign(key: Path, channel: str):
        def f(d: Path):
            feed_json = json.loads((d / f"releases.{CHANNEL}.json").read_text())
            (d / sig_name).write_text(json.dumps(signed_feed(feed_json, channel, key, d)))
        return f

    def flip_package(d: Path):
        p = d / f"PrimBeta-{v2}-{CHANNEL}-full.nupkg"
        b = bytearray(p.read_bytes()); b[len(b) // 2] ^= 0xFF; p.write_bytes(bytes(b))

    def tamper_feed(d: Path):
        p = d / sig_name
        env = json.loads(p.read_text())
        env["Payload"] = base64.b64encode(base64.b64decode(env["Payload"]) + b" ").decode()
        p.write_text(json.dumps(env))

    def empty_sig(d: Path):
        p = d / sig_name
        env = json.loads(p.read_text()); env["Signature"] = ""
        p.write_text(json.dumps(env))

    srv = Feed(a.port)
    counter = [0]
    try:
        def fresh():
            counter[0] += 1
            base = work / f"run{counter[0]}"
            inst, home, rt = base / "inst", base / "home", base / "rt"
            inst.mkdir(parents=True); home.mkdir()
            rt.mkdir(mode=0o700)
            shutil.copy2(app1, inst / "PrimBeta.AppImage")
            return inst, home, rt

        def go(feeddir: Path | None, args: str = "", cut: str | None = None, keep=None, serve: bool = True, ro: bool = False):
            inst, home, rt = keep or fresh()
            shutil.rmtree(home / "out", ignore_errors=True)
            srv.dir, srv.cut = feeddir, cut
            srv.requests.clear()
            before = sha(inst / "PrimBeta.AppImage")
            res = r.sandbox(inst, home, rt, args, ro=ro)
            res["changed"] = sha(inst / "PrimBeta.AppImage") != before
            res["requests"] = list(srv.requests)
            res["keep"] = (inst, home, rt)
            return res

        def stays(label: str, res):
            r.check(res["started"], f"{label}: still starts")
            r.check(res["running"] == v1, f"{label}: the running supervisor reports {v1} (got {res['running']})")
            r.check(res["disk"].endswith(v1), f"{label}: `prim --version` of the AppImage on disk says {v1} ({res['disk']!r})")
            r.check(not res["changed"], f"{label}: the AppImage file on disk is byte-identical")
            r.check(res["leftover"] == "0", f"{label}: nothing left running ({res['leftover']} {res['leftover_cmd'][:200]})")

        print("== positive: beta.1 started alone")
        up = go(snaps["12"])
        r.check(up["started"], "update: starts")
        r.check(f"updating {v1} to {v2}" in up["log"], "update: says it is updating")
        r.check(up["running"] == v2, f"update: the running supervisor reports {v2} (got {up['running']})")
        r.check(up["disk"].endswith(v2), f"update: `prim --version` of the AppImage on disk says {v2} ({up['disk']!r})")
        r.check(up["changed"] and up["leftover"] == "0", "update: the AppImage was replaced, nothing left running")
        r.check(set(up["requests"]) == {sig_name, f"PrimBeta-{v2}-{CHANNEL}-full.nupkg"},
                f"update: only the signed feed and the full package were requested ({up['requests']})")
        print("== started again, current: no download")
        cur = go(snaps["12"], keep=up["keep"])
        r.check(cur["started"] and cur["running"] == v2 and "updating" not in cur["log"], "current: starts as beta.2, no update attempted")
        r.check(cur["requests"] == [sig_name], f"current: asked only for the feed ({cur['requests']})")
        print("== delta and semver: the beta.2 install, feed now offers beta.10 (beta.10 > beta.2)")
        dl = go(snaps["123"], keep=up["keep"])
        r.check(dl["running"] == v10 and dl["disk"].endswith(v10), f"delta: now running {v10} ({dl['running']}, {dl['disk']!r})")
        r.check(f"patched {v10} from the small delta" in dl["log"], "delta: applied from the small delta")
        r.check(not any("full.nupkg" in x for x in dl["requests"]), f"delta: the full package was not downloaded ({dl['requests']})")
        print("== semver, from scratch: beta.1 against a feed with beta.1, beta.2 and beta.10")
        sv = go(snaps["123"])
        r.check(sv["running"] == v10 and sv["disk"].endswith(v10), f"semver: beta.1 went to {v10}, not {v2} ({sv['running']})")
        print("== --no-update")
        nu = go(snaps["12"], args="--no-update")
        stays("--no-update", nu)
        r.check(nu["requests"] == [], f"--no-update: no request at all ({nu['requests']})")

        print("== replay: a feed older than one already seen is refused")
        inst, home, rt = fresh()
        up_d = home / ".cache/prim/updates"
        up_d.mkdir(parents=True, mode=0o700)
        (up_d / f"sequence.{CHANNEL}").write_text(str(2**63))
        rp = go(snaps["12"], keep=(inst, home, rt))
        stays("replay", rp)
        r.check("older than one already seen" in rp["log"], "replay: said so")
        r.check(not any("nupkg" in x for x in rp["requests"]), f"replay: no package downloaded ({rp['requests']})")

        print("== read-only install: refused with a plain message, never elevated")
        ro = go(snaps["12"], keep=fresh(), ro=True)
        stays("read-only install", ro)
        r.check("cannot write" in ro["log"], "read-only install: said it cannot write")

        print("== two updaters racing on one install: beta.2 held back until beta.10 has been applied")
        inst, home, rt = fresh()
        srv.dir, srv.cut, srv.hold = snaps["123"], None, (f"PrimBeta-{v2}-{CHANNEL}-full.nupkg", f"PrimBeta-{v10}-{CHANNEL}-full.nupkg")
        srv.sig_dirs = [snaps["12"], snaps["123"]]
        srv.gate.clear(); srv.requests.clear()
        rc = r.sandbox(inst, home, rt, "", env={"RACE": "1"})
        srv.hold, srv.sig_dirs = None, []
        r.check(rc["disk"].endswith(v10), f"race: the AppImage on disk ends on {v10} ({rc['disk']!r})")
        r.check("not newer" in rc["log"] + rc["log_v"], "race: the slower beta.2 updater refused to put beta.2 over beta.10")
        r.check(rc["leftover"] == "0", f"race: nothing left running ({rc['leftover']})")

        print("== an APPIMAGE of another pack is refused")
        other = work / "otherpack"
        p = subprocess.run([sys.executable, str(HERE / "pack-prim.py"), "--dir", pkgs[0][1], "--version", v1, "--output", str(other),
                            "--key", str(a.key), "--notes", str(a.notes), "--pack-id", "PrimOther"], text=True, capture_output=True)
        if p.returncode:
            r.check(False, f"wrong pack: could not build the other pack: {p.stderr[-300:]}")
        else:
            tree = work / "tree"; tree.mkdir()
            subprocess.run([str(app1), "--appimage-extract"], cwd=tree, capture_output=True, check=True, env={"PATH": "/usr/bin:/bin"})
            oi = work / "oi"; oi.mkdir()
            shutil.copy2(other / f"PrimOther-{CHANNEL}.AppImage", oi / "PrimOther.AppImage")
            h = sha(oi / "PrimOther.AppImage")
            inst, home, rt = fresh()
            res = r.sandbox(tree / "squashfs-root", home, rt, "", extra=["--bind", str(oi), "/opt/other"],
                            env={"RUN": "/opt/app/AppRun", "APPIMAGE": "/opt/other/PrimOther.AppImage"})
            r.check(res["started"], "wrong pack: still starts")
            r.check(sha(oi / "PrimOther.AppImage") == h, "wrong pack: the other pack's file is untouched")
            r.check("PrimOther" in res["log"] and "refusing" in res["log"], f"wrong pack: refused ({[l for l in res['log'].splitlines() if l.startswith('prim:')][:2]})")

        print("== negative cases: beta.1 must stay installed, running and startable")
        full2 = f"PrimBeta-{v2}-{CHANNEL}-full.nupkg"
        cases = [
            ("tampered package (digest mismatch)", variant("pkg", "12", flip_package), None, "update failed"),
            ("tampered feed (bad signature)", variant("feed", "12", tamper_feed), None, "no update check"),
            ("unsigned feed (no signed file)", variant("unsigned", "12", lambda d: (d / sig_name).unlink()), None, "no update check"),
            ("unsigned feed (empty signature)", variant("emptysig", "12", empty_sig), None, "no update check"),
            ("feed signed by a different key", variant("otherkey", "12", resign(a.other_key, CHANNEL)), None, "no update check"),
            ("wrong channel", variant("channel", "12", resign(a.key, "test-not-a-channel")), None, "no update check"),
            ("server dies mid-download", snaps["12"], full2, "update failed"),
            ("feed gone (404 for everything)", None, None, "no update check"),
        ]
        for label, d, cut, expect in cases:
            res = go(d, cut=cut)
            stays(label, res)
            says = [l for l in res["log"].splitlines() if l.startswith("prim:")]
            r.check(any(expect in l for l in says), f"{label}: said so ({says[:1]})")
        srv.stop()
        res = go(None)
        stays("no server at all", res)
        r.check(any("no update check" in l for l in res["log"].splitlines()), "no server at all: said so")
    finally:
        try:
            srv.stop()
        except Exception:
            pass
    print("not checked here: Windows, a machine without FUSE (the sandbox uses extract-and-run), a real feed, a real GPU")
    print("PASS" if not r.fails else f"FAIL ({len(r.fails)})")
    sys.exit(1 if r.fails else 0)


main()
