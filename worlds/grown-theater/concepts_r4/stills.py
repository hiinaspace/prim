#!/usr/bin/env python3
"""Run project/stills.gd in a private headless sway. `--soft` uses lavapipe (CPU, needs PRIM_MESA); without it the host's GPU driver.
  stills.py --godot BIN --client REPO/client --world F.glb --out DIR --frames bright=a.png,mid=b.png --views views.json [--layer X.gdshader] [--params p.json] [--mesh Node=X.gdshader ...]"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ap = argparse.ArgumentParser()
for k in ("godot", "client", "world", "out", "frames", "views"):
    ap.add_argument("--" + k, required=True)
ap.add_argument("--layer", default=""); ap.add_argument("--params"); ap.add_argument("--mesh", action="append", default=[])
ap.add_argument("--libs", default="", help="extra library directory for the engine"); ap.add_argument("--only", default=""); ap.add_argument("--res", default="1280x720"); ap.add_argument("--soft", action="store_true"); ap.add_argument("--timeout", type=int, default=1500)
a = ap.parse_args()
rt = Path(tempfile.mkdtemp(prefix="c4-")); out = Path(a.out).resolve(); out.mkdir(parents=True, exist_ok=True)
proj = rt / "project"; shutil.copytree(HERE / "project", proj); shutil.copytree(Path(a.client) / "world", proj / "world", ignore=shutil.ignore_patterns("tests", "swatch_viewer*"))
views = json.loads(Path(a.views).read_text())
if a.only:
    views = [v for v in views if v[0] in a.only.split(",")]
job = dict(world=str(Path(a.world).resolve()), out=str(out), frames={k: str(Path(v).resolve()) for k, v in (e.split("=") for e in a.frames.split(","))}, views=views,
           rock_layer=str(Path(a.layer).resolve()) if a.layer else "", params=json.loads(Path(a.params).read_text()) if a.params else {},
           meshes={k: str(Path(v).resolve()) for k, v in (e.split("=") for e in a.mesh)})
run = rt / "run"; run.mkdir(mode=0o700); (rt / "cfg").write_text("default_border none\nfocus_follows_mouse no\n")
env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK")}
env.update(XDG_RUNTIME_DIR=str(run), HOME=str(rt), XDG_DATA_HOME=str(rt / "data"), XDG_CONFIG_HOME=str(rt / "conf"), XDG_CACHE_HOME=str(rt / "cache"), WLR_BACKENDS="headless", DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/no-bus", WLR_LIBINPUT_NO_DEVICES="1", WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="pixman" if a.soft else "gles2", C4_JOB=json.dumps(job))
if a.soft:
    env.update(VK_DRIVER_FILES=f"{os.environ['PRIM_MESA']}/share/vulkan/icd.d/lvp_icd.x86_64.json", VK_LOADER_LAYERS_DISABLE="~implicit~", LIBGL_ALWAYS_SOFTWARE="1")
sway = subprocess.Popen(["sway", "-c", str(rt / "cfg")], env=env, stdout=open(out / "sway.log", "w"), stderr=subprocess.STDOUT, start_new_session=True)
rc = 1
try:
    for _ in range(150):
        s = glob.glob(str(run / "wayland-*[0-9]"))
        if s: break
        time.sleep(0.1)
    else:
        sys.exit("sway did not start: " + (out / "sway.log").read_text()[-600:])
    env["WAYLAND_DISPLAY"] = Path(s[0]).name
    if a.libs:
        env["LD_LIBRARY_PATH"] = a.libs + ":" + env.get("LD_LIBRARY_PATH", "")
    g = [a.godot]
    subprocess.run(g + ["--headless", "--path", str(proj), "--import"], env=env, stdout=open(out / "import.log", "w"), stderr=subprocess.STDOUT, timeout=300)
    with open(out / "godot.log", "w") as lf:
        gp = subprocess.Popen(g + ["--display-driver", "wayland", "--audio-driver", "Dummy", "--xr-mode", "off", "--path", str(proj), "--resolution", a.res], env=env, stdout=lf, stderr=subprocess.STDOUT)
    end = time.time() + a.timeout
    while gp.poll() is None and time.time() < end and "Parse error" not in (out / "godot.log").read_text():
        time.sleep(0.5)
    if gp.poll() is None:
        gp.kill()
    rc = gp.wait()
    log = (out / "godot.log").read_text()
    print("\n".join(l for l in log.splitlines() if "concept-stills" in l or "ERROR" in l or "SHADER" in l.upper() or l.startswith("E ") or "error(" in l)[-4000:])
finally:
    os.killpg(sway.pid, signal.SIGTERM); sway.wait(10); shutil.rmtree(rt, ignore_errors=True)
sys.exit(rc)
