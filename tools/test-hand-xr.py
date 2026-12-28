#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "pillow"]
# ///
"""The hand-data view in a real OpenXR session's eye buffers (GPU desktop only, never S's VR session).

  tools/test-hand-xr.py [--fault handview-off] [--bundle DIR] [--out DIR] [--xrprobe DIR] [--monado DIR]

client/avatar/hand_xr_test.gd under xrprobe-run (private Monado, remote driver with simulated hand tracking, null
compositor, private headless Weston) with tools/hand_xr_scenario.py driving the body. A scratch copy of the bundle's client
gets an override.cfg turning on XR_EXT_hand_tracking and its data source. Checks (here, on the saved crops):
  the runtime reports 26 valid joints per hand; the view's labels name the source and the right label shows A/X touched;
  in BOTH eyes the view changes >= 0.3% of the crop's pixels between off and on, and some changed pixels are the dots'
  white and the axes' red, green and blue.  --fault handview-off: the view is never drawn (must FAIL the pixel checks).
Runtime: the Monado in ~/code/godot-xrprobe/.local/monado (--monado, or MONADO=). Monado 5b133708 (xrprobe's
.local/monado-5b133708) segfaults this engine at XR start. The engine starts with its own Vulkan loader preloaded, as
`prim-try --xr` does (c2b2e03): otherwise Monado brings in a second libvulkan.so.1 and the process crashes.
Gates: flock /tmp/prim-gpu.lock, no client on the real Monado socket, >= 8 GiB VRAM free, Xid count unchanged.
"""
import argparse, fcntl, importlib.machinery, importlib.util, json, os, shlex, shutil, subprocess, sys
from pathlib import Path
import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def xids():
    r = subprocess.run(["journalctl", "-k", "-b", "--no-pager"], capture_output=True, text=True)
    return sum(1 for ln in r.stdout.splitlines() if "Xid" in ln)


def prim_try():
    """tools/prim-try as a module, for its engine Vulkan-loader lookup (one copy of that logic)."""
    path = Path(__file__).resolve().parent / "prim-try"
    loader = importlib.machinery.SourceFileLoader("prim_try", str(path))
    mod = importlib.util.module_from_spec(importlib.util.spec_from_loader("prim_try", loader))
    loader.exec_module(mod)
    return mod


def engine_launcher(engine: Path, out: Path) -> tuple[Path, str]:
    """A wrapper that starts the engine with its own Vulkan loader preloaded (as prim-try --xr does), so the
    OpenXR runtime cannot load a second libvulkan.so.1 into the process. The engine itself when it opens none."""
    pt = prim_try()
    vk = pt.engine_vulkan_loader(engine)
    ld = pt.elf_interp(engine) if vk else None
    if not vk or ld is None or not ld.exists():
        return engine, "no Vulkan loader preload (the engine names none)"
    w = out / "godot-xr"
    w.write_text(f"#!/bin/sh\nexec {shlex.quote(str(ld))} --preload {shlex.quote(str(vk))} "
                 f"--argv0 {shlex.quote(str(engine))} {shlex.quote(str(engine))} \"$@\"\n")
    w.chmod(0o755)
    return w, f"engine Vulkan loader preloaded: {vk}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fault", choices=["handview-off"])
    ap.add_argument("--bundle", default=str(ROOT))
    ap.add_argument("--out", default=None)
    ap.add_argument("--monado", default=os.environ.get("MONADO", str(Path.home() / "code/godot-xrprobe/.local/monado")))
    ap.add_argument("--xrprobe", default=os.environ.get("XRPROBE", str(Path.home() / "code/xrprobe")))
    ap.add_argument("--gd", help="use this hand_xr_test.gd in the scratch copy instead of the bundle's (debugging)")
    ap.add_argument("--app-env", action="append", default=[], help="KEY=VALUE for the app")
    ap.add_argument("--ext", default="hand_tracking,hand_tracking_controller_data_source", help="openxr/extensions/* keys to turn on")
    a = ap.parse_args()
    out = Path(a.out or f"/tmp/hand-xr-{a.fault or 'green'}-{os.getpid()}")
    out.mkdir(parents=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    lock = open("/tmp/prim-gpu.lock", "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    sock = f"/run/user/{os.getuid()}/monado_comp_ipc"
    ss = subprocess.run(["ss", "-xH", "state", "connected"], capture_output=True, text=True).stdout
    if any(sock in ln for ln in ss.splitlines()):
        sys.exit("refusing: a client is on the real Monado socket")
    u, t = (int(x) for x in subprocess.run(["nvidia-smi", "--query-gpu=memory.used,memory.total", "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout.split(","))
    if t - u < 8192:
        sys.exit("refusing: under 8 GiB VRAM free")
    base = xids()
    bundle = Path(a.bundle)
    engine = Path(json.loads((bundle / "prim-try.json").read_text())["engine"]) / "bin/godot"
    godot_path, note = engine_launcher(engine.resolve(), out)
    godot = str(godot_path)
    print(f"hand-xr: {note}", flush=True)
    client = out / "client"
    shutil.copytree(bundle / "client", client, symlinks=True)
    if a.gd:
        shutil.copy(a.gd, client / "avatar/hand_xr_test.gd")
    (client / "override.cfg").write_text("[xr]\n" + "".join(f"openxr/extensions/{k}=true\n" for k in a.ext.split(",") if k))
    xp = Path(a.xrprobe)
    env = os.environ.copy()
    monado = Path(a.monado).resolve()
    if not (monado / "bin/monado-service").exists():
        sys.exit(f"refusing: no monado-service under {monado}")
    if "5b133708" in monado.name:
        sys.exit(f"refusing: {monado} is Monado 5b133708, which segfaults this engine at XR start")
    env["MONADO"] = str(monado)
    print(f"hand-xr: Monado {monado}", flush=True)
    d = out / "app"
    envs = ["--env", f"XDG_DATA_HOME={out / 'data'}", "--env", f"PRIM_FAULT={a.fault or ''}"] + [x for kv in a.app_env for x in ("--env", kv)]
    cmd = ["uv", "run", "--project", str(xp), "xrprobe-run", "--project", str(client), "--godot", godot, "--timeout", "150",
           "--out", str(out / "xrprobe"), "--scenario", str(Path(__file__).resolve().parent / "hand_xr_scenario.py"), *envs,
           "--", "-s", "res://avatar/hand_xr_test.gd", "--", "--hand-xr-dir", str(d)]
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=300)
    (out / "xrprobe.log").write_text(p.stdout + p.stderr)
    after = xids()
    checks = []
    def check(n, ok, det=""):
        checks.append((n, bool(ok)))
        print(f"{'PASS' if ok else 'FAIL'} {n} {det}")
    check("no new Xid", after == base, f"{base}->{after}")
    rp = d / "hand-xr.json"
    if not rp.exists():
        check("app report written", False, f"rc={p.returncode}; see {out}/xrprobe.log")
        sys.exit(1)
    r = json.loads(rp.read_text())
    check("OpenXR session and boot self-check", r.get("openxr") and r.get("boot"), r.get("error", ""))
    for side in ("left", "right"):
        tr = r.get("trackers", {}).get(side, {})
        check(f"runtime reports 26 valid {side} joints", tr.get("valid") == 26, json.dumps(tr))
    lab = r.get("labels", {})
    check("labels name the joint source", all("joints:" in lab.get(s, "") for s in ("left", "right")), json.dumps(lab))
    check("right label shows the thumb on A", "A/X" in lab.get("right", "").split("grip")[0], "")
    caps = r.get("captures", {})
    for e, eye in enumerate("LR"):
        try:
            off = np.asarray(Image.open(d / caps["off"]["files"][e]).convert("RGB")).astype(int)
            on = np.asarray(Image.open(d / caps["on"]["files"][e]).convert("RGB")).astype(int)
        except Exception as ex:  # noqa: BLE001
            check(f"{eye} eye crops saved", False, str(ex))
            continue
        ch = np.abs(on - off).sum(axis=2) > 60
        frac = ch.mean()
        px = on[ch]
        white = ((px > 215).all(axis=1)).sum()
        red = ((px[:, 0] > 180) & (px[:, 1] < 120) & (px[:, 2] < 120)).sum()
        green = ((px[:, 1] > 180) & (px[:, 0] < 140) & (px[:, 2] < 140)).sum()
        blue = ((px[:, 2] > 180) & (px[:, 0] < 140)).sum()
        check(f"{eye} eye: the view changes >= 0.3% of the crop", frac >= 0.003, f"{frac:.4f}")
        check(f"{eye} eye: dots and axes colours among the changed pixels", white > 5 and red > 5 and green > 5 and blue > 5, f"w{white} r{red} g{green} b{blue}")
    bad = [n for n, ok in checks if not ok]
    print(f"test-hand-xr: {'PASS' if not bad else 'FAIL'} ({len(bad)} failed) out {out}")
    sys.exit(0 if not bad else 1)


if __name__ == "__main__":
    main()
