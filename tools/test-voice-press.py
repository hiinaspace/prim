#!/usr/bin/env python3
"""Wiring fix 3 oracle (Godot half): the menu's last Mute/Unmute press is what voice does.

One headless Godot client (role `presses`, client/net/voice_press_test.gd) hosts a room;
its `prim session` runs the voice client with a tone source into a null sink
(PRIM_SESSION_VOICE_TEST). The role presses the menu's Microphone switch in the orderings
that broke before (two presses before a reply, presses while voice reconnects, many
alternating presses) and checks voice's own report and the encoded frames on the wire.

Run from a checkout with target/debug/{prim,libprim_native.so} built, or from a prim-try
bundle on a test machine:

    prim-try REF --mirror --tool test-voice-press.py -- [OUT]

Tests use private tone/null audio only; nothing touches real microphones or speakers.
"""
import json, os, shutil, signal, socket, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/prim-voice-press")
shutil.rmtree(OUT, ignore_errors=True)
(OUT / "a/run").mkdir(parents=True)
prim = ROOT / "target/debug/prim"
godot = os.environ.get("PRIM_GODOT")
for c in (godot, ROOT / ".local/godot/bin/godot", shutil.which("godot")):
    if c and Path(c).exists():
        godot = str(c)
        break
lib = ROOT / "target/debug/libprim_native.so"
dst = ROOT / "client/bin/linux/libprim_native.so"
if not lib.exists() or not prim.exists() or not godot:
    sys.exit("need target/debug/prim, target/debug/libprim_native.so and a godot engine (PRIM_GODOT)")
dst.parent.mkdir(parents=True, exist_ok=True)
if not (dst.exists() and dst.resolve() == lib.resolve()):
    if dst.is_symlink() or dst.exists():
        dst.unlink()
    dst.symlink_to(lib)
if not (ROOT / "client/.godot/extension_list.cfg").exists():
    subprocess.run([godot, "--headless", "--path", str(ROOT / "client"), "--import"], capture_output=True, timeout=300)


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


def pid_alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except (OSError, TypeError):
        return False


sock = OUT / "a/room.sock"
env = os.environ | {
    "XDG_DATA_HOME": str(OUT / "godot-data"),
    "XDG_STATE_HOME": str(OUT / "a/state"),
    "XDG_RUNTIME_DIR": str(OUT / "a/run"),
    "PRIM_SOCKET": str(sock),
    "PRIM_BIN": str(prim),
    "PRIM_SESSION_VOICE_TEST": "1",
    "PRIM_DAEMON_ARGS": f"--relay none --bind 127.0.0.1:{free_port()} --state-dir {OUT}/a/room-state",
}
cmd = [godot, "--headless", "--path", str(ROOT / "client"), "--xr-mode", "off", "--", "--desktop", "--role", "presses",
       "--test-dir", str(OUT), "--socket", str(sock), "--name", "Presser"]
print(f"socket {sock}")
g = subprocess.Popen(cmd, env=env, stdout=open(OUT / "godot.log", "w"), stderr=subprocess.STDOUT,
                     stdin=subprocess.DEVNULL, start_new_session=True)
voice_pids = set()
try:
    end = time.time() + 300
    while g.poll() is None and time.time() < end:
        r = subprocess.run([str(prim), "ctl", "--socket", str(sock), "session", "status"], capture_output=True, text=True, timeout=10)
        try:
            p = (json.loads(r.stdout).get("voice") or {}).get("pid")
            if p:
                voice_pids.add(p)
        except ValueError:
            pass
        time.sleep(1.0)
    timed_out = g.poll() is None
finally:
    subprocess.run([str(prim), "ctl", "--socket", str(sock), "session", "quit"], capture_output=True, timeout=30)
    if g.poll() is None:
        os.killpg(g.pid, signal.SIGTERM)
        try:
            g.wait(5)
        except subprocess.TimeoutExpired:
            os.killpg(g.pid, signal.SIGKILL)
    time.sleep(1.0)
    for p in voice_pids:  # only voice processes this run's session started
        if pid_alive(p):
            os.kill(p, signal.SIGCONT)
            os.kill(p, signal.SIGTERM)

report = OUT / "presses.report.json"
rep = json.loads(report.read_text()) if report.exists() else {}
for c in rep.get("checks", []):
    print(f"  {'PASS' if c['pass'] else 'FAIL'} {c['name']}  {json.dumps(c.get('detail'))}")
bad = [c for c in rep.get("checks", []) if not c["pass"]]
print(f"logs: {OUT}")
if timed_out:
    print("VOICE_PRESS_FAILED (timed out)")
    sys.exit(1)
print("VOICE_PRESS_PASSED" if rep.get("checks") and not bad else f"VOICE_PRESS_FAILED ({len(bad)} failing)")
sys.exit(0 if rep.get("checks") and not bad else 1)
