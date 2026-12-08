#!/usr/bin/env python3
"""Round T1 oracle: closing the window with a tray live hides it and the call goes on.

One headless Godot (role `hider`) hosts a room with a private tone/null voice. The session
reports a live tray (PRIM_SESSION_TRAY_TEST, no bus needed). Godot is then asked to close its
window, as the X would. Checked from outside:

  1. the window hid itself (the session's window.visible turns false; Godot is still alive)
  2. the session and the voice process are the same, voice was not restarted, the stream grows
  3. `prim ctl session show` (what the tray's Show sends) brings it back, no new Godot
  4. the same two things for the close with no tray: the `closer` role of
     test-session-survive.py covers it (everything quits).
  5. SIGKILL of Godot leaves the session and voice running.

Red evidence: run it with client/net/room_session.gd from before the round (a close with a tray
quits Godot); step 1 must fail.

Private audio and a private socket directory only. Output directory: first positional arg.
"""
import argparse, json, os, shutil, signal, subprocess, sys, time
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("out", nargs="?", default="/tmp/prim-window-hide")
ap.add_argument("--scenario", choices=["kill", "quit", "close2"], default="kill",
                help="kill: hide/Show, CPU while hidden, SIGKILL of Godot; quit: the tray's Quit ends a window the session did not start")
args = ap.parse_args()

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(args.out)
shutil.rmtree(OUT, ignore_errors=True)
for d in ("a", "godot"):
    (OUT / d).mkdir(parents=True)
prim = ROOT / "target/debug/prim"
godot = os.environ.get("PRIM_GODOT")
for c in (godot, ROOT / ".local/godot/bin/godot", shutil.which("godot")):
    if c and Path(c).exists():
        godot = str(c)
        break
lib = ROOT / "target/debug/libprim_native.so"
dst = ROOT / "client/bin/linux/libprim_native.so"
if not lib.exists() or not godot or not prim.exists():
    sys.exit("need target/debug/prim, target/debug/libprim_native.so and a godot engine (PRIM_GODOT)")
dst.parent.mkdir(parents=True, exist_ok=True)
if dst.is_symlink() or dst.exists():
    dst.unlink()
dst.symlink_to(lib)
if not (ROOT / "client/.godot/extension_list.cfg").exists():
    subprocess.run([godot, "--headless", "--path", str(ROOT / "client"), "--import"], capture_output=True, timeout=300)

sock = OUT / "a/room.sock"
checks, mine = [], {}  # mine: pid -> start time (never signal a pid whose start time changed)


def check(name, ok, detail=None):
    checks.append((name, bool(ok)))
    print(f"  {'PASS' if ok else 'FAIL'} {name}  {json.dumps(detail) if detail is not None else ''}")


def jctl(*a):
    try:
        r = subprocess.run([str(prim), "ctl", "--socket", str(sock), *a], capture_output=True, text=True, timeout=15)
    except subprocess.TimeoutExpired:
        return {"_error": "timed out"}
    try:
        d = json.loads(r.stdout)
        if isinstance(d, dict) and "room_socket" in d:
            remember(d.get("pid"))  # the detached supervisor
        return d
    except ValueError:
        return {"_error": r.stderr or r.stdout}


def starttime(pid):
    """Kernel start time of a process (clock ticks since boot): with the pid, its identity."""
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return None


def remember(pid):
    """Record a process this run started or found holding its own session lock."""
    if isinstance(pid, int) and pid not in mine and starttime(pid):
        mine[pid] = starttime(pid)


def mine_alive(pid):
    """Still the same process we recorded (a reused pid is not ours; never signal it)."""
    return starttime(pid) is not None and starttime(pid) == mine.get(pid)


def learn_supervisors():
    """The detached supervisors, found without asking them: the pid holding each session lock file
    under this run's own directory (/proc/locks names the holder by pid and inode)."""
    inodes = set()
    for f in OUT.rglob("session.sock.lock"):
        try:
            inodes.add(f.stat().st_ino)
        except OSError:
            pass
    try:
        lines = Path("/proc/locks").read_text().splitlines()
    except OSError:
        return
    for ln in lines:
        w = ln.split()
        if len(w) >= 6 and int(w[5].split(":")[-1], 10) in inodes:
            remember(int(w[4]))


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except (OSError, TypeError):
        return False


def wait_for(fn, secs):
    end = time.time() + secs
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.2)
    return None


def drop(name):
    f = OUT / name
    return json.loads(f.read_text()) if f.exists() else None


# Never inherit a desktop bus (or a private-bus override): a test session must not reach a real tray.
env = {k: v for k, v in os.environ.items() if k not in ("DBUS_SESSION_BUS_ADDRESS", "PRIM_SESSION_TRAY_PRIVATE_BUS")} | {
    "XDG_DATA_HOME": str(OUT / "godot/data"), "XDG_STATE_HOME": str(OUT / "a/state"), "XDG_RUNTIME_DIR": str(OUT / "a/run"),
    "PRIM_SOCKET": str(sock), "PRIM_BIN": str(prim), "PRIM_SESSION_VOICE_TEST": "1", "PRIM_SESSION_TRAY_TEST": "1",
    "PRIM_DAEMON_ARGS": f"--relay none --bind 127.0.0.1:0 --state-dir {OUT}/a/room-state",
}
(OUT / "a/run").mkdir(parents=True, exist_ok=True)
(OUT / "a/run").chmod(0o700)
g = None
try:
    g = subprocess.Popen([str(godot), "--headless", "--path", str(ROOT / "client"), "--xr-mode", "off", "--", "--desktop",
                          "--role", "hider", "--test-dir", str(OUT), "--socket", str(sock), "--name", "x"],
                         env=env, stdout=open(OUT / "godot.log", "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                         start_new_session=True)
    remember(g.pid)
    up = wait_for(lambda: drop("hider.json"), 120)
    check("room up, voice running, session reports a live tray", up and up["tray_live"], up)
    if not up:
        raise SystemExit
    before = jctl("session", "status")
    b = {"pid": before.get("pid"), "voice": {k: (before.get("voice") or {}).get(k) for k in ("pid", "starts", "running")}}
    st0 = jctl("status", "--json")
    sent0 = (st0.get("rt") or {}).get("sent") or 0

    hid = wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
    check("closing the window hid it (session sees it hidden, Godot still running)", hid is not None and g.poll() is None,
          (hid or {}).get("window"))
    time.sleep(3)
    mid = jctl("session", "status")
    check("still hidden after 3 s, same session, voice not restarted",
          mid.get("pid") == b["pid"] and (mid.get("voice") or {}).get("pid") == b["voice"]["pid"]
          and (mid.get("voice") or {}).get("starts") == b["voice"]["starts"] and (mid.get("voice") or {}).get("running")
          and not (mid.get("window") or {}).get("visible", True), mid.get("window"))
    sent1 = (jctl("status", "--json").get("rt") or {}).get("sent") or 0
    check("the audio stream kept flowing while hidden (rt.sent grew)", sent1 > sent0, {"before": sent0, "after": sent1})

    jctl("session", "show")  # what the tray's Show sends
    shown = wait_for(lambda: drop("shown.json"), 10)
    back = wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("visible") else None)(jctl("session", "status")), 10)
    check("Show brings the same window back, no new Godot", shown is not None and not shown["hidden"] 
          and back is not None and g.poll() is None, shown)

    # The window here was started directly and the session ensured by it (the way an older
    # prim-try starts it): everything below must work for it as for a session-owned window.
    def cpu_s(pid):
        f = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

    jctl("session", "hide")
    wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
    time.sleep(1.5)
    c0 = cpu_s(g.pid)
    time.sleep(4)
    busy = (cpu_s(g.pid) - c0) / 4
    check("a hidden window does not spin a core (under 50% of one)", busy < 0.5, {"cpu_fraction": round(busy, 2)})
    jctl("session", "show")
    wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("visible") else None)(jctl("session", "status")), 10)

    if args.scenario == "close2":
        # Hidden, but the window is still on screen (a compositor that ignores minimize): the
        # user's next close must be a way out, not a no-op.
        jctl("session", "hide")
        wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
        (OUT / "close-now").write_text("1")  # the role closes its window once more
        gone = wait_for(lambda: g.poll() is not None, 12)
        check("a second close while hidden quits the window", bool(gone), g.poll())
        time.sleep(6)
        after = jctl("session", "status")
        check("and Prim ends with it (no session left)", "_error" in after and not alive(b["pid"]), after.get("pid"))
        raise SystemExit

    if args.scenario == "quit":
        # What the tray's Quit does to a window the session did not start: it ends, and nothing
        # brings a session back.
        jctl("session", "quit")
        gone = wait_for(lambda: g.poll() is not None, 12)
        check("tray Quit ends a window the session did not start", bool(gone), g.poll())
        time.sleep(6)
        after = jctl("session", "status")
        check("no session answers afterwards (the window did not start another)", "_error" in after and not alive(b["pid"]), after.get("pid"))
        raise SystemExit

    # Godot killed hard: the session and the voice go on.
    os.killpg(g.pid, signal.SIGKILL)
    g.wait()
    time.sleep(3)
    end = jctl("session", "status")
    check("after SIGKILL of Godot: same session, same voice, still running",
          end.get("pid") == b["pid"] and alive(b["pid"]) and (end.get("voice") or {}).get("pid") == b["voice"]["pid"]
          and (end.get("voice") or {}).get("starts") == b["voice"]["starts"], {"voice": end.get("voice")})
    check("the session now sees no window", not (end.get("window") or {}).get("client_alive", True), end.get("window"))
except SystemExit:
    pass
finally:
    # By recorded pid and start time, each step guarded: a timed-out control call must not skip
    # the kills, and a pid that now belongs to someone else is never signalled.
    try:
        learn_supervisors()
    except BaseException:
        pass
    try:
        jctl("session", "quit")
    except BaseException:
        pass
    for sig in (signal.SIGTERM, signal.SIGKILL):
        for pid in list(mine):
            if mine_alive(pid):
                try:
                    os.killpg(pid, sig) if pid == getattr(g, "pid", None) else os.kill(pid, sig)
                except OSError:
                    pass
        time.sleep(1)

bad = [c for c in checks if not c[1]]
print(f"logs: {OUT}")
print("WINDOW_HIDE_PASSED" if checks and not bad else f"WINDOW_HIDE_FAILED ({len(bad)})")
sys.exit(1 if bad or not checks else 0)
