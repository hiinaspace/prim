#!/usr/bin/env python3
"""World switching as room state, with real clients: four headless Godot clients, each with its own real `prim room` daemon
(loopback, no relay, no display, no audio). Roles are client/net/world_test.gd:

  a  hosts; picks x, then z, then picks y at the same time as b; checks that everyone converged and that c landed right
  b  joins; follows; picks x at the same time as a
  d  joins with a catalog that has no z: must stay in x and say "this room is in world z, which you don't have"
  c  joins late: must land in the room's current world

  tools/test-world-switch.py [--godot PATH] [--out DIR] [--timeout S]

Run it from a tree that has target/debug/prim and client/bin/linux/libprim_native.so (a checkout built with cargo, or an
unpacked prim-try bundle). The worlds are three copies of client/world/tests/fixture.gltf written under the output dir.

Debug builds only: the sessions carry PRIM_SESSION_TEST_DIE_WITH=<runner pid>:<start token>, so they end with the runner even
when it is SIGKILLed (the binary must be a debug-assertions build: target/debug/prim).

Teardown: every process the run starts, and every daemon a `prim session` starts, carries PRIM_HARNESS_TOKEN and is stopped
on exit, failure and SIGINT/SIGTERM (tools/harness_teardown.py). The Godot clients also get a parent-death signal, with a
re-check of the parent after the prctl, so a harness killed with SIGKILL leaves no client behind; the daemons it cannot
reach that way are reaped by the next run (`reap_stale`).
"""
import argparse, ctypes, json, os, shutil, signal, socket, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness_teardown as ht

ROOT = Path(__file__).resolve().parents[1]
_TEST_PID = os.getpid()
ap = argparse.ArgumentParser()
ap.add_argument("--godot")
ap.add_argument("--out", default=None)
ap.add_argument("--timeout", type=int, default=240)
a = ap.parse_args()
if a.out:
    OUT = Path(a.out)
    if OUT.exists() and (not OUT.is_dir() or any(OUT.iterdir())):
        sys.exit(f"--out {OUT} exists and is not an empty directory; this script only writes into directories it creates or that are empty")
    OUT.mkdir(parents=True, exist_ok=True)
else:
    OUT = Path(tempfile.mkdtemp(prefix="prim-world-switch-"))  # 0700, ours


def start_token(pid):
    """The process's start time (field 22 of /proc/<pid>/stat): prim_sys::proc::start_token, so a reused pid is told apart."""
    stat = Path(f"/proc/{pid}/stat").read_text()
    return stat.rsplit(")", 1)[1].split()[19]


def die_with_parent():
    """In the child, before exec: the kernel kills it when this script dies."""
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if os.getppid() != _TEST_PID:  # the parent died between fork and the prctl: its signal will never come
        os._exit(1)


def kill_daemon(rd):
    """SIGKILL the `prim room ...` daemon whose runtime dir is `rd` (the harness's own, found by environment)."""
    for d in Path("/proc").iterdir():
        if not d.name.isdigit():
            continue
        try:
            argv = (d / "cmdline").read_bytes().split(b"\0")
            env = (d / "environ").read_bytes().split(b"\0")
        except OSError:
            continue
        if len(argv) > 2 and argv[0].endswith(b"/prim") and argv[1] == b"room" and f"XDG_RUNTIME_DIR={rd}".encode() in env:
            os.kill(int(d.name), signal.SIGKILL)


godot = a.godot or os.environ.get("PRIM_GODOT")
for c in (godot, ROOT / ".local/godot/bin/godot", shutil.which("godot")):
    if c and Path(c).exists():
        godot = str(c)
        break
else:
    sys.exit("no Godot binary: pass --godot or set PRIM_GODOT")
prim = ROOT / "target/debug/prim"
if not prim.exists() or not (ROOT / "client/bin/linux/libprim_native.so").exists():
    sys.exit("needs target/debug/prim and client/bin/linux/libprim_native.so in this tree")

s = socket.socket()
s.bind(("127.0.0.1", 0))
port = s.getsockname()[1]
s.close()

fixture = (ROOT / "client/world/tests/fixture.gltf").read_bytes()
rig = ht.Rig("wsw", out_dir=OUT)
roles = ["a", "b", "d", "c"]
procs = {}
codes = {}
bad = 0
try:
    for role in roles:
        rd = rig.rt / role  # short paths: unix sockets have a length limit
        (rd / "data").mkdir(parents=True)
        (rd / "state").mkdir()
        (rd / "home").mkdir()
        worlds = OUT / f"worlds-{role}"
        worlds.mkdir()
        for wid in ("x", "y") if role == "d" else ("x", "y", "z"):
            (worlds / f"{wid}.gltf").write_bytes(fixture)
        env = os.environ.copy()
        env.update(
            HOME=str(rd / "home"), XDG_CONFIG_HOME=str(rd / "cfg"), XDG_CACHE_HOME=str(rd / "cache"),
            DBUS_SESSION_BUS_ADDRESS=f"unix:path={rd}/no-bus",
            XDG_DATA_HOME=str(rd / "data"), XDG_STATE_HOME=str(rd / "state"), XDG_RUNTIME_DIR=str(rd),
            PRIM_BIN=str(prim), PRIM_WORLDS_DIR=str(worlds), PRIM_AUDIO_SETTINGS=str(rd / "audio.json"),
            PRIM_DAEMON_ARGS="--relay none --bind " + (f"127.0.0.1:{port}" if role == "a" else "127.0.0.1:0"),
            ROOM_TEST_PORT=str(port),
            # The `prim session` a client starts detaches from it. In a debug build it ends when this runner does, however the
            # runner ends (SIGKILL included), and takes its room daemon and voice with it. A release build ignores the hook.
            PRIM_SESSION_TEST_DIE_WITH=f"{_TEST_PID}:{start_token(_TEST_PID)}",
        )
        for k in ("PRIM_SOCKET", "PRIM_EVENT_LOG", "PRIM_WORLD", "PULSE_SERVER", "PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR",
                  "PULSE_RUNTIME_PATH", "ALSA_CONFIG_PATH", "ALSA_PLUGIN_DIR"):
            env.pop(k, None)
        rig.sessions.append((rd / "room.sock", env))
        cmd = [godot, "--headless", "--path", str(ROOT / "client"), "--xr-mode", "off", "--", "--desktop", "--ensure-session",
               "--world-test", role, "--test-dir", str(OUT), "--socket", str(rd / "room.sock")]
        log = open(OUT / f"{role}.log", "w")
        procs[role] = subprocess.Popen(cmd, env=rig.env(env), stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                       start_new_session=True, preexec_fn=die_with_parent)
        rig.procs.append(procs[role])
    deadline = time.time() + a.timeout
    killed = False
    while time.time() < deadline and any(p.poll() is None for p in procs.values()):
        # Role b asks for its room daemon to be killed (a reconnect: it resumes the room afterwards).
        if not killed and (OUT / "kill-b.json").exists():
            killed = True
            kill_daemon(rig.rt / "b")
            (OUT / "killed-b.json").write_text("{}")
        time.sleep(0.2)
    for role, p in procs.items():
        codes[role] = p.poll() if p.poll() is not None else "timeout"
finally:
    rig.teardown(prim=prim)

for role in roles:
    rp = OUT / f"{role}.report.json"
    if not rp.exists():
        print(f"{role}: NO REPORT (exit {codes.get(role)}); see {OUT}/{role}.log")
        bad += 1
        continue
    r = json.loads(rp.read_text())
    for c in r["checks"]:
        print(f"  {'PASS' if c['pass'] else 'FAIL'} [{role}] {c['name']}")
    bad += r["failures"]
print(f"logs and reports: {OUT}")
if bad:
    print(f"WORLD_SWITCH_FAILED ({bad} problems)")
    sys.exit(1)
print("WORLD_SWITCH_PASSED")
