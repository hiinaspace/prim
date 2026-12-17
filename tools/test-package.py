#!/usr/bin/env python3
"""Run an installed copy (the output of tools/package-prim.py, or an unpacked Velopack payload)
in a sandbox that has no /nix and none of the builder's libraries.

  tools/test-package.py INSTALL_DIR --rootfs ROOT [--case pair|menu|all] [--src-client DIR] [--out DIR]

INSTALL_DIR is bound read-only at /opt/prim. ROOT is an unpacked distro image with the host
libraries installed (docs/PACKAGING.md). HOME and XDG_RUNTIME_DIR are fresh, the environment is
cleared, helper processes live in the sandbox's pid namespace and die with it.

Cases (tools/test-package-inner.sh runs them):
  pair  headless. Cold start with no session; the room is made with the menu's own Host button;
        a second profile joins; two verify windows (roster, poses, avatars, avatar follows pose,
        sees a walking); closing windows leaves the session up until the last one; killing the
        engine (SIGKILL) still stops the supervisor, room daemon and voice; `prim --version`
        and the running supervisor report the package version.
  menu  windowed (Xvfb, software Vulkan). The Esc menu from the exported pack and from the same
        client run from the source tree (--src-client) dump every tab; the two must match.
Exit 0 only when every check passed.
"""
import argparse, json, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def sandbox_cmd(install: Path, rootfs: Path, home: Path, rt: Path, inner: list[str], windowed: bool, case: str, src: Path | None) -> list[str]:
    uid = 1000
    cmd = ["bwrap", "--unshare-user", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--die-with-parent", "--new-session",
           "--uid", str(uid), "--gid", str(uid),
           "--ro-bind", str(rootfs), "/", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
           "--ro-bind", str(install), "/opt/prim",
           "--bind", str(home), "/home/prim", "--bind", str(rt), f"/run/user/{uid}",
           "--ro-bind", str(HERE / "test-package-inner.sh"), "/opt/test-inner.sh"]
    if src:
        cmd += ["--bind", str(src), "/opt/src-client"]
    cmd += ["--clearenv", "--setenv", "HOME", "/home/prim", "--setenv", "XDG_RUNTIME_DIR", f"/run/user/{uid}",
            "--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin", "--setenv", "OUT", "/home/prim/out",
            "--setenv", "WINDOWED", "1" if windowed else "0", "--setenv", "CASE", case,
            "--setenv", "LANG", "C.UTF-8", "--share-net", *inner]
    return cmd


BAD_LOG = re.compile(r"Can't open file|failed to load|SCRIPT ERROR|Parse Error|Can't open dynamic library|"
                     r"cannot open shared object|symbol lookup error|GDExtension.*(failed|error)|room-video: unavailable", re.I)
EXPECTED = re.compile(r"alicia|OpenXR|no rendering device \(headless\)", re.I)  # sample avatar left out on purpose


class Result:
    def __init__(self):
        self.ok = True

    def check(self, good: bool, msg: str):
        print(f"  {'ok  ' if good else 'FAIL'} {msg}")
        self.ok = self.ok and good


def norm(line: str) -> str:
    """Member keys, ids and live numbers differ between two runs; the structure must not."""
    line = re.sub(r"[0-9a-f]{6,}", "X", line)
    line = re.sub(r"\b\d+(\.\d+)?\s*(ms|dB|%)", "N", line)
    return line


def compare_menus(r: Result, pack: dict, src: dict):
    r.check(set(pack["tabs"]) == set(src["tabs"]), f"menu tabs match: {sorted(pack['tabs'])} vs {sorted(src['tabs'])}")
    for t in sorted(set(pack["tabs"]) & set(src["tabs"])):
        a, b = pack["tabs"][t], src["tabs"][t]
        r.check(a["controls"] == b["controls"], f"{t}: same controls ({len(a['controls'])})")
        da, db = [norm(x) for x in a["dump"]], [norm(x) for x in b["dump"]]
        same = da == db
        r.check(same, f"{t}: same panel dump ({len(da)} lines)")
        if not same:
            for x, y in zip(da, db):
                if x != y:
                    print(f"       pack: {x[:160]}\n       src:  {y[:160]}")
                    break
            if len(da) != len(db):
                print(f"       line counts {len(da)} vs {len(db)}")


def run_case(a, case: str, install: Path, rootfs: Path) -> bool:
    windowed = case == "menu"
    work = Path(tempfile.mkdtemp(prefix="prim-sandbox-"))
    home, rt = work / "home", work / "rt"
    home.mkdir(); rt.mkdir(mode=0o700)
    src = None
    if case == "menu":
        if not a.src_client:
            print("  FAIL menu case needs --src-client (package-prim.py --source-client-out)")
            return False
        src = work / "src-client"
        shutil.copytree(a.src_client, src, symlinks=True)
        # the source tree's staged extension libraries are nix-built; the sandbox rootfs is not nix,
        # so overlay the packed (patched) copies of the same libraries
        packed = {f.name: f for d in (Path(install) / "engine", Path(install) / "engine" / "lib", Path(install) / "engine" / "bin" / "linux") for f in d.glob("*.so*")}
        for f in (src / "bin" / "linux").glob("*"):
            if f.name in packed:
                f.unlink()
                shutil.copy2(packed[f.name], f)
        for name, f in packed.items():  # libraries the packer renamed (private SONAMEs) have no source twin
            if name.startswith("libprim-") and not (src / "bin" / "linux" / name).exists():
                shutil.copy2(f, src / "bin" / "linux" / name)
    cmd = sandbox_cmd(install, rootfs, home, rt, ["/bin/bash", "/opt/test-inner.sh"], windowed, case, src)
    r = Result()
    print(f"== case {case} (rootfs {rootfs.name})")
    try:
        p = subprocess.run(cmd, text=True, capture_output=True, timeout=a.timeout)
        steps = p.stdout.strip()
        print(steps)
        if p.stderr.strip():
            print(p.stderr.strip()[-1200:])
        r.check(p.returncode == 0, f"sandbox script exit {p.returncode}")
    except subprocess.TimeoutExpired:
        print("  FAIL timed out")
        r.ok = False
        steps = ""
    out = home / "out"
    steps_txt = (out / "steps.txt").read_text() if (out / "steps.txt").exists() else ""
    r.check(not re.search(r"^FAIL", steps_txt, re.M), "no FAIL step in the scenario")
    for line in steps_txt.splitlines():
        print("   ", line)
    version = ""
    m = re.search(r"prim --version: prim (\S+)", steps)
    if m:
        version = m.group(1)
    info = json.loads((Path(install) / "package-info.json").read_text())
    r.check(version == info["version"], f"`prim --version` says {version!r}, package-info says {info['version']!r}")
    if case == "pair":
        try:
            sv = json.loads((out / "session-status-a.json").read_text())
            r.check(sv.get("version") == info["version"], f"the running supervisor reports version {sv.get('version')!r}")
        except (OSError, ValueError):
            r.check(False, "supervisor status readable")
        for n in ("a", "b"):
            try:
                mj = json.loads((out / f"menu-{n}.json").read_text())
                r.check(mj["phase_start"] == "choose", f"{n}: cold start shows the room choice (phase {mj['phase_start']})")
                if n == "a":
                    r.check(mj["hosted"] is True and mj["phase_end"] == "in_room", "a: the menu's Host button put it in an open room")
            except (OSError, ValueError, KeyError):
                r.check(False, f"{n}: menu report")
            try:
                rep = json.loads((out / f"{n}.json").read_text())
            except (OSError, ValueError):
                r.check(False, f"{n}: no verify report")
                log = out / f"{n}.log"
                print((log.read_text()[-1200:] if log.exists() else "  (no client log)"))
                continue
            for c in rep["checks"]:
                name = c["name"]
                if "follows pose" in name and n == "b":
                    continue
                if "moves" in name:
                    if n != "b":
                        continue
                    name = "sees a walking (last 3 s)"
                r.check(c["pass"], f"{n}: {name}")
        r.check("leftover supervisor/room/voice processes: 0" in steps_txt, "nothing left running after the windows closed or were killed")
        hooks = re.search(r"^HOOKS engine_debug=(\w+) native_debug=(\w+) fault=\[(.*?)\] raw=\[(.*?)\]", steps_txt, re.M)
        r.check(bool(hooks) and hooks.group(3) == "" and hooks.group(4) == "nomove", "a PRIM_FAULT value in the environment is ignored (test hooks off)")
        if a.release_engine:
            r.check(bool(hooks) and hooks.group(1) == "false", "the engine is a release build (OS.is_debug_build() is false)")
    if case == "menu":
        try:
            pack = json.loads((out / "menu-pack.json").read_text())
            srcj = json.loads((out / "menu-src.json").read_text())
            r.check(pack["hosted"] is True, "pack: cold start, the menu's Host button put it in a room")
            r.check(srcj["hosted"] is True, "source tree: same")
            compare_menus(r, pack, srcj)
        except (OSError, ValueError, KeyError) as e:
            r.check(False, f"menu reports readable ({e})")
        png = out / "pack.png"
        r.check(png.exists() and png.stat().st_size > 2000, f"pack: screenshot ({png.stat().st_size if png.exists() else 0} bytes)")
        r.check("leftover after pack run: 0" in steps_txt, "nothing left running after the last window closed")
    for log in sorted(out.glob("*.log")) if out.exists() else []:
        lines = [l for l in log.read_text(errors="replace").splitlines() if BAD_LOG.search(l) and not EXPECTED.search(l)]
        for l in lines[:5]:
            r.check(False, f"{log.name}: {l.strip()[:200]}")
    if a.out and out.exists():
        dest = Path(a.out) / case
        shutil.rmtree(dest, ignore_errors=True)
        shutil.copytree(out, dest)
    shutil.rmtree(work, ignore_errors=True)
    return r.ok


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("install")
    ap.add_argument("--rootfs", required=True)
    ap.add_argument("--case", default="all", choices=["pair", "menu", "all"])
    ap.add_argument("--src-client", help="the client source tree with the extension libraries staged (package-prim.py --source-client-out)")
    ap.add_argument("--out", help="keep logs and reports here")
    ap.add_argument("--timeout", type=int, default=420)
    ap.add_argument("--release-engine", action="store_true", help="also require the engine to be a release build (the portable package ships one)")
    a = ap.parse_args()
    install, rootfs = Path(a.install).resolve(), Path(a.rootfs).resolve()
    if (rootfs / "nix").exists():
        sys.exit("the sandbox root must not have /nix")
    for d in ("opt/prim", "opt/src-client", "home/prim", "run/user/1000"):  # mount points (the root is bound read-only)
        (rootfs / d).mkdir(parents=True, exist_ok=True)
    (rootfs / "opt/test-inner.sh").touch()
    cases = ["pair", "menu"] if a.case == "all" else [a.case]
    ok = all([run_case(a, c, install, rootfs) for c in cases])
    print("not checked here: a real GPU window, input, a headset, an HTTPS media load")
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
