#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Avatars page, in pixels: the real desktop client in a private headless sway with software rendering, no room.

  tools/test-avatars-shots.py [--fault avatar-off-centre] [--godot BIN] [--bundle DIR] [--out DIR] [--mesa STORE_PATH]

One windowed Godot client inside a private headless sway (pixman compositor, lavapipe Vulkan: no GPU is used), with one
`prim session` (our own child) so the client has its daemon. PRIM_AVATAR names a folder of generated fixtures
(avatar_fixtures.py). `--avatar-test avatars` (client/avatar/avatar_shots.gd) opens the Avatars page, picks an entry, wears it
and writes PNGs and DIR/avatars.report.json. The pixel check: what the turntable's own camera drew is a body that spans most
of the picture's height and sits near its middle. A faulted run (--fault avatar-off-centre) must exit non-zero; so must a client that hangs or crashes on quit even with a green report
(--fault client-hang-on-quit pretends it did). Everything is
private to the run: its own runtime dir, HOME, XDG dirs, no session bus, no sound server, no XR runtime; the children die with
this script (PDEATHSIG) and are stopped by their process group at the end. Heavy: run it through `local-job --cpus 4 -- tools/test-avatar-shots.py`.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with  # noqa: E402
import avatar_fixtures  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--library", choices=["files", "empty"], help="the Avatars and Worlds pages with nothing configured: files dropped in the default folders (scratch XDG_DATA_HOME), or none")
ap.add_argument("--deep", action="store_true", help="with --library: put the data directory under a long path, to see the folder text clip")
ap.add_argument("--fault", choices=["avatar-off-centre", "client-hang-on-quit"])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
ap.add_argument("--mesa", default=os.environ.get("PRIM_MESA"))
ap.add_argument("--loop", type=int, default=0, help="slow diagnostic mode: N start-then-quit runs, counting clients that do not exit (see below)")
ap.add_argument("--arm", choices=["none", "preview", "wear"], default="none", help="with --loop: none = plain client, preview = the Avatars page open with a preview, wear = previewed and worn")
ap.add_argument("--gdb", action="store_true", help="with --loop: run the client under gdb; a client still alive after the wait gets SIGINT and its backtraces go to gdb.log")
a = ap.parse_args()
BUNDLE = Path(a.bundle).resolve()
OUT = fresh_out(a.out, "prim-avatars-shots-")  # fresh mkdtemp, or an empty directory of yours; this script never removes it
RT = Path(tempfile.mkdtemp(prefix="avatshots-"))  # the run's private scratch (sockets, HOME, XDG): made here, so removed here
DATA = RT / ("a-rather-long-directory-name/another-fairly-long-folder-name/data" if a.deep else "data")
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
    (RT / "cfg/pulse/client.conf").write_text("autospawn = no\ndefault-server = unix:/nonexistent-prim-avatars\n")
    (RT / "asound.conf").write_text("pcm.!default { type null }\nctl.!default { type null }\n")
    # Built from an allowlist, not a denylist. Kept: PATH (finds sway), locale/TZ, and the fontconfig file/path (sway's and Godot's
    # text need a font setup, which on nix is a store path, not the profile). XDG_DATA_DIRS and XDG_CONFIG_DIRS are NOT kept: they
    # name the caller's real profile (icon themes, portals, desktop entries); sway and Mesa need neither, so both point at scratch.
    # Mesa itself is found through VK_DRIVER_FILES below, not through any search path.
    e = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "TZ", "SSL_CERT_FILE", "FONTCONFIG_FILE", "FONTCONFIG_PATH") if k in os.environ}
    e.update(HOME=str(h), XDG_CONFIG_HOME=str(RT / "cfg"), XDG_DATA_HOME=str(DATA), XDG_STATE_HOME=str(RT / "state"), XDG_CACHE_HOME=str(RT / "cache"), XDG_CONFIG_DIRS=str(RT / "cfg"), XDG_DATA_DIRS=str(RT / "data"),
             DBUS_SESSION_BUS_ADDRESS=f"unix:path={RT}/no-bus", PULSE_CLIENTCONFIG=str(RT / "cfg/pulse/client.conf"), PULSE_SERVER="unix:/nonexistent-prim-avatars",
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


QUIT_WAIT = 90  # seconds the client gets to leave after its report is out (software rendering tears down slowly)


def note_threads(pid):
    """Write each thread's name and kernel wait point of a client that will not quit to godot.threads.txt (read-only /proc).
    Returns True for the one known engine hang: the main thread parked in a join (futex) while the Wayland events thread waits in poll,
    after the renderer has already been torn down (its exit messages are in godot.log). Godot 4.7.2's display server destructor joins
    the events thread, which sometimes never wakes: seen on main without any Avatars code, with gdb backtraces."""
    main_wait, wayland_poll = "", False
    try:
        lines = []
        for t in sorted(Path(f"/proc/{pid}/task").iterdir()):
            def rd(n):
                try:
                    return (t / n).read_text().strip()
                except Exception:
                    return "?"
            comm, wchan = rd("comm"), rd("wchan")
            if t.name == str(pid):
                main_wait = wchan
            if comm == "Wayland Events" and "poll" in wchan:
                wayland_poll = True
            lines.append(f"{t.name} {comm} state={rd('stat').split(') ')[-1][:1]} wchan={wchan} syscall={rd('syscall')[:40]}")
        (OUT / "godot.threads.txt").write_text("\n".join(lines) + "\n")
    except Exception:
        return False
    try:
        log = (OUT / "godot.log").read_text(errors="replace")
    except Exception:
        log = ""
    renderer_gone = any(m in log for m in ("were never freed", "Pages in use exist at exit", "Leaked instance dependency"))
    ours_joined = "avatars: shutdown joined" in log  # printed by the picker once its worker is joined: without it a hang may be ours
    return "futex" in main_wait and wayland_poll and renderer_gone and ours_joined


def cleanup(env):
    try:
        subprocess.run([prim, "ctl", "--socket", env["PRIM_SOCKET"], "session", "quit"], capture_output=True, timeout=20, env=env,
                       stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)  # dies with this script like every other child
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
    penv.update(PRIM_SOCKET=str(RT / "room.sock"), PRIM_BIN=str(prim), PRIM_NAME="avatshots")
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
        genv["PRIM_FAULT"] = a.fault or ""
        if a.library:  # nothing configured: the default folders under the scratch XDG_DATA_HOME
            genv["PRIM_DATA_GUARD"] = f"{DATA}:{RT / 'cache'}"
            genv["LIBRARY_SHOTS_FILES"] = "1" if a.library == "files" else "0"
            if a.library == "files":
                src = BUNDLE / "client/avatar/models/alicia.vrm"
                av = DATA / "prim/avatars"
                (av / "Folder Avatar").mkdir(parents=True)
                shutil.copyfile(src, av / "Dropped Avatar.vrm")
                shutil.copyfile(src, av / "Folder Avatar/Folder Avatar.vrm")
                (DATA / "prim/worlds").mkdir(parents=True)
                shutil.copyfile(BUNDLE / "client/room/greybox.glb", DATA / "prim/worlds/my_room.glb")
        else:
            genv["PRIM_AVATAR"] = str(avatar_fixtures.make(BUNDLE, RT / "avatars"))
        p = spawn("godot", [godot_bin(), "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off",
                            "--max-fps", "30", "--resolution", "1280x720", "--", "--desktop", "--name", "avatshots", "--no-publish", "--avatar-test", "library" if a.library else "avatars",
                            "--test-dir", OUT], genv)
        end = time.time() + 600
        quit_bad = ""  # a client that hangs or crashes on the way out fails the run, whatever the report says
        while p.poll() is None and time.time() < end:
            if (OUT / "avatars.report.json").exists():  # written last: the client is only quitting
                t0 = time.time()
                try:
                    p.wait(QUIT_WAIT)
                    print(f"the client quit {time.time() - t0:.1f} s after writing its report")
                except subprocess.TimeoutExpired:
                    quit_bad = f"the client did not quit within {QUIT_WAIT} s of writing its report"
                    if note_threads(p.pid):  # what each thread waits in, for the diagnosis
                        print("WARN known engine quit hang: " + quit_bad + " (main thread joining the Wayland events thread after the renderer was torn down; also seen on main without Avatars code)")
                        quit_bad = ""
                break
            time.sleep(0.5)
        rp = OUT / "avatars.report.json"
        want_rc = (1 if json.loads(rp.read_text())["failures"] else 0) if rp.exists() else None
        if not quit_bad and p.poll() is not None and want_rc is not None and p.returncode != want_rc:
            quit_bad = f"the client exited with status {p.returncode}, not {want_rc}"
        if a.fault == "client-hang-on-quit":  # runner self-test: pretend the client hung
            quit_bad = f"the client did not quit within {QUIT_WAIT} s of writing its report"
        if p.poll() is None and not (OUT / "avatars.report.json").exists():
            print("FAIL godot did not finish in 600 s; see godot.log")
            return 2
        # a window that will not close after the report is out is stopped by cleanup()
        rep = OUT / "avatars.report.json"
        if not rep.exists():
            print(f"FAIL no report (rc={p.returncode}); see {OUT}/godot.log")
            return 2
        r = json.loads(rep.read_text())
        for c in r["checks"]:
            print(("PASS " if c["pass"] else "FAIL ") + c["name"] + ("" if c["pass"] else "  -- " + json.dumps(c["detail"])))
        print(f"{len(r['checks'])} checks, {r['failures']} failed (fault={a.fault or 'none'}); out={OUT}")
        if quit_bad:
            print("FAIL " + quit_bad + f"; see {OUT}/godot.log")
        return 1 if (r["failures"] or quit_bad) else 0
    finally:
        cleanup(penv)


def close_window():
    """Close the client's window from outside, as a user would (the compositor sends the close request)."""
    e = dict(os.environ, XDG_RUNTIME_DIR=str(RT / "run"))
    socks = glob.glob(str(RT / "run/sway-ipc.*.sock"))
    if socks:
        e["SWAYSOCK"] = socks[0]
    subprocess.run(["swaymsg", "kill"], env=e, capture_output=True, timeout=20, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)


def loop_once(i):
    """One start-then-quit run of the chosen arm. Returns ("ok", seconds to exit) or ("hung", wait) or ("fail", why)."""
    global RT, OUT
    RT = Path(tempfile.mkdtemp(prefix="avatshots-"))
    procs.clear()
    OUT = LOOP_OUT / f"{a.arm}-{i:02d}"
    OUT.mkdir()
    env = private_env()
    penv = dict(env)
    penv.update(PRIM_SOCKET=str(RT / "room.sock"), PRIM_BIN=str(prim), PRIM_NAME="avatshots")
    try:
        spawn("session", [prim, "session", "--socket", penv["PRIM_SOCKET"], "--no-voice"], penv)
        for _ in range(100):
            if (RT / "session.sock").exists():
                break
            time.sleep(0.1)
        else:
            return "fail", "no session daemon"
        genv = dict(penv)
        genv["WAYLAND_DISPLAY"] = display(env)
        genv["PRIM_AVATAR"] = str(avatar_fixtures.make(BUNDLE, RT / "avatars"))
        argv = [godot_bin(), "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off",
                "--max-fps", "30", "--resolution", "1280x720", "--", "--desktop", "--name", "avatshots", "--no-publish"]
        if a.arm != "none":
            argv += ["--avatar-test", "avatars", "--test-dir", OUT]
            genv["AVATAR_SHOTS_HOLD"] = "1"
            genv["AVATAR_SHOTS_MODE"] = "preview" if a.arm == "preview" else ""
        if a.gdb:
            argv = ["gdb", "-batch", "-ex", "set pagination off", "-ex", "set debuginfod enabled off", "-ex", "run", "-ex", "thread apply all bt 30", "-ex", "kill", "--args"] + argv
        p = spawn("godot", argv, genv)
        if a.arm == "none":
            time.sleep(35 if a.gdb else 25)
        else:
            end = time.time() + 300
            while time.time() < end and not (OUT / "avatars.report.json").exists() and p.poll() is None:
                time.sleep(0.5)
            if not (OUT / "avatars.report.json").exists():
                return "fail", "no report"
            time.sleep(2)
        if p.poll() is not None:
            return "fail", f"the client was gone before the window was closed (rc={p.returncode})"
        close_window()
        t0 = time.time()
        try:
            rc = p.wait(QUIT_WAIT)
            if rc != 0 and not a.gdb:  # a crash or signal on the way out is a failure, not a quick exit
                return "fail", f"the client exited with status {rc} (a negative one is a signal)"
            return "ok", time.time() - t0
        except subprocess.TimeoutExpired:
            known = note_threads(p.pid if not a.gdb else int(subprocess.run(["pgrep", "-P", str(p.pid)], capture_output=True, text=True).stdout.split()[0]))
            if a.gdb:  # the inferior is stopped by SIGINT: gdb then prints every thread's backtrace and kills it
                inf = subprocess.run(["pgrep", "-P", str(p.pid)], capture_output=True, text=True).stdout.split()
                for pid in inf:
                    os.kill(int(pid), signal.SIGINT)
                try:
                    p.wait(120)
                except subprocess.TimeoutExpired:
                    pass
            return ("known-hang" if known else "hung"), QUIT_WAIT
    finally:
        cleanup(penv)


def loop():
    res = []
    for i in range(a.loop):
        r = loop_once(i)
        print(f"{a.arm} run {i:02d}: {r[0]} {r[1] if isinstance(r[1], str) else '%.1f s' % r[1]}", flush=True)
        res.append(r)
    hung = sum(1 for r in res if r[0] == "hung")
    known = sum(1 for r in res if r[0] == "known-hang")
    bad = sum(1 for r in res if r[0] == "fail")
    print(f"ARM {a.arm}: {len(res)} runs, {hung + known} hung past {QUIT_WAIT} s ({known} the known engine hang), {bad} could not be judged; out={LOOP_OUT}")
    return 1 if (hung or bad) else 0


if a.loop:
    LOOP_OUT = OUT
    shutil.rmtree(RT, ignore_errors=True)
    sys.exit(loop())
sys.exit(main())
