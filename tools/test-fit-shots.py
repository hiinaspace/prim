#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Fit tools, in pixels: the real desktop client in a private headless sway with software rendering, no room.

  tools/test-fit-shots.py [--fault fit-no-flip|no-wrist-path] [--godot BIN] [--bundle DIR] [--out DIR] [--mesa STORE_PATH]

One windowed Godot client inside a private headless sway (pixman compositor, lavapipe Vulkan: no GPU is used), with one
`prim session` (our own child) so the client has its daemon. `--avatar-test fit` (client/avatar/fit_shots.gd) scripts two controllers, opens
the Fit page, switches the tools on and writes PNGs and DIR/fit.report.json. The one pixel check: a magenta ball on the
avatar's right hand must show on the right of the mirror quad's centre in what the player sees. A faulted run
(--fault fit-no-flip) must exit non-zero; so must --fault no-wrist-path, which leaves the scratch wrist-settings path out: the scenario refuses to run without it. Everything is private to the run: its own runtime dir, HOME, XDG dirs, no
session bus, no sound server, no XR runtime; the children die with this script (PDEATHSIG) and are stopped by their
process group at the end. Heavy: run it through `local-job --cpus 4 -- tools/test-fit-shots.py`.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["fit-no-flip", "no-wrist-path", "mirror-msaa-off", "mirror-no-oblique", "mirror-no-flip", "mirror-srgb-twice", "mirror-upside-down", "mirror-override-noop", "mirror-env-frozen", "mirror-symmetric-projection", "mirror-light-scale", "mirror-ui-visible", "mirror-swap-eyes", "mirror-scale-3d", "mirror-early-eyes", "mirror-stale-eye", "mirror-fallback-env", "fit-height-live"])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
ap.add_argument("--mesa", default=os.environ.get("PRIM_MESA"))
a = ap.parse_args()
BUNDLE = Path(a.bundle).resolve()
OUT = fresh_out(a.out, "prim-fit-shots-")  # fresh mkdtemp, or an empty directory of yours; this script never removes it
RT = Path(tempfile.mkdtemp(prefix="fitshots-"))  # the run's private scratch (sockets, HOME, XDG): made here, so removed here
prim = BUNDLE / "target/debug/prim"
procs = []
ME = os.getpid()


die_with_parent = die_with(ME)


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = BUNDLE / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


def mesa():
    c = a.mesa  # only what the caller names (--mesa or PRIM_MESA, e.g. from the nix shell): this never looks in a home directory
    if c and (Path(c) / "share/vulkan/icd.d/lvp_icd.x86_64.json").exists():
        return c
    sys.exit("no software Vulkan (lavapipe): pass --mesa STORE_PATH or set PRIM_MESA")


def private_env():
    """From scratch: nothing of the caller's desktop, session bus, sound server or XR runtime reaches the children."""
    h = RT / "home"
    for d in ("home", "cfg", "data", "state", "cache", "cfg/pulse"):
        (RT / d).mkdir(parents=True, exist_ok=True)
    (RT / "cfg/pulse/client.conf").write_text("autospawn = no\ndefault-server = unix:/nonexistent-prim-fit\n")
    (RT / "asound.conf").write_text("pcm.!default { type null }\nctl.!default { type null }\n")
    # Built from an allowlist, not a denylist. Kept: PATH (finds sway), locale/TZ, and the fontconfig file/path (sway's and Godot's
    # text need a font setup, which on nix is a store path, not the profile). XDG_DATA_DIRS and XDG_CONFIG_DIRS are NOT kept: they
    # name the caller's real profile (icon themes, portals, desktop entries); sway and Mesa need neither, so both point at scratch.
    # Mesa itself is found through VK_DRIVER_FILES below, not through any search path.
    e = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "TZ", "SSL_CERT_FILE", "FONTCONFIG_FILE", "FONTCONFIG_PATH", "LD_LIBRARY_PATH") if k in os.environ}
    e.update(HOME=str(h), XDG_CONFIG_HOME=str(RT / "cfg"), XDG_DATA_HOME=str(RT / "data"), XDG_STATE_HOME=str(RT / "state"), XDG_CACHE_HOME=str(RT / "cache"), XDG_CONFIG_DIRS=str(RT / "cfg"), XDG_DATA_DIRS=str(RT / "data"),
             DBUS_SESSION_BUS_ADDRESS=f"unix:path={RT}/no-bus", PULSE_CLIENTCONFIG=str(RT / "cfg/pulse/client.conf"), PULSE_SERVER="unix:/nonexistent-prim-fit",
             ALSA_CONFIG_PATH=str(RT / "asound.conf"), XDG_RUNTIME_DIR=str(RT / "run"))
    (RT / "run").mkdir(exist_ok=True)
    (RT / "run").chmod(0o700)
    m = mesa()
    e.update(VK_DRIVER_FILES=f"{m}/share/vulkan/icd.d/lvp_icd.x86_64.json", VK_LOADER_LAYERS_DISABLE="~implicit~", LIBGL_ALWAYS_SOFTWARE="1")
    return e


def spawn(name, argv, env, cwd=None):
    lf = open(OUT / f"{name}.log", "w")
    p = subprocess.Popen([str(x) for x in argv], env=env, stdout=lf, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                         start_new_session=True, cwd=cwd or BUNDLE, preexec_fn=die_with_parent)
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


def display(env):
    d = RT / "run"
    (RT / "sway.cfg").write_text("output * resolution 1280x720\ndefault_border none\nfocus_follows_mouse no\n")
    senv = dict(env)
    senv.update(WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman", WLR_HEADLESS_OUTPUTS="1", WLR_NO_HARDWARE_CURSORS="1")
    spawn("sway", ["sway", "-c", RT / "sway.cfg"], senv)
    for _ in range(100):
        socks = glob.glob(str(d / "wayland-*[0-9]"))
        if socks:
            return Path(socks[0]).name
        time.sleep(0.1)
    sys.exit("sway: no wayland socket")


def main():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))  # a timeout still runs the cleanup below
    env = private_env()
    penv = dict(env)
    penv.update(PRIM_SOCKET=str(RT / "room.sock"), PRIM_BIN=str(prim), PRIM_NAME="fitshots")
    try:
        # the session daemon is our own child (not the detached one `session ensure` would start): the exact PID is tracked and dies with us
        spawn("session", [prim, "session", "--socket", penv["PRIM_SOCKET"], "--no-voice"], penv)
        for _ in range(100):
            if (RT / "session.sock").exists():
                break
            time.sleep(0.1)
        else:
            print("FAIL the session daemon did not come up; see session.log")
            return 2
        wl = display(env)
        genv = dict(penv)
        genv["WAYLAND_DISPLAY"] = wl
        genv["XR_RUNTIME_JSON"] = "/nonexistent"
        genv["PRIM_FAULT"] = a.fault if a.fault and a.fault != "no-wrist-path" else ""
        if a.fault != "no-wrist-path":
            genv["PRIM_FIT_WRIST_PATH"] = str(RT / "fit-wrist.json")  # the scenario edits and resets offsets: only ever a scratch file
        p = spawn("godot", [godot_bin(), "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off",
                            "--max-fps", "30", "--resolution", "1280x720", "--", "--desktop", "--name", "fitshots", "--no-publish", "--avatar-test", "fit",
                            "--test-dir", OUT], genv)
        end = time.time() + 1800
        while p.poll() is None and time.time() < end:
            if (OUT / "fit.report.json").exists():  # written last: the client is only quitting
                try:
                    p.wait(30)
                except subprocess.TimeoutExpired:
                    pass
                break
            glog = OUT / "godot.log"
            if glog.exists() and "refusing to touch the real Fit settings" in glog.read_text(errors="replace"):
                p.terminate()  # the scenario refused (no scratch wrist path); the engine can linger at shutdown, so do not wait it out
                try:
                    p.wait(10)
                except subprocess.TimeoutExpired:
                    p.kill()
                print("FAIL the scenario refused to run without a scratch wrist-settings path (as it must); see godot.log")
                return 2
            if glog.exists() and "Failed to load script" in glog.read_text(errors="replace"):
                p.terminate()  # a script of the scenario does not parse: nothing will run, do not wait it out
                try:
                    p.wait(10)
                except subprocess.TimeoutExpired:
                    p.kill()
                print("FAIL a script did not parse; see godot.log")
                return 2
            time.sleep(0.5)
        if p.poll() is None:
            print("FAIL godot did not finish in 1800 s; see godot.log")
            return 2
        rep = OUT / "fit.report.json"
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
