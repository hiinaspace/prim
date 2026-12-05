#!/usr/bin/env python3
"""Desktop-loop smoke for Prim, runs on Windows (and Linux, for the same assertions).

  python scripts/windows-smoke.py --prim path\\to\\prim.exe [--engine path\\to\\prim-client.exe]

Stages (each prints PASS/FAIL/SKIP; exit 0 only when no stage FAILed):
  1. found: `prim room found` starts, prints `ready` and a local control endpoint.
  2. ctl:   `prim ctl status --json` over that endpoint reports an open room with one member.
  3. join:  a second daemon (own state dir, own endpoint) joins by invite token and both
            daemons then report two members (loopback, no relay is needed on one machine).
  4. pose:  with --engine, the desktop client runs `--pose-test` against daemon B and exits 0.
            Without --engine this stage is SKIPped (the engine build is round W2's).
  5. exit:  both daemons stop on a console break / SIGTERM, their endpoint files are gone,
            and no process this script started is still alive.

Everything runs in a private temp directory; nothing under the user's real Prim state is
read or written. Only PIDs this script started are ever signalled.
"""
import argparse
import json
import os
import signal
import subprocess
import sys
import tempfile
import threading
import time

WIN = os.name == "nt"
results = []


def stage(name, status, detail=""):
    results.append((name, status, detail))
    print(f"[{status}] {name} {detail}".rstrip(), flush=True)


class Daemon:
    def __init__(self, prim, tag, root, args):
        self.tag = tag
        self.prim = prim
        self.state = os.path.join(root, tag, "state")
        self.sock = os.path.join(root, tag, "run", "room.sock")
        os.makedirs(os.path.dirname(self.sock), exist_ok=True)
        env = dict(os.environ)
        # Keep the child out of the real per-user directories on both OSes.
        for k in ("XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR"):
            env[k] = os.path.join(root, tag, k.lower())
            os.makedirs(env[k], exist_ok=True)
        flags = subprocess.CREATE_NEW_PROCESS_GROUP if WIN else 0
        self.p = subprocess.Popen(
            [prim, "room", *args, "--state-dir", self.state, "--socket", self.sock],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env,
            creationflags=flags,
        )
        self.lines = []
        self.ready = threading.Event()
        threading.Thread(target=self._pump, daemon=True).start()

    def _pump(self):
        for line in self.p.stdout:
            self.lines.append(line.rstrip())
            if line.strip() == "ready":
                self.ready.set()

    def stop(self, timeout=15):
        if self.p.poll() is not None:
            return self.p.returncode
        try:
            if WIN:  # no SIGTERM: ask through the protocol first, as the PowerShell smoke does
                subprocess.run([self.prim, "ctl", "--socket", self.sock, "shutdown"], capture_output=True, timeout=10)
            else:
                self.p.send_signal(signal.SIGTERM)
            return self.p.wait(timeout)
        except Exception:
            self.p.kill()
            self.p.wait(5)
            return None


def ctl(prim, sock, *a, timeout=20):
    r = subprocess.run([prim, "ctl", "--socket", sock, *a], capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout.strip(), r.stderr.strip()


def status(prim, d):
    rc, out, _ = ctl(prim, d.sock, "status", "--json")
    try:
        return json.loads(out) if rc == 0 else None
    except ValueError:
        return None


def wait_for(fn, secs):
    end = time.time() + secs
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.5)
    return None


def two_members(prim, d):
    st = status(prim, d)
    return bool(st) and len(st.get("members", [])) == 2


def scenario(prim, engine, root, started):
    A = Daemon(prim, "a", root, ["found"])
    started.append(A)
    if not A.ready.wait(60):
        return stage("found", "FAIL", "no `ready` in 60 s:\n" + "\n".join(A.lines[-10:]))
    stage("found", "PASS", f"pid {A.p.pid}")

    st = wait_for(lambda: status(prim, A), 20)
    if not st or st.get("lifecycle") != "open" or len(st.get("members", [])) != 1:
        return stage("ctl", "FAIL", json.dumps(st)[:300])
    stage("ctl", "PASS", "open, 1 member")

    rc, token, err = ctl(prim, A.sock, "invite")
    if rc != 0 or not token:
        return stage("join", "FAIL", f"invite rc={rc} {err}")
    B = Daemon(prim, "b", root, ["join", token])
    started.append(B)
    if not B.ready.wait(60):
        return stage("join", "FAIL", "joiner not ready:\n" + "\n".join(B.lines[-10:]))
    both = wait_for(lambda: two_members(prim, A) and two_members(prim, B), 60)
    stage("join", "PASS" if both else "FAIL", "both daemons see 2 members" if both else "member lists differ after 60 s")

    if engine:
        env = dict(os.environ, PRIM_BIN=prim)
        r = subprocess.run(
            [engine, "--headless", "--", "--socket", B.sock, "--pose-test", "1"],
            env=env, capture_output=True, text=True, timeout=120,
        )
        stage("pose", "PASS" if r.returncode == 0 else "FAIL", f"engine exit {r.returncode}")
    else:
        stage("pose", "SKIP", "no --engine given (no Windows engine build exists yet)")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--prim", required=True)
    ap.add_argument("--engine")
    a = ap.parse_args()
    prim = os.path.abspath(a.prim)
    started = []
    with tempfile.TemporaryDirectory(prefix="prim-smoke-") as root:
        try:
            scenario(prim, a.engine, root, started)
        finally:
            codes = [d.stop() for d in started]
            gone = all(not os.path.exists(d.sock) for d in started)
            alive = [d.p.pid for d in started if d.p.poll() is None]
            ok = all(c == 0 for c in codes) and gone and not alive
            stage("exit", "PASS" if ok else "FAIL", f"exit codes {codes}, endpoints removed={gone}, still alive={alive}")
    bad = [r for r in results if r[1] == "FAIL"]
    print("SMOKE", "FAIL" if bad else "OK")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
