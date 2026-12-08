#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""AV1 M1 oracle: the local Alicia is posed from head and hands by IK. Desktop, headless sway, no room.

  tools/test-avatar-ik.py [--fault ik-off|swap-hands|head-visible|curl-flip|hand-roll] [--godot BIN] [--bundle DIR] [--out DIR]

One windowed Godot client inside a private headless sway, with one `prim session` so the client has its
daemon. `--avatar-test ik` (client/avatar/avatar_test.gd) puts the body through three fixed head-and-hands
poses, restated in that file, and measures the engine's own skeleton: hand bones within 5 cm of their wrist
targets, elbows bent below the shoulder-hand line (not inverted), hands on the correct side, feet on the floor
under the body, head under the eye point, fingers showing the scripted curls; then (check fixes) fingers must bend toward the palm side as curl goes 0 to 1 (signed, from drawn bone positions)
and each drawn palm normal and finger direction must match the controller's within 20 degrees in three poses, then renders the head from two
cameras that differ only in cull mask: the owner's (head must not be drawn) and a second one (it must).
A faulted run must exit non-zero (red before green). Outputs: OUT/ik.report.json, stills, logs.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, time
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["ik-off", "swap-hands", "head-visible", "curl-flip", "hand-roll"])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
BUNDLE = Path(a.bundle).resolve()
OUT = Path(a.out or f"/tmp/prim-avatar-ik-{os.getuid()}").resolve()
shutil.rmtree(OUT, ignore_errors=True)
OUT.mkdir(parents=True)
(OUT / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
RT = Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / f"avik-{os.getpid()}"
RT.mkdir(parents=True)
RT.chmod(0o700)
prim = BUNDLE / "target/debug/prim"
procs = []


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = BUNDLE / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    c = shutil.which("godot")
    if c:
        return c
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


def mesa_env(env):
    """Off NixOS the engine needs the Mesa Vulkan ICD (tools/run-client does the same)."""
    try:
        if "ID=nixos" in Path("/etc/os-release").read_text().split():
            return env
    except OSError:
        pass
    icd = "share/vulkan/icd.d/radeon_icd.x86_64.json"
    cands = [os.environ.get("PRIM_MESA"), str(BUNDLE / ".local/mesa")] + sorted(glob.glob(str(Path.home() / ".cache/prim-try/roots/mesa-*")))
    for c in cands:
        if c and (Path(c) / icd).exists():
            env["VK_DRIVER_FILES"] = str(Path(c) / icd)
            env["VK_LOADER_LAYERS_DISABLE"] = "~implicit~"
            break
    else:
        print("note: no Mesa Vulkan ICD found (set PRIM_MESA to a mesa store path); using the system driver", file=sys.stderr)
    return env


def spawn(name, argv, env=None, cwd=None):
    lf = open(OUT / f"{name}.log", "w")
    p = subprocess.Popen([str(x) for x in argv], env=env or os.environ.copy(), stdout=lf, stderr=subprocess.STDOUT,
                         stdin=subprocess.DEVNULL, start_new_session=True, cwd=cwd or BUNDLE)
    p.pname = name
    procs.append(p)
    return p


def cleanup(env):
    try:
        subprocess.run([prim, "ctl", "--socket", env["PRIM_SOCKET"], "session", "quit"], capture_output=True, timeout=20, env=env)
    except Exception:
        pass
    for p in reversed(procs):
        if p.poll() is None:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except Exception:
                pass
    for p in procs:
        try:
            p.wait(8)
        except Exception:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except Exception:
                pass
    shutil.rmtree(RT, ignore_errors=True)


def display():
    d = RT / "sway"
    d.mkdir(); d.chmod(0o700)
    (d / "cfg").write_text("default_border none\nfocus_follows_mouse no\n")
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK")}
    env.update(XDG_RUNTIME_DIR=str(d), WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="gles2", WLR_HEADLESS_OUTPUTS="1")
    spawn("sway", ["sway", "-c", d / "cfg"], env=env)
    for _ in range(100):
        socks = glob.glob(str(d / "wayland-*[0-9]"))
        if socks:
            break
        time.sleep(0.1)
    else:
        sys.exit("sway: no wayland socket")
    env["WAYLAND_DISPLAY"] = Path(socks[0]).name
    return env


def main():
    d = RT / "a"
    d.mkdir()
    penv = {k: v for k, v in os.environ.items() if k not in ("PRIM_SOCKET", "PRIM_EVENT_LOG")}
    penv.update(PRIM_SOCKET=str(d / "room.sock"), PRIM_BIN=str(prim), XDG_STATE_HOME=str(RT / "state"), XDG_DATA_HOME=str(RT / "data"), PRIM_NAME="avik")
    try:
        subprocess.run([prim, "ctl", "--socket", penv["PRIM_SOCKET"], "session", "ensure"], env=penv, capture_output=True, timeout=40)
        env = display()
        genv = dict(env)
        genv.update(penv)
        genv["XDG_RUNTIME_DIR"] = env["XDG_RUNTIME_DIR"]
        genv["PRIM_FAULT"] = a.fault or ""
        mesa_env(genv)
        p = spawn("godot", [godot_bin(), "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off",
                            "--max-fps", "60", "--resolution", "1280x720", "--", "--desktop", "--name", "avik", "--avatar-test", "ik", "--test-dir", OUT], env=genv)
        end = time.time() + 240
        while p.poll() is None and time.time() < end:
            time.sleep(0.5)
        if p.poll() is None:
            print("FAIL godot did not finish in 240 s; see godot.log")
            return 2
        rep = OUT / "ik.report.json"
        if not rep.exists():
            print(f"FAIL no report (rc={p.returncode}); see {OUT}/godot.log")
            return 2
        r = json.loads(rep.read_text())
        for c in r["checks"]:
            print(("PASS " if c["pass"] else "FAIL ") + c["name"] + ("" if c["pass"] else "  -- " + json.dumps(c["detail"])))
        print(f"{len(r['checks'])} checks, {r['failures']} failed (fault={a.fault or 'none'}); out={OUT}")
        return 1 if r["failures"] else 0
    finally:
        cleanup(penv)


sys.exit(main())
