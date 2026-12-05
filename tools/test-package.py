#!/usr/bin/env python3
"""Run an installed copy (the output of tools/package-prim.py, or an unpacked Velopack payload)
in a sandbox that has no /nix and none of the builder's libraries.

  tools/test-package.py INSTALL_DIR --rootfs UBUNTU_ROOT [--out DIR] [--shell]

INSTALL_DIR is bound read-only at /opt/prim. UBUNTU_ROOT is an unpacked Ubuntu base image with
the host libraries installed (README in docs/PACKAGING.md lists them). HOME and
XDG_RUNTIME_DIR are fresh; the environment is cleared. Inside, tools/test-package-inner.sh puts
two profiles in one room and runs a headless client each (`--verify`, as `prim-try --pair
--check` does), then this script reads the clients' reports. Exit 0 only when every check
passed. Helper processes live in the sandbox's own pid namespace and die with it.
"""
import argparse, json, os, shutil, subprocess, sys, tempfile
from pathlib import Path


def sandbox_cmd(install: Path, rootfs: Path, home: Path, rt: Path, inner: list[str], windowed: bool = False) -> list[str]:
    uid = 1000
    return ["bwrap", "--unshare-user", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--die-with-parent", "--new-session",
            "--uid", str(uid), "--gid", str(uid),
            "--ro-bind", str(rootfs), "/", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
            "--ro-bind", str(install), "/opt/prim",
            "--bind", str(home), "/home/prim", "--bind", str(rt), f"/run/user/{uid}",
            "--ro-bind", str(Path(__file__).resolve().parent / "test-package-inner.sh"), "/opt/test-inner.sh",
            "--clearenv", "--setenv", "HOME", "/home/prim", "--setenv", "XDG_RUNTIME_DIR", f"/run/user/{uid}",
            "--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin", "--setenv", "OUT", "/home/prim/out", "--setenv", "WINDOWED", "1" if windowed else "0",
            "--setenv", "LANG", "C.UTF-8", "--share-net", *inner]



def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("install")
    ap.add_argument("--rootfs", required=True)
    ap.add_argument("--out", help="keep logs and reports here")
    ap.add_argument("--windowed", action="store_true", help="real windows on a virtual X display (Xvfb in the root) with software Vulkan")
    ap.add_argument("--shell", action="store_true", help="open a shell in the sandbox instead of the check")
    ap.add_argument("--timeout", type=int, default=240)
    a = ap.parse_args()
    install, rootfs = Path(a.install).resolve(), Path(a.rootfs).resolve()
    assert not (rootfs / "nix").exists(), "the sandbox root must not have /nix"
    for d in ("opt/prim", "home/prim", "run/user/1000"):  # mount points (the root is bound read-only)
        (rootfs / d).mkdir(parents=True, exist_ok=True)
    (rootfs / "opt/test-inner.sh").touch()
    work = Path(tempfile.mkdtemp(prefix="prim-sandbox-"))
    home, rt = work / "home", work / "rt"
    home.mkdir(); rt.mkdir(mode=0o700)
    # bwrap maps our uid to 1000 inside; the dirs are ours, so they are writable there
    cmd = sandbox_cmd(install, rootfs, home, rt, ["/bin/bash", "-l"] if a.shell else ["/bin/bash", "/opt/test-inner.sh"], a.windowed)
    if a.shell:
        return subprocess.call(cmd)
    try:
        p = subprocess.run(cmd, text=True, capture_output=True, timeout=a.timeout)
        print(p.stdout.strip())
        if p.stderr.strip():
            print(p.stderr.strip()[-1500:])
        inner_rc = p.returncode
    except subprocess.TimeoutExpired:
        print("FAIL timed out")
        inner_rc = 124
    out = home / "out"
    ok = inner_rc == 0
    for n in ("a", "b"):
        try:
            rep = json.loads((out / f"{n}.json").read_text())
        except (OSError, ValueError):
            print(f"  FAIL {n}: no report"); ok = False
            log = out / f"{n}.log"
            print((log.read_text()[-1500:] if log.exists() else "  (no client log)"))
            continue
        for c in rep["checks"]:
            name = c["name"]
            if "follows pose" in name and n == "b":  # a walks; b sees a lagging by design
                continue
            if "moves" in name:
                if n != "b":
                    continue
                name = "sees a walking (last 3 s)"
            print(f"  {'ok  ' if c['pass'] else 'FAIL'} {n}: {name}")
            ok = ok and c["pass"]
    # Log lines that mean something is missing from the package (not "no headset" or "no audio server").
    import re
    bad_log = re.compile(r"Can't open file|failed to load|SCRIPT ERROR|Parse Error|Can't open dynamic library|"
                         r"cannot open shared object|symbol lookup error|GDExtension.*(failed|error)|room-video: unavailable", re.I)
    expected = re.compile(r"alicia|OpenXR|no rendering device \(headless\)", re.I)  # sample avatar left out on purpose
    for n in ("a", "b"):
        log = out / f"{n}.log"
        if log.exists():
            lines = [l for l in log.read_text(errors="replace").splitlines() if bad_log.search(l) and not expected.search(l)]
            for l in lines[:6]:
                print(f"  FAIL {n} log: {l.strip()[:200]}")
            ok = ok and not lines
    if a.windowed:
        for n in ("a", "b"):
            png = out / f"{n}.png"
            good = png.exists() and png.stat().st_size > 2000
            print(f"  {'ok  ' if good else 'FAIL'} {n}: screenshot written ({png.stat().st_size if png.exists() else 0} bytes)")
            ok = ok and good
    if a.out:
        shutil.rmtree(a.out, ignore_errors=True)
        shutil.copytree(out, a.out, dirs_exist_ok=True) if out.exists() else None
        for n in ("a", "b"):
            d = home / f".local/state/prim/profiles/{n}/state/prim/session"
            if d.exists():
                shutil.copytree(d, Path(a.out) / f"session-{n}", dirs_exist_ok=True)
    shutil.rmtree(work, ignore_errors=True)
    print("not checked here: a real window, GPU, voice, input, a headset")
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
