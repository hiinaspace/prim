#!/usr/bin/env python3
"""A1 oracle (Gate A check 10): kill -9 the Godot client mid-call; the call must go on.

Two room daemons on loopback, headless. Daemon A is started by a headless Godot client
(role reattach1), which hosts, names itself "Survivor" and unmutes; its session starts the
voice client with a tone source into a null sink (PRIM_SESSION_VOICE_TEST). Daemon B joins
A as the friend. Then:

  1. record A's voice process, voice incarnation (from A's rt holders), voice start count,
     member list and rt.sent
  2. kill -9 Godot
  3. assert the session, the room daemon and the voice process are the same, voice
     incarnation and start count are unchanged, both members are still in the room, and
     rt.sent keeps growing (the stream never stopped)
  4. start Godot again (role reattach2): same member id, same name, same mute state
  5. assert voice again unchanged (no restart on adoption)

Faults, each of which must turn the run red (--fault NAME):
  restart-on-attach   the relaunched client re-applies its state (a deafen toggle), which
                      restarts voice: step 5 must catch the new incarnation
  quit-on-close       the first client ends the session when it dies (simulated by
                      `prim ctl session quit` at the moment of the kill): step 3 must catch it

Tests use private tone/null audio only; nothing touches real microphones or speakers.
Pass an output directory as the first positional argument (default /tmp/prim-session-survive).
"""
import argparse, importlib.machinery, importlib.util, json, os, shutil, signal, socket, subprocess, sys, time
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("out", nargs="?", default="/tmp/prim-session-survive")
ap.add_argument("--fault", default="", choices=["", "restart-on-attach", "quit-on-close"])
args = ap.parse_args()

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(args.out)
shutil.rmtree(OUT, ignore_errors=True)
for d in ("a", "b", "godot"):
    (OUT / d).mkdir(parents=True)
prim = ROOT / "target/debug/prim"
godot = os.environ.get("PRIM_GODOT")
for c in (godot, ROOT / ".local/godot/bin/godot", Path.home() / "code/prim-gw/.local/godot/bin/godot", shutil.which("godot")):
    if c and Path(c).exists():
        godot = str(c)
        break
lib = ROOT / "target/debug/libprim_native.so"
dst = ROOT / "client/bin/linux/libprim_native.so"
if not lib.exists():
    sys.exit("build first: cargo build -p prim -p prim_native (missing " + str(lib) + ")")
dst.parent.mkdir(parents=True, exist_ok=True)
if dst.is_symlink() or dst.exists():
    dst.unlink()
dst.symlink_to(lib)
if not godot or not prim.exists():
    sys.exit("need target/debug/prim, target/debug/libprim_native.so staged in client/bin/linux, and a godot engine")


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


if not (ROOT / "client/.godot/extension_list.cfg").exists():
    subprocess.run([godot, "--headless", "--path", str(ROOT / "client"), "--import"], capture_output=True, timeout=300)

pa = free_port()
sock_a, sock_b = OUT / "a/room.sock", OUT / "b/room.sock"
mine = {}  # pid -> start time of what this run started (never kill by name or a reused pid)
checks = []


def check(name, ok, detail=None):
    checks.append((name, bool(ok), detail))
    print(f"  {'PASS' if ok else 'FAIL'} {name}  {json.dumps(detail) if detail is not None else ''}")
    return ok


def ctl(sock, *a):
    r = subprocess.run([str(prim), "ctl", "--socket", str(sock), *a], capture_output=True, text=True, timeout=30)
    return r.returncode, r.stdout, r.stderr


def jctl(sock, *a):
    try:
        rc, out, err = ctl(sock, *a)
    except subprocess.TimeoutExpired:
        return {"_error": "timed out", "_rc": -1}
    try:
        d = json.loads(out)
        if isinstance(d, dict) and "room_socket" in d:
            remember(d.get("pid"))  # the detached supervisors
        return d
    except ValueError:
        return {"_error": err or out, "_rc": rc}


def snapshot():
    sess = jctl(sock_a, "session", "status")
    st = jctl(sock_a, "status", "--json")
    rt = st.get("rt") or {}
    voice_h = [h for h in rt.get("holders", []) if h.get("role") == "voice"]
    return {
        "session_pid": sess.get("pid"),
        "voice": {k: (sess.get("voice") or {}).get(k) for k in ("running", "pid", "starts", "mic", "deaf", "state")},
        "incarnation": [(h["session"], h["incarnation"]) for h in voice_h],
        "members": sorted(m.get("key", "") for m in st.get("members", [])),
        "sent": rt.get("sent"),
        "room": sess.get("room"),
        "_err": sess.get("_error") or st.get("_error"),
    }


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


_TEST_PID = os.getpid()


def die_with_parent():
    """In a child, before exec: the kernel kills it when this script dies."""
    import ctypes
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if os.getppid() != _TEST_PID:  # the parent died between fork and the prctl: its signal will never come
        os._exit(1)


def ppid_of(pid):
    try:
        return int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
    except (OSError, IndexError, ValueError):
        return None


def kill_window(pid, session_pid):
    """SIGKILL the window the session reported, but only while it is still the very process we
    recorded for that pid (same start time) and still the session's child. Anything else (a pid
    that was reused) is never signalled."""
    if mine_alive(pid) and ppid_of(pid) == session_pid:
        os.kill(pid, signal.SIGKILL)


def pid_alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except (OSError, TypeError):
        return False


_l = importlib.machinery.SourceFileLoader("prim_try", str(ROOT / "tools/prim-try"))
prim_try = importlib.util.module_from_spec(importlib.util.spec_from_loader("prim_try", _l))
_l.exec_module(prim_try)
_launches = [0]


def jctl_status_pid():
    return jctl(sock_a, "session", "status").get("pid")


def window_pid():
    return (jctl(sock_a, "session", "status").get("window") or {}).get("client_pid")


def start_godot(role, log, extra_env=None):
    """Launch the window the way a friend's build does: `prim open --client ENGINE ...` (the command
    prim-try builds). The first launch starts the session; the window is the session's child and
    attaches to that session only. Per-launch settings go into a wrapper around the engine, because
    the window inherits the session's environment, not the launcher's. Returns the launcher."""
    # Never inherit a desktop bus (or a private-bus override): a test session must not reach a real tray.
    env = {k: v for k, v in os.environ.items() if k not in ("DBUS_SESSION_BUS_ADDRESS", "PRIM_SESSION_TRAY_PRIVATE_BUS")} | {
        "XDG_DATA_HOME": str(OUT / "godot/data"),
        "XDG_STATE_HOME": str(OUT / "a/state"),
        "XDG_RUNTIME_DIR": str(OUT / "a/run"),
        "PRIM_SOCKET": str(sock_a),
        "PRIM_BIN": str(prim),
        "PRIM_SESSION_VOICE_TEST": "1",
        "PRIM_DAEMON_ARGS": f"--relay none --bind 127.0.0.1:{pa} --state-dir {OUT}/a/room-state",
    }
    per_launch = {"ROOM_TEST_FAULT": args.fault if args.fault == "restart-on-attach" else ""} | (extra_env or {})
    _launches[0] += 1
    wrapper = OUT / f"engine-{_launches[0]}.sh"
    wrapper.write_text("#!/bin/sh\n" + "".join(f"export {k}='{v}'\n" for k, v in per_launch.items()) + f'exec "{godot}" --headless "$@"\n')
    wrapper.chmod(0o755)
    env["PRIM_GODOT"] = str(wrapper)
    rest = ["--role", role, "--test-dir", str(OUT), "--socket", str(sock_a), "--name", "Godot-default"]
    cmd = prim_try.session_open_cmd(ROOT, env, rest)
    assert cmd, "prim open is missing"
    p = subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=open(OUT / log, "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=die_with_parent)
    remember(p.pid)
    return p


def wait_file(path, secs, proc=None):
    end = time.time() + secs
    while time.time() < end:
        if path.exists():
            time.sleep(0.2)
            return json.loads(path.read_text())
        if proc is not None and proc.poll() is not None:
            return None
        time.sleep(0.1)
    return None


peer = None
g1 = g2 = None
try:
    print(f"A: {sock_a}   B: {sock_b}   fault: {args.fault or 'none'}")
    g1 = start_godot("reattach1", "godot1.log")
    info = wait_file(OUT / "reattach1.json", 120, g1)
    if not check("first client hosted, named itself and unmuted", info is not None, None if info else "see godot1.log"):
        raise SystemExit
    learn_supervisors()
    # The friend: a second daemon joins A's room.
    penv = os.environ | {"XDG_STATE_HOME": str(OUT / "b/state")}
    peer = subprocess.Popen(
        [str(prim), "room", "join", info["token"], "--socket", str(sock_b), "--rt-socket", str(OUT / "b/rt.sock"),
         "--relay", "none", "--bind", "127.0.0.1:0", "--state-dir", str(OUT / "b/room-state"),
         "--peer-addr", f"{info['key']}=127.0.0.1:{pa}"],
        env=penv, stdout=open(OUT / "peer.log", "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=die_with_parent)
    remember(peer.pid)
    end = time.time() + 60
    before = snapshot()
    while time.time() < end and not (len(before["members"]) >= 2 and before["incarnation"]):
        time.sleep(0.5)
        before = snapshot()
    check("before: two members, voice holds the lease, mic on",
          len(before["members"]) == 2 and before["incarnation"] and before["voice"]["mic"] and before["voice"]["running"], before)
    time.sleep(2.0)
    before = snapshot()

    # --- the property: kill the client mid-call -------------------------------------------
    w1 = window_pid()
    remember(w1)
    kill_window(w1, jctl_status_pid())  # the window, hard; the session that started it carries on
    wait_for_dead = time.time() + 10
    while pid_alive(w1) and time.time() < wait_for_dead:
        time.sleep(0.1)
    if args.fault == "quit-on-close":
        ctl(sock_a, "session", "quit")
    time.sleep(4.0)
    mid = snapshot()
    check("after kill -9: session is the same process", mid["session_pid"] == before["session_pid"] and pid_alive(mid["session_pid"]), {"before": before["session_pid"], "after": mid["session_pid"]})
    check("after kill -9: voice is the same process and was not restarted",
          mid["voice"]["pid"] == before["voice"]["pid"] and mid["voice"]["starts"] == before["voice"]["starts"] and pid_alive(mid["voice"]["pid"]),
          {"before": before["voice"], "after": mid["voice"]})
    check("after kill -9: same voice incarnation on the lane", mid["incarnation"] == before["incarnation"] and bool(mid["incarnation"]), {"before": before["incarnation"], "after": mid["incarnation"]})
    check("after kill -9: both members are still in the room", mid["members"] == before["members"] and len(mid["members"]) == 2, mid["members"])
    check("after kill -9: the stream kept flowing (rt.sent grew)", (mid["sent"] or 0) > (before["sent"] or 0), {"before": before["sent"], "after": mid["sent"]})

    # --- reopen -----------------------------------------------------------------------------
    g2 = start_godot("reattach2", "godot2.log", {"ROOM_TEST_EXPECT_ME": info["key"], "ROOM_TEST_EXPECT_NAME": info["name"]})
    again = wait_file(OUT / "reattach2.json", 90, g2)
    check("relaunched client reported", again is not None, None if again else "see godot2.log")
    if again:
        check("relaunch: same member id and name", again["key"] == info["key"] and again["name"] == info["name"], {"key": again["key"][:8], "name": again["name"]})
        check("relaunch: same mute state", again["voice"].get("mic") == before["voice"]["mic"] and again["voice"].get("deaf") == before["voice"]["deaf"], again["voice"])
    after = snapshot()
    check("relaunch: voice is still the same process, same start count",
          after["voice"]["pid"] == before["voice"]["pid"] and after["voice"]["starts"] == before["voice"]["starts"], {"before": before["voice"], "after": after["voice"]})
    check("relaunch: same voice incarnation", after["incarnation"] == before["incarnation"] and bool(after["incarnation"]), {"before": before["incarnation"], "after": after["incarnation"]})
    check("relaunch: both members still in the room", after["members"] == before["members"], after["members"])
    w2 = window_pid()
    if w2:
        remember(w2)
        kill_window(w2, jctl_status_pid())  # the reattached window goes; the closers below launch their own
        t_end = time.time() + 10
        while pid_alive(w2) and time.time() < t_end:
            time.sleep(0.1)
    if g2 is not None and g2.poll() is None:
        g2.terminate()
    # Window close with no tray (tray_live is false until round T1): leave + quit, so no
    # live microphone is left with nothing visible. With the override it keeps everything.
    for keep in ("1", ""):
        (OUT / "closer.json").unlink(missing_ok=True)
        gc = start_godot("closer", f"closer{keep}.log", {"PRIM_CLOSE_KEEPS_SESSION": keep})
        got = wait_file(OUT / "closer.json", 60, gc)
        time.sleep(6.0)
        s = jctl(sock_a, "session", "status")
        up = "pid" in s
        if keep:
            check("window close with PRIM_CLOSE_KEEPS_SESSION=1: session, room and voice keep running",
                  up and s.get("room") == "up" and (s.get("voice") or {}).get("running"), s.get("room"))
            gc.terminate()
        else:
            check("tray_live is false and window close leaves the room and quits everything",
                  got is not None and got["tray_live"] is False and not up, {"tray_live": got and got["tray_live"], "session_up": up})
            check("no voice process is left after a close with no tray",
                  not any(pid_alive(p) for p in [before["voice"]["pid"]]), before["voice"]["pid"])
except SystemExit:
    pass
finally:
    # End only what we started, by recorded pid and start time: the session (and through it room
    # and voice), then stragglers. A pid that now belongs to someone else is never signalled.
    try:
        learn_supervisors()
    except BaseException:
        pass
    try:
        ctl(sock_a, "session", "quit")
    except BaseException:  # a timed-out control call must not skip the kills below
        pass
    for pid in list(mine):  # the supervisors first
        if mine_alive(pid):
            try:
                os.kill(pid, signal.SIGTERM)
            except OSError:
                pass
    for p in (g1, g2, peer):
        if p is not None and p.poll() is None:
            p.terminate()
            try:
                p.wait(5)
            except subprocess.TimeoutExpired:
                p.kill()
    time.sleep(1.0)
    for pid in list(mine):
        if mine_alive(pid):
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass

bad = [c for c in checks if not c[1]]
print(f"logs: {OUT}")
if args.fault:
    print(("SESSION_SURVIVE_FAULT_CAUGHT" if bad else "SESSION_SURVIVE_FAULT_MISSED") + f" ({args.fault}: {len(bad)} failing)")
    sys.exit(0 if bad else 1)
print("SESSION_SURVIVE_PASSED" if not bad and checks else f"SESSION_SURVIVE_FAILED ({len(bad)})")
sys.exit(1 if bad or not checks else 0)
