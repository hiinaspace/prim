#!/usr/bin/env python3
"""The audio recorder must stop by itself: when its parent is gone, and at its time cap.

Uses a fake `parec` (zeros at about real time), so it needs no sound server.
  python3 tools/test-recorder-bounds.py [--recorder PATH]   # exit 0 when both bounds hold
"""
import os, signal, subprocess, sys, tempfile, time
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
rec = sys.argv[sys.argv.index("--recorder") + 1] if "--recorder" in sys.argv else str(TOOLS / "blockclock_audio.py")


def run(extra, parent=None):
    d = tempfile.mkdtemp(prefix="recbound-")
    fake = Path(d) / "parec"
    fake.write_text("#!/bin/sh\nwhile :; do head -c 19200 /dev/zero; sleep 0.1; done\n")
    fake.chmod(0o755)
    env = dict(os.environ, PATH=d + os.pathsep + os.environ["PATH"])
    args = [sys.executable, rec, "record", "x0-null", d + "/out"] + extra
    if parent:
        args += ["--parent", str(parent.pid)]
    return subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True), d


def gone(p, within):
    try:
        p.wait(timeout=within)
        return True
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the recorder and its parec, so a failing run leaves nothing behind
        return False


fails = []
holder = subprocess.Popen(["sleep", "300"])
p, d = run([], parent=holder)
time.sleep(2)
if p.poll() is not None:
    fails.append("recorder exited while its parent was alive")
holder.kill(); holder.wait()
if not gone(p, 5):
    fails.append("recorder kept running after its parent was gone")
elif not os.path.exists(d + "/out.wav"):
    fails.append("recorder did not write its file when the parent went away")

p, d = run(["--max-seconds", "2"])
if not gone(p, 8):
    fails.append("recorder ran past --max-seconds")

for f in fails:
    print("FAIL:", f)
print("ok" if not fails else "failed")
sys.exit(1 if fails else 0)
