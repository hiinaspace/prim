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

Teardown: every process the run starts, and every daemon a `prim session` starts, carries PRIM_HARNESS_TOKEN and is stopped
on exit, failure and SIGINT/SIGTERM (tools/harness_teardown.py). The Godot clients also get a parent-death signal, with a
re-check of the parent after the prctl, so a harness killed with SIGKILL leaves no client behind; the daemons it cannot
reach that way are reaped by the next run (`reap_stale`).
"""
import argparse, ctypes, json, os, shutil, signal, socket, subprocess, sys, time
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
OUT = Path(a.out) if a.out else Path(os.environ.get("TMPDIR", "/tmp")) / f"prim-world-switch-{os.getuid()}"
shutil.rmtree(OUT, ignore_errors=True)
OUT.mkdir(parents=True)


def die_with_parent():
    """In the child, before exec: the kernel kills it when this script dies."""
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if os.getppid() != _TEST_PID:  # the parent died between fork and the prctl: its signal will never come
        os._exit(1)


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
        worlds = OUT / f"worlds-{role}"
        worlds.mkdir()
        for wid in ("x", "y") if role == "d" else ("x", "y", "z"):
            (worlds / f"{wid}.gltf").write_bytes(fixture)
        env = os.environ.copy()
        env.update(
            XDG_DATA_HOME=str(rd / "data"), XDG_STATE_HOME=str(rd / "state"), XDG_RUNTIME_DIR=str(rd),
            PRIM_BIN=str(prim), PRIM_WORLDS_DIR=str(worlds), PRIM_AUDIO_SETTINGS=str(rd / "audio.json"),
            PRIM_DAEMON_ARGS="--relay none --bind " + (f"127.0.0.1:{port}" if role == "a" else "127.0.0.1:0"),
            ROOM_TEST_PORT=str(port),
        )
        for k in ("PRIM_SOCKET", "PRIM_EVENT_LOG", "PRIM_WORLD"):
            env.pop(k, None)
        rig.sessions.append((rd / "room.sock", env))
        cmd = [godot, "--headless", "--path", str(ROOT / "client"), "--xr-mode", "off", "--", "--desktop",
               "--world-test", role, "--test-dir", str(OUT), "--socket", str(rd / "room.sock")]
        log = open(OUT / f"{role}.log", "w")
        procs[role] = subprocess.Popen(cmd, env=rig.env(env), stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                       start_new_session=True, preexec_fn=die_with_parent)
        rig.procs.append(procs[role])
    deadline = time.time() + a.timeout
    for role, p in procs.items():
        try:
            codes[role] = p.wait(timeout=max(1, deadline - time.time()))
        except subprocess.TimeoutExpired:
            codes[role] = "timeout"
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
