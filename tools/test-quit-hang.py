#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Quit-hang oracle: the real desktop client, closed the way a user closes it, N times under a private headless Wayland compositor.

  tools/test-quit-hang.py [--cycles 60] [--jobs 2] [--deadline 15] [--godot BIN] [--bundle DIR] [--mesa STORE_PATH] [--out DIR]
                          [--fault stuck-client]

Property: when the window is closed on Wayland, the engine process is gone within a couple of seconds, every time.

Each cycle starts its own headless sway (pixman compositor), one `prim session` and the windowed client (software Vulkan, no GPU),
waits until the compositor shows the client's window plus --settle seconds, then closes the window from outside (`swaymsg kill`,
the compositor's close request) and times how long the engine process takes to exit. A process still alive after --deadline seconds
is a HANG: its threads' backtraces are captured (each thread's name and kernel wait point from /proc, which is enough to tell the join-in-poll hang; plus gdb's `thread apply all bt` where gdb may attach, which the cluster pods refuse), then it is killed
by PID (its own process group). A client that exits with a non-zero status or a signal is a failure of its own kind ("crash"), not a
quick exit. Everything is private to the cycle (its own runtime dir, HOME, XDG dirs, no session bus, no sound server, no XR runtime),
every child dies with this script (PDEATHSIG) and is stopped by PID at the end of its cycle, and a final check that none of the
PIDs started is alive fails the run.

Exit status: 0 when every cycle exited by itself within the deadline, 1 on any hang or crash, 2 when cycles could not be judged
(no window, no session) or a process was left behind.

--fault stuck-client (red-before-green for this script itself): the client is replaced by a process that ignores the close and
never exits; the run must report every cycle as a hang, capture a stack, and still leave nothing behind.

Heavy (software rendering, many cycles): run it on the cluster (cc-job) or through `local-job --cpus 4 -- tools/test-quit-hang.py`.
Output: OUT/result.json, OUT/cycle-NNN/{godot,sway,session}.log and, for a hang, OUT/cycle-NNN/stacks.txt.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--cycles", type=int, default=60)
ap.add_argument("--jobs", type=int, default=2, help="cycles run at once, each in its own compositor")
ap.add_argument("--deadline", type=float, default=15.0, help="seconds after the close request by which the process must be gone")
ap.add_argument("--settle", type=float, default=5.0, help="seconds the client runs after its window appears, before the close")
ap.add_argument("--window-wait", type=float, default=120.0, help="seconds the window gets to appear")
ap.add_argument("--fault", choices=["stuck-client"])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
ap.add_argument("--mesa", default=os.environ.get("PRIM_MESA"))
a = ap.parse_args()
BUNDLE = Path(a.bundle).resolve()
OUT = fresh_out(a.out, "prim-quit-hang-")
ME = os.getpid()
die_with_parent = die_with(ME)
started: list[int] = []  # every PID this run started (for the final nothing-left check)
lock = threading.Lock()
prim = BUNDLE / "target/debug/prim"


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return str(c)
    m = BUNDLE / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


def mesa():
    c = a.mesa
    if c and (Path(c) / "share/vulkan/icd.d/lvp_icd.x86_64.json").exists():
        return c
    sys.exit("no software Vulkan (lavapipe): pass --mesa STORE_PATH or set PRIM_MESA")


class Cycle:
    def __init__(self, i):
        self.i = i
        self.out = OUT / f"cycle-{i:03d}"
        self.out.mkdir()
        self.rt = Path(tempfile.mkdtemp(prefix="quithang-"))
        self.procs: list[subprocess.Popen] = []
        self.eng = None

    def env(self):
        rt = self.rt
        for d in ("home", "cfg", "data", "state", "cache", "run"):
            (rt / d).mkdir(parents=True, exist_ok=True)
        (rt / "run").chmod(0o700)
        (rt / "asound.conf").write_text("pcm.!default { type null }\nctl.!default { type null }\n")
        # an allowlist, as in test-avatars-shots.py; LD_LIBRARY_PATH stays because a dlopen-ing engine finds Wayland, xkbcommon and the Vulkan loader there
        e = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "TZ", "SSL_CERT_FILE", "FONTCONFIG_FILE", "FONTCONFIG_PATH", "LD_LIBRARY_PATH") if k in os.environ}
        m = mesa()
        e.update(HOME=str(rt / "home"), XDG_CONFIG_HOME=str(rt / "cfg"), XDG_DATA_HOME=str(rt / "data"), XDG_STATE_HOME=str(rt / "state"),
                 XDG_CACHE_HOME=str(rt / "cache"), XDG_CONFIG_DIRS=str(rt / "cfg"), XDG_DATA_DIRS=str(rt / "data"), XDG_RUNTIME_DIR=str(rt / "run"),
                 DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/no-bus", PULSE_SERVER="unix:/nonexistent-prim-quithang", ALSA_CONFIG_PATH=str(rt / "asound.conf"),
                 VK_DRIVER_FILES=f"{m}/share/vulkan/icd.d/lvp_icd.x86_64.json", VK_LOADER_LAYERS_DISABLE="~implicit~", LIBGL_ALWAYS_SOFTWARE="1")
        return e

    def spawn(self, name, argv, env):
        lf = open(self.out / f"{name}.log", "w")
        p = subprocess.Popen([str(x) for x in argv], env=env, stdout=lf, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                             start_new_session=True, cwd=BUNDLE, preexec_fn=die_with_parent)
        p.pname = name
        self.procs.append(p)
        with lock:
            started.append(p.pid)
        return p

    def sway(self, env):
        (self.rt / "sway.cfg").write_text("output * resolution 1280x720\ndefault_border none\nfocus_follows_mouse no\n")
        s = dict(env)
        s.update(WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman", WLR_HEADLESS_OUTPUTS="1", WLR_NO_HARDWARE_CURSORS="1")
        self.spawn("sway", ["sway", "-c", self.rt / "sway.cfg"], s)
        for _ in range(150):
            socks = glob.glob(str(self.rt / "run/wayland-*[0-9]"))
            ipc = glob.glob(str(self.rt / "run/sway-ipc.*.sock"))
            if socks and ipc:
                self.swaysock = ipc[0]
                return Path(socks[0]).name
            time.sleep(0.1)
        return None

    def swaymsg(self, *args, timeout=10):
        e = dict(os.environ, XDG_RUNTIME_DIR=str(self.rt / "run"), SWAYSOCK=self.swaysock)
        return subprocess.run(["swaymsg", *args], env=e, capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)

    def has_window(self, pid):
        try:
            r = self.swaymsg("-t", "get_tree")
            tree = json.loads(r.stdout)
        except Exception:
            return False
        stack = [tree]
        while stack:
            n = stack.pop()
            if n.get("pid") == pid and n.get("type") in ("con", "floating_con") and not n.get("nodes"):
                return True
            stack += n.get("nodes", []) + n.get("floating_nodes", [])
        return False

    def stacks(self, pid):
        """All threads' backtraces with gdb when it is there; always each thread's name and kernel wait point."""
        lines = []
        for t in sorted(Path(f"/proc/{pid}/task").iterdir()):
            def rd(n):
                try:
                    return (t / n).read_text().strip()
                except Exception:
                    return "?"
            lines.append(f"{t.name} {rd('comm')} wchan={rd('wchan')} syscall={rd('syscall')[:40]}")
        txt = "== threads (/proc)\n" + "\n".join(lines) + "\n"
        gdb = shutil.which("gdb")
        if gdb:
            try:
                r = subprocess.run([gdb, "-batch", "-ex", "set pagination off", "-ex", "set debuginfod enabled off", "-ex", "thread apply all bt 25", "-p", str(pid)],
                                   capture_output=True, text=True, timeout=120, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)
                txt += "== gdb\n" + r.stdout + r.stderr
            except Exception as e:
                txt += f"== gdb failed: {e}\n"
        else:
            txt += "== no gdb on PATH\n"
        (self.out / "stacks.txt").write_text(txt)
        return txt

    def run(self):
        """Returns a dict: verdict ok | hang | crash | unjudged, plus seconds to exit and notes."""
        try:
            env = self.env()
            wl = self.sway(env)
            if not wl:
                return dict(verdict="unjudged", note="no compositor socket")
            penv = dict(env, PRIM_SOCKET=str(self.rt / "room.sock"), PRIM_BIN=str(prim), PRIM_NAME="quithang")
            if a.fault == "stuck-client":
                # ignores SIGTERM and the close: a process that never leaves, mapped as a window by nobody; the harness must still judge it a hang
                g = self.spawn("godot", [sys.executable, "-c", "import signal,time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\nwhile True: time.sleep(1)"], penv)
                self.eng = g.pid
                time.sleep(1)
                close_t = time.time()
            else:
                self.spawn("session", [prim, "session", "--socket", penv["PRIM_SOCKET"], "--no-voice"], penv)
                for _ in range(150):
                    if (self.rt / "session.sock").exists():
                        break
                    time.sleep(0.1)
                else:
                    return dict(verdict="unjudged", note="no session daemon")
                genv = dict(penv, WAYLAND_DISPLAY=wl)
                g = self.spawn("godot", [godot_bin(), "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off",
                                         "--max-fps", "30", "--resolution", "1280x720", "--", "--desktop", "--name", "quithang", "--no-publish"], genv)
                self.eng = g.pid
                end = time.time() + a.window_wait
                while time.time() < end and g.poll() is None:
                    if self.has_window(g.pid):
                        break
                    time.sleep(0.5)
                if g.poll() is not None:
                    return dict(verdict="unjudged", note=f"the client was gone before the window was closed (rc={g.returncode})")
                if not self.has_window(g.pid):
                    return dict(verdict="unjudged", note=f"no window within {a.window_wait:.0f} s")
                time.sleep(a.settle)
                if g.poll() is not None:
                    return dict(verdict="unjudged", note=f"the client exited by itself before the close (rc={g.returncode})")
                self.swaymsg("[pid=%d] kill" % self.eng)
                close_t = time.time()
            try:
                rc = g.wait(a.deadline)
            except subprocess.TimeoutExpired:
                st = self.stacks(self.eng)
                try:
                    os.killpg(g.pid, signal.SIGKILL)
                except Exception:
                    pass
                g.wait(10)
                known = "Wayland Events" in st and ("poll" in st) and ("join" in st or "futex" in st)
                return dict(verdict="hang", seconds=a.deadline, note="main thread joining the Wayland events thread in poll" if known else "see stacks.txt", stacks=str(self.out / "stacks.txt"))
            dt = time.time() - close_t
            if rc != 0:
                return dict(verdict="crash", seconds=round(dt, 2), note=f"exit status {rc}")
            return dict(verdict="ok", seconds=round(dt, 2))
        finally:
            self.cleanup()

    def cleanup(self):
        try:
            subprocess.run([prim, "ctl", "--socket", str(self.rt / "room.sock"), "session", "quit"], capture_output=True, timeout=20, stdin=subprocess.DEVNULL,
                           preexec_fn=die_with_parent, env=dict(os.environ, XDG_RUNTIME_DIR=str(self.rt / "run")))
        except Exception:
            pass
        for p in reversed(self.procs):
            if p.poll() is None:
                try:
                    os.killpg(p.pid, signal.SIGTERM)
                except Exception:
                    pass
        for p in self.procs:
            try:
                p.wait(8)
            except Exception:
                try:
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait(5)
                except Exception:
                    pass
        shutil.rmtree(self.rt, ignore_errors=True)


def one(i):
    c = Cycle(i)
    r = c.run()
    r["cycle"] = i
    with lock:
        print(f"cycle {i:03d}: {r['verdict']}" + (f" {r['seconds']} s" if "seconds" in r else "") + (f"  ({r['note']})" if r.get("note") else ""), flush=True)
    return r


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    try:  # a zombie is gone for this purpose
        return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1][0] != "Z"
    except Exception:
        return False


def main():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    if a.fault != "stuck-client":
        godot_bin(), mesa()
        if not prim.exists():
            sys.exit(f"no {prim}: build the workspace or pass --bundle")
    if a.fault != "stuck-client" and not (BUNDLE / "client/.godot").exists():
        # import the project once, before the cycles: parallel first starts would race on client/.godot
        print("importing the client project once ...", flush=True)
        with tempfile.TemporaryDirectory(prefix="quithang-import-") as home:
            imp = subprocess.run([godot_bin(), "--headless", "--path", str(BUNDLE / "client"), "--import", "--quit"], capture_output=True, text=True,
                                 timeout=900, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent, env=dict(os.environ, HOME=home))
        (OUT / "import.log").write_text(imp.stdout + imp.stderr)
    t0 = time.time()
    with ThreadPoolExecutor(max_workers=a.jobs) as ex:
        res = list(ex.map(one, range(a.cycles)))
    n = len(res)
    cnt = {v: sum(1 for r in res if r["verdict"] == v) for v in ("ok", "hang", "crash", "unjudged")}
    secs = sorted(r["seconds"] for r in res if r["verdict"] == "ok")
    left = [p for p in started if alive(p)]
    summary = dict(cycles=n, deadline_s=a.deadline, settle_s=a.settle, jobs=a.jobs, fault=a.fault or "", godot=a.godot or os.environ.get("PRIM_GODOT", ""),
                   **cnt, exit_seconds=dict(min=secs[0] if secs else None, median=secs[len(secs) // 2] if secs else None, max=secs[-1] if secs else None),
                   left_behind=left, wall_s=round(time.time() - t0), results=res)
    (OUT / "result.json").write_text(json.dumps(summary, indent=1))
    print(f"QUIT-HANG: {cnt['hang']} hung of {n} cycles (deadline {a.deadline:g} s); ok {cnt['ok']}, crash {cnt['crash']}, unjudged {cnt['unjudged']}; "
          f"exit time of the ok ones min/median/max {summary['exit_seconds']['min']}/{summary['exit_seconds']['median']}/{summary['exit_seconds']['max']} s; "
          f"left behind {len(left)}; out={OUT}")
    if left:
        print(f"FAIL processes started by this run are still alive: {left}")
        for p in left:
            try:
                os.killpg(p, signal.SIGKILL)
            except Exception:
                pass
        return 2
    if cnt["unjudged"]:
        return 2
    return 1 if (cnt["hang"] or cnt["crash"]) else 0


sys.exit(main())
