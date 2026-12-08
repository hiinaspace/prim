#!/usr/bin/env python3
"""Round T1 oracle: closing the window with a tray live hides it and the call goes on.

The product is launched the way a friend's build and `prim-try` launch it: the command is
built by prim-try's own `session_open_cmd` (`prim open --client ENGINE ...`), so a session is
started, the session starts the window, and the window attaches to that session only. One
headless Godot (role `hider`) hosts a room with a private tone/null voice; the session reports a
live tray (PRIM_SESSION_TRAY_TEST, no bus needed). Godot is asked to close its window, as the X
would. Checked from outside, per --scenario:

  kill    close hides the window (session sees it hidden, Godot alive); same session and voice,
          the stream grows; `prim ctl session show` (the tray's Show) brings the same window back;
          a hidden window does not spin a core; SIGKILL of Godot leaves the session and voice up.
  quit    after one close and a Show, the tray's Quit ends everything: the window, the session,
          the room daemon, voice and the launcher; nothing is left and nothing starts again.
  direct  an engine started by hand (`godot --path client`, no session behind it) starts no
          session: it exits at once with a message, and nothing of Prim is left running.
  orphan  the launcher (`prim open --wait`) is killed hard, as a dying terminal or test would: the
          session, room, voice and window go with it; nothing is left orphaned.
  rapid   two closes in the same frame (a fast double click), before the hide is answered:
          the second must not be swallowed; everything quits.
  lost    the hidden window loses contact with a session that is still alive but not answering
          (stopped): the window exits by itself, with no dialog to wait on.
  close2  a second close while "hidden" (a compositor that ignored minimize) quits everything.

The closer role of test-session-survive.py covers close with no tray (everything quits).

Private audio and a private socket directory only. Output directory: first positional arg.
"""
import argparse, importlib.machinery, importlib.util, json, os, shutil, signal, subprocess, sys, time
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("out", nargs="?", default="/tmp/prim-window-hide")
ap.add_argument("--scenario", choices=["kill", "quit", "close2", "rapid", "lost", "direct", "orphan"], default="kill",
                help="see the module docstring")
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


def mine_sessions():
    return [p for p in mine if mine_alive(p)]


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


_TEST_PID = os.getpid()


def die_with_parent():
    """In the child, before exec: the kernel kills it when this script dies."""
    import ctypes
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if os.getppid() != _TEST_PID:  # the parent died between fork and the prctl: its signal will never come
        os._exit(1)


def close_window():
    """What a click on the window's X does: the hider role takes the file and closes its window."""
    (OUT / "close-now").write_text("1")
    wait_for(lambda: not (OUT / "close-now").exists(), 10)


def alive(pid):
    """Running (a zombie, ended but not yet reaped by its parent, is not)."""
    try:
        os.kill(pid, 0)
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, TypeError, IndexError):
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
if args.scenario == "direct":
    denv = {k: v for k, v in env.items() if k not in ("PRIM_DEV_ENSURE_SESSION", "PRIM_SESSION_CLIENT", "PRIM_SESSION_PID")}
    d = subprocess.run([godot, "--headless", "--path", str(ROOT / "client"), "--xr-mode", "off", "--", "--desktop",
                        "--socket", str(sock), "--name", "x"], env=denv, cwd=ROOT, capture_output=True, text=True,
                       stdin=subprocess.DEVNULL, timeout=60)
    (OUT / "godot.log").write_text(d.stdout + d.stderr)
    check("a hand-started engine with no session ends with a message", d.returncode != 0 and "prim open" in (d.stdout + d.stderr), d.returncode)
    time.sleep(2)
    learn_supervisors()
    check("and it started no session", "_error" in jctl("session", "status") and not mine_sessions(), None)
    for p in mine_sessions():  # only if the check above failed
        os.kill(p, signal.SIGKILL)
    sys.exit(0 if all(c[1] for c in checks) else 1)

# The engine, headless, behind a wrapper so the launch command is exactly prim-try's.
wrapper = OUT / "godot-headless"
wrapper.write_text(f'#!/bin/sh\nexec "{godot}" --headless "$@"\n')
wrapper.chmod(0o755)
env["PRIM_GODOT"] = str(wrapper)
_l = importlib.machinery.SourceFileLoader("prim_try", str(ROOT / "tools/prim-try"))
_spec = importlib.util.spec_from_loader("prim_try", _l)
prim_try = importlib.util.module_from_spec(_spec)
_l.exec_module(prim_try)
rest = ["--role", "hider", "--test-dir", str(OUT), "--socket", str(sock), "--name", "x"]
cmd = prim_try.session_open_cmd(ROOT, env, rest)
assert cmd, "prim open is missing"
g = None  # the launcher (`prim open --wait`); the window is the session's child
godot_pid = None


def window_pid():
    return (jctl("session", "status").get("window") or {}).get("client_pid")


try:
    # Tied to this script: if the script is killed the launcher dies, and its tied session with it.
    g = subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=open(OUT / "godot.log", "w"), stderr=subprocess.STDOUT,
                         stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=die_with_parent)
    remember(g.pid)
    up = wait_for(lambda: drop("hider.json"), 120)
    check("room up, voice running, session reports a live tray", up and up["tray_live"], up)
    if not up:
        raise SystemExit
    before = jctl("session", "status")
    godot_pid = (before.get("window") or {}).get("client_pid")
    remember(godot_pid)
    learn_supervisors()
    everything = [p for p in (godot_pid, before.get("pid"), (before.get("voice") or {}).get("pid"), before.get("room_pid")) if p]
    check("the window is the session's child (started by `prim open`, not by hand)", bool(godot_pid) and alive(godot_pid), {"pids": everything})
    b = {"pid": before.get("pid"), "voice": {k: (before.get("voice") or {}).get(k) for k in ("pid", "starts", "running")}}
    st0 = jctl("status", "--json")
    sent0 = (st0.get("rt") or {}).get("sent") or 0

    hid = wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
    check("closing the window hid it (session sees it hidden, Godot still running)", hid is not None and alive(godot_pid),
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
          and back is not None and alive(godot_pid), shown)

    # The window here was started directly and the session ensured by it (the way an older
    # prim-try starts it): everything below must work for it as for a session-owned window.
    def cpu_s(pid):
        f = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

    close_window()
    wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
    time.sleep(1.5)
    c0 = cpu_s(godot_pid)
    time.sleep(4)
    busy = (cpu_s(godot_pid) - c0) / 4
    check("a hidden window does not spin a core (under 50% of one)", busy < 0.5, {"cpu_fraction": round(busy, 2)})
    jctl("session", "show")
    wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("visible") else None)(jctl("session", "status")), 10)

    if args.scenario == "close2":
        # Hidden, but the window is still on screen (a compositor that ignores minimize): the
        # user's next close must be a way out, not a no-op.
        close_window()
        wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
        close_window()  # the role closes its window once more
        gone = wait_for(lambda: not alive(godot_pid), 12)
        check("a second close while hidden quits the window", bool(gone), godot_pid)
        time.sleep(6)
        left = [p for p in everything if alive(p)]
        check("and nothing of Prim is left running (window, session, room, voice)", not left and "_error" in jctl("session", "status"), left)
        raise SystemExit

    if args.scenario == "rapid":
        (OUT / "close-twice").write_text("1")  # both closes in one frame: no waiting for the hide
        gone = wait_for(lambda: not alive(godot_pid), 15)
        check("two rapid closes quit the window (the second is not swallowed by the pending hide)", bool(gone), godot_pid)
        time.sleep(6)
        left = [p for p in everything if alive(p)]
        check("and nothing of Prim is left running", not left and "_error" in jctl("session", "status"), left)
        raise SystemExit

    if args.scenario == "lost":
        close_window()
        wait_for(lambda: (lambda s: s if (s.get("window") or {}).get("client_alive") and not s["window"]["visible"] else None)(jctl("session", "status")), 10)
        sp = before.get("pid")
        if mine_alive(sp):
            os.kill(sp, signal.SIGSTOP)  # alive, not answering
        try:
            gone = wait_for(lambda: not alive(godot_pid), 60)
        finally:
            if mine_alive(sp):
                os.kill(sp, signal.SIGCONT)
        check("a hidden window that loses contact with a living session exits by itself", bool(gone), godot_pid)
        raise SystemExit

    if args.scenario == "orphan":
        if mine_alive(g.pid):
            os.kill(g.pid, signal.SIGKILL)  # the launcher only (not its group): the tie must do the rest
        g.wait()
        gone = wait_for(lambda: not any(alive(p) for p in everything), 15)
        left = [p for p in everything if alive(p)]
        check("killing the launcher takes the session, room, voice and window with it", bool(gone) and not left, left)
        raise SystemExit

    if args.scenario == "quit":
        # What the tray's Quit does to a window the session did not start: it ends, and nothing
        # brings a session back.
        jctl("session", "quit")
        gone = wait_for(lambda: not alive(godot_pid), 12)
        check("tray Quit ends the window", bool(gone), godot_pid)
        ended = wait_for(lambda: g.poll() is not None, 12)
        check("the launcher (`prim open --wait`) returns", ended is not None, g.poll())
        time.sleep(6)
        left = [p for p in everything if alive(p)]
        after = jctl("session", "status")
        check("nothing of Prim is left, and nothing started again", not left and "_error" in after, {"left": left, "status": after.get("pid")})
        raise SystemExit

    # Godot killed hard: the session and the voice go on.
    if mine_alive(godot_pid):
        os.kill(godot_pid, signal.SIGKILL)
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
