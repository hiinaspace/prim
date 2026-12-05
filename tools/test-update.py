#!/usr/bin/env python3
"""Gate: a beta.1 install updates to beta.2 from a signed feed served on 127.0.0.1 only.

  tools/test-update.py --installed PrimBeta-beta.1.AppImage --feed .local/beta-feed --key .local/keys/beta-test.pem

Serves --feed on 127.0.0.1 (random port), fetches releases.beta-linux.signed.json over HTTP, verifies the RSA-PSS
signature with the public half of --key, picks the newest Full asset above the installed version, downloads it and
checks sha256 against the signed feed, then applies it with Velopack's own UpdateNix (taken from the installed
copy) and checks that the AppImage on disk is now the new version and starts (`prim play --help`).
A throwaway HOME and --rootDir-free apply: only the copied AppImage is touched. Nothing is published.
"""
import argparse, base64, hashlib, http.server, json, os, shutil, subprocess, sys, tempfile, threading, urllib.request
from pathlib import Path

CHANNEL = "beta-linux"


def ver(v: str):
    core, _, pre = v.partition("-")
    return tuple(int(x) for x in core.split(".")), pre.split(".") if pre else ["~"]


def run(cmd, **k):
    return subprocess.run(cmd, text=True, capture_output=True, **k)


def info(appimage: Path, work: Path, tag: str) -> dict:
    d = work / f"x-{tag}"
    shutil.rmtree(d, ignore_errors=True)
    d.mkdir(parents=True)
    r = run([str(appimage), "--appimage-extract", "usr/bin/package-info.json"], cwd=d)
    return json.loads((d / "squashfs-root/usr/bin/package-info.json").read_text())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--installed", type=Path, required=True)
    ap.add_argument("--feed", type=Path, required=True)
    ap.add_argument("--key", type=Path, required=True)
    ap.add_argument("--rootfs", type=Path, help="clean distro root (as tools/test-package.py): start the updated copy inside bwrap with it, since the dev host lacks the host libraries")
    a = ap.parse_args()
    fails = []

    def check(ok, msg):
        print(("  ok   " if ok else "  FAIL ") + msg)
        if not ok:
            fails.append(msg)

    work = Path(tempfile.mkdtemp(prefix="prim-update-"))
    app = work / "app/PrimBeta.AppImage"
    app.parent.mkdir()
    shutil.copy2(a.installed, app)
    before = info(app, work, "before")["version"]
    updater = work / "x-before/squashfs-root/usr/bin/UpdateNix"
    run([str(app), "--appimage-extract"], cwd=work / "x-before")
    check(updater.exists(), f"installed {before}: UpdateNix present")

    class Q(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *x): pass
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), lambda *x, **k: Q(*x, directory=str(a.feed), **k))
    port = srv.server_address[1]
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{port}"
    try:
        env_ok = srv.server_address[0] == "127.0.0.1"
        check(env_ok, f"feed bound to 127.0.0.1:{port} only")
        env = json.loads(urllib.request.urlopen(f"{base}/releases.{CHANNEL}.signed.json").read())
        payload = base64.b64decode(env["Payload"])
        sig = work / "sig"; sig.write_bytes(base64.b64decode(env["Signature"]))
        pub = work / "pub.pem"
        pub.write_text(run(["openssl", "pkey", "-in", str(a.key), "-pubout"]).stdout)
        pl = work / "payload"; pl.write_bytes(payload)
        v = run(["openssl", "dgst", "-sha256", "-verify", str(pub), "-sigopt", "rsa_padding_mode:pss",
                 "-sigopt", "rsa_pss_saltlen:digest", "-signature", str(sig), str(pl)])
        check(v.returncode == 0, "signed feed verifies against the throwaway public key")
        bad = work / "bad"; bad.write_bytes(payload + b" ")
        v2 = run(["openssl", "dgst", "-sha256", "-verify", str(pub), "-sigopt", "rsa_padding_mode:pss",
                  "-sigopt", "rsa_pss_saltlen:digest", "-signature", str(sig), str(bad)])
        check(v2.returncode != 0, "a tampered payload does not verify")
        feed = json.loads(payload)
        check(feed["Channel"] == CHANNEL, f"channel is {CHANNEL}")
        fulls = [x for x in feed["Feed"]["Assets"] if x["Type"] == "Full" and ver(x["Version"]) > ver(before)]
        check(bool(fulls), f"feed offers a version newer than {before}")
        if not fulls:
            return finish(fails, srv)
        new = max(fulls, key=lambda x: ver(x["Version"]))
        pkg = work / new["FileName"]
        with urllib.request.urlopen(f"{base}/{new['FileName']}") as r, open(pkg, "wb") as f:
            shutil.copyfileobj(r, f)
        check(hashlib.sha256(pkg.read_bytes()).hexdigest().upper() == new["SHA256"].upper(), "downloaded package sha256 matches the signed feed")
        home = work / "home"; home.mkdir()
        env2 = dict(os.environ, HOME=str(home), APPIMAGE=str(app), APPDIR=str(work / "x-before/squashfs-root"))
        r = run([str(updater), "apply", "--package", str(pkg), "--norestart", "--silent"], env=env2, timeout=300)
        check(r.returncode == 0, f"UpdateNix apply exit {r.returncode}")
        after = info(app, work, "after")["version"]
        check(after == new["Version"] and after != before, f"installed copy went {before} -> {after}")
        if a.rootfs:
            cmd = ["bwrap", "--unshare-user", "--unshare-pid", "--die-with-parent", "--ro-bind", str(a.rootfs), "/", "--proc", "/proc", "--dev", "/dev",
                   "--tmpfs", "/tmp", "--ro-bind", str(app.parent), "/opt/prim", "--bind", str(home), "/home/prim", "--clearenv",
                   "--setenv", "HOME", "/home/prim", "--setenv", "PATH", "/usr/bin:/bin", "/opt/prim/PrimBeta.AppImage", "--appimage-extract-and-run", "play", "--help"]
        else:
            cmd = [str(app), "--appimage-extract-and-run", "play", "--help"]
        s = run(cmd, timeout=120)
        check(s.returncode in (0, 2) and "prim play" in (s.stdout + s.stderr), "updated copy starts (prim play --help)" + ("" if s.returncode in (0, 2) else " rc=%d %s" % (s.returncode, (s.stdout + s.stderr)[-300:])))
    finally:
        srv.shutdown()
        srv.server_close()
        shutil.rmtree(work, ignore_errors=True)
    finish(fails, srv)


def finish(fails, srv):
    print("not checked here: in-app Rust updater (R2), delta apply, a fresh machine without FUSE, Windows")
    print("PASS" if not fails else "FAIL")
    sys.exit(1 if fails else 0)


main()
