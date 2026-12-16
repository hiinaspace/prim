#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Stills of Alicia's mouth at chosen viseme weights (client/avatar/mouth_stills.gd), and the blend shape values behind them.

  tools/test-mouth-stills.py --bundle DIR --mesa STORE_PATH [--out DIR] [--side 1|-1]

The windowed Godot client project in a private headless sway with software Vulkan (no GPU, no audio, no session bus, no XR
runtime). DIR is a CI/try bundle (prim-try.json names the engine; client/bin/linux has the debug native library); the project
is copied to a scratch directory so nothing in the bundle changes. Output: PNGs and stills.json. Light: one window, a few seconds.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--bundle", required=True)
ap.add_argument("--mesa", default=os.environ.get("PRIM_MESA"))
ap.add_argument("--out")
ap.add_argument("--side", default="1")
a = ap.parse_args()
OUT = fresh_out(a.out, "prim-mouth-stills-")
BUNDLE = Path(a.bundle).resolve()
RT = Path(tempfile.mkdtemp(prefix="prim-stills-rt-"))
godot = str(Path(json.loads((BUNDLE / "prim-try.json").read_text())["engine"]) / "bin/godot")
procs = []
parent = os.getpid()


def spawn(name, argv, env, cwd):
    p = subprocess.Popen([str(x) for x in argv], env=env, stdout=open(OUT / f"{name}.log", "w"), stderr=subprocess.STDOUT,
                         stdin=subprocess.DEVNULL, start_new_session=True, cwd=cwd, preexec_fn=die_with(parent))
    procs.append(p)
    return p


def main():
    proj = RT / "proj"
    shutil.copytree(ROOT / "client", proj, ignore=shutil.ignore_patterns(".godot", "bin"))
    os.symlink(BUNDLE / "client/bin", proj / "bin")
    for d in ("home", "cfg", "data", "state", "cache", "run"):
        (RT / d).mkdir(exist_ok=True)
    (RT / "run").chmod(0o700)
    e = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "TZ", "FONTCONFIG_FILE", "FONTCONFIG_PATH") if k in os.environ}
    e.update(HOME=str(RT / "home"), XDG_CONFIG_HOME=str(RT / "cfg"), XDG_DATA_HOME=str(RT / "data"), XDG_STATE_HOME=str(RT / "state"),
             XDG_CACHE_HOME=str(RT / "cache"), XDG_RUNTIME_DIR=str(RT / "run"), DBUS_SESSION_BUS_ADDRESS=f"unix:path={RT}/no-bus",
             PULSE_SERVER="unix:/nonexistent-stills", ALSA_CONFIG_PATH=str(RT / "none.conf"))
    (RT / "none.conf").write_text("pcm.!default { type null }\nctl.!default { type null }\n")
    e.update(VK_DRIVER_FILES=f"{a.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json", VK_LOADER_LAYERS_DISABLE="~implicit~", LIBGL_ALWAYS_SOFTWARE="1")
    try:
        r = subprocess.run([godot, "--headless", "--path", str(proj), "--import"], env=e, capture_output=True, timeout=300,
                           stdin=subprocess.DEVNULL, preexec_fn=die_with(parent))
        (RT / "sway.cfg").write_text("output * resolution 1280x720\ndefault_border none\n")
        se = dict(e)
        se.update(WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman", WLR_HEADLESS_OUTPUTS="1", WLR_NO_HARDWARE_CURSORS="1")
        spawn("sway", ["sway", "-c", RT / "sway.cfg"], se, RT)
        for _ in range(100):
            socks = glob.glob(str(RT / "run/wayland-*[0-9]"))
            if socks:
                break
            time.sleep(0.1)
        else:
            sys.exit("sway: no wayland socket")
        ge = dict(e)
        ge["WAYLAND_DISPLAY"] = Path(socks[0]).name
        g = spawn("godot", [godot, "--path", proj, "--rendering-driver", "vulkan", "--display-driver", "wayland", "-s", "res://avatar/mouth_stills.gd",
                            "--", "--out", OUT, "--side", a.side], ge, proj)
        try:
            rc = g.wait(240)
        except subprocess.TimeoutExpired:
            rc = None
        print("godot rc", rc)
    finally:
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
    print("output directory:", OUT)


main()
