#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Pictures of the video panel (media/video_panel) drawn by a windowed Godot in a private headless sway with
software Vulkan (no GPU, no room, no XR runtime, no sound, no session bus).

  tools/video-panel-shots.py --out DIR [--tree CHECKOUT] [--godot BIN] [--mesa STORE_PATH]

Writes DIR/panel-<state>.png (the panel alone) and DIR/view-<state>-<seated|close>.png (a camera in the room). Not a pass/fail test:
the tests are tools/test-video-panel*.gd; this is for looking at. Heavy-ish: run it through `local-job --cpus 4 -- ...`.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import die_with, scratch_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--out", required=True)
ap.add_argument("--tree", default=str(ROOT))
ap.add_argument("--godot")
ap.add_argument("--mesa", default=os.environ.get("PRIM_MESA"))
ap.add_argument("--script", help="another shots script to run the same way (default: video-panel-shots.gd)")
a = ap.parse_args()
TREE = Path(a.tree).resolve()
OUT = Path(a.out).absolute()
OUT.mkdir(parents=True, exist_ok=True)
RT = Path(tempfile.mkdtemp(prefix="vpshots-"))
procs = []
die = die_with(os.getpid())


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = TREE / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


def spawn(name, argv, env):
    p = subprocess.Popen([str(x) for x in argv], env=env, stdout=open(RT / f"{name}.log", "w"), stderr=subprocess.STDOUT,
                         stdin=subprocess.DEVNULL, start_new_session=True, cwd=TREE, preexec_fn=die)
    p.pname = name
    procs.append(p)
    return p


def main():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    mesa = a.mesa
    if not (mesa and (Path(mesa) / "share/vulkan/icd.d/lvp_icd.x86_64.json").exists()):
        sys.exit("no software Vulkan (lavapipe): pass --mesa STORE_PATH or set PRIM_MESA")
    env = scratch_env({k: v for k, v in os.environ.items() if k in ("PATH", "LANG", "LC_ALL", "TZ", "FONTCONFIG_FILE", "FONTCONFIG_PATH", "LD_LIBRARY_PATH")}, RT)
    env.update(VK_DRIVER_FILES=f"{mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json", VK_LOADER_LAYERS_DISABLE="~implicit~", LIBGL_ALWAYS_SOFTWARE="1",
               XR_RUNTIME_JSON="/nonexistent")
    (RT / "sway.cfg").write_text("output * resolution 1280x720\ndefault_border none\n")
    senv = dict(env)
    senv.update(WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman", WLR_HEADLESS_OUTPUTS="1", WLR_NO_HARDWARE_CURSORS="1")
    try:
        spawn("sway", ["sway", "-c", RT / "sway.cfg"], senv)
        for _ in range(100):
            socks = glob.glob(str(RT / "run/wayland-*[0-9]"))
            if socks:
                break
            time.sleep(0.1)
        else:
            sys.exit("sway: no wayland socket")
        env["WAYLAND_DISPLAY"] = Path(socks[0]).name
        script = Path(a.script).resolve() if a.script else Path(__file__).resolve().with_suffix(".gd")
        p = spawn("godot", [godot_bin(), "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", TREE / "client", "--xr-mode", "off",
                            "--resolution", "1280x720", "--script", script, "--", OUT], env)
        try:
            p.wait(300)
        except subprocess.TimeoutExpired:
            print("FAIL godot did not finish in 300 s")
            return 2
        shots = sorted(OUT.glob("*.png"))
        print("pictures:", *[str(s) for s in shots])
        return 0 if shots else 1
    finally:
        for p in reversed(procs):
            if p.poll() is None:
                try:
                    os.killpg(p.pid, signal.SIGTERM)
                except OSError:
                    pass
        for p in procs:
            try:
                p.wait(8)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)
        shutil.rmtree(RT, ignore_errors=True)


sys.exit(main())
