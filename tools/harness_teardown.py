"""Teardown for Prim's desktop/headless test harnesses (tools/test-*.py): after a run, pass, fail or
interrupted, nothing the run started is still running and nothing it wrote is left outside its output dir.

Why a helper and not a `finally:` in each script: `prim session` and the room/voice daemons it starts
survive their client by design (they are reparented to init, in their own sessions), so a harness that only
kills the Popen handles it holds leaves them behind, and a harness killed by SIGTERM never reaches its
`finally`. This module does three things:

  1. Marks every process the run starts. One random token goes into the environment (PRIM_HARNESS_TOKEN)
     before anything is spawned; every child, grandchild and daemonised process inherits it.
  2. Stops them in order: ask sessions to quit (`prim ctl session quit`), SIGTERM each process group the
     harness spawned, then find whatever still carries the token by scanning /proc/*/environ and SIGTERM,
     wait, SIGKILL it. Then verify: no process carries the token, and the run's runtime dir is gone.
  3. Turns SIGTERM/SIGINT/SIGHUP into SystemExit, so `finally:` (and this teardown) run.

A harness killed by SIGKILL cannot clean up; the next run calls `reap_stale()` first, which kills token
carriers whose owner pid is dead.

Usage in a harness:

    import harness_teardown as ht            # tools/ is on sys.path when the script is run
    rig = ht.Rig("vseat", out_dir=OUT)        # sets the token; makes rig.rt (private runtime dir)
    ...
    p = rig.spawn("sway", argv, env=env, cwd=BUNDLE)      # logs to OUT/<name>.log, own session
    rig.add_session(sock, env)                             # a `prim session` to quit at teardown
    ...
    try:
        main()
    finally:
        rig.teardown(prim=PRIM)                            # raises SystemExit(3) if anything survived
"""
from __future__ import annotations

import os
import secrets
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

TOKEN_VAR = "PRIM_HARNESS_TOKEN"


def _carriers(token: str | None = None, dead_owner: bool = False) -> list[tuple[int, str]]:
    """(pid, token) for each live process of this uid whose environment carries a harness token.
    With `token`, only that one. With `dead_owner`, only tokens whose owner pid (the second dash field) is gone."""
    me = os.getpid()
    out = []
    for d in os.listdir("/proc"):
        if not d.isdigit() or int(d) == me:
            continue
        try:
            raw = open(f"/proc/{d}/environ", "rb").read()
        except OSError:
            continue
        for kv in raw.split(b"\0"):
            if kv.startswith(TOKEN_VAR.encode() + b"="):
                t = kv.split(b"=", 1)[1].decode(errors="replace")
                if token is not None and t != token:
                    break
                if dead_owner:
                    try:
                        owner = int(t.split("-")[1])
                        os.kill(owner, 0)
                        break  # owner alive
                    except ProcessLookupError:
                        pass
                    except (ValueError, IndexError, PermissionError):
                        break
                out.append((int(d), t))
                break
    return out


def _state(pid: int) -> str:
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0]
    except OSError:
        return "?"


def _alive(pid: int) -> bool:
    return _state(pid) not in ("?", "Z", "X")  # a zombie is dead; its parent has yet to reap it


def _kill_all(pids: list[int], grace: float) -> list[int]:
    """SIGTERM, wait up to `grace`, SIGKILL; returns pids that were still alive after SIGTERM."""
    for p in pids:
        try:
            os.kill(p, signal.SIGTERM)
        except OSError:
            pass
    end = time.time() + grace
    while time.time() < end and any(_alive(p) for p in pids):
        time.sleep(0.1)
    left = [p for p in pids if _alive(p)]
    for p in left:
        try:
            os.kill(p, signal.SIGKILL)
        except OSError:
            pass
    end = time.time() + 3
    while time.time() < end and any(_alive(p) for p in left):
        time.sleep(0.05)
    return left


def reap_stale(say=print) -> int:
    """Kill the processes of earlier runs whose harness died without cleaning up (SIGKILL, OOM, power)."""
    stale = _carriers(dead_owner=True)
    if stale:
        say(f"harness_teardown: reaping {len(stale)} processes left by dead harness runs")
        _kill_all([p for p, _ in stale], 5)
    return len(stale)


class Rig:
    def __init__(self, prefix: str, out_dir: Path | str | None = None, runtime_base: Path | str | None = None):
        reap_stale()
        self.token = f"{prefix}-{os.getpid()}-{secrets.token_hex(4)}"
        os.environ[TOKEN_VAR] = self.token  # inherited by everything spawned from here on
        self.out = Path(out_dir) if out_dir else None
        base = Path(runtime_base or os.environ.get("XDG_RUNTIME_DIR") or "/tmp")
        self.rt = base / self.token
        self.rt.mkdir(parents=True)
        self.rt.chmod(0o700)
        self.procs: list[subprocess.Popen] = []
        self.sessions: list[tuple[Path, dict]] = []
        self.extra_dirs: list[Path] = []
        self.report: dict = {}
        self._torn = False
        for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(s, self._on_signal)

    @staticmethod
    def _on_signal(signum, _frame):
        raise SystemExit(128 + signum)

    def env(self, base: dict | None = None) -> dict:
        e = dict(base if base is not None else os.environ)
        e[TOKEN_VAR] = self.token
        return e

    def spawn(self, name: str, argv, env: dict | None = None, cwd=None) -> subprocess.Popen:
        lf = open(self.out / f"{name}.log", "w") if self.out else subprocess.DEVNULL
        p = subprocess.Popen([str(x) for x in argv], env=self.env(env), stdout=lf, stderr=subprocess.STDOUT,
                             stdin=subprocess.DEVNULL, start_new_session=True, cwd=cwd)
        p.pname = name
        self.procs.append(p)
        return p

    def add_session(self, sock: Path | str, env: dict) -> None:
        """A `prim session` the harness caused to exist (via `prim ctl session ensure`); it will be asked to quit."""
        self.sessions.append((Path(sock), env))

    def add_dir(self, d: Path | str) -> None:
        """A directory outside rt and the out dir that the run created; removed at teardown."""
        self.extra_dirs.append(Path(d))

    def teardown(self, prim: Path | str | None = None, grace: float = 8.0, say=print) -> dict:
        """Stop everything, verify, remove dirs. Idempotent. Raises SystemExit(3) if anything survived."""
        if self._torn:
            return self.report
        self._torn = True
        for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(s, signal.SIG_IGN)  # a second signal must not cut teardown short
        t0 = time.time()
        # 1. sessions quit themselves (they stop the room daemon and voice they started)
        if prim:
            for sock, env in self.sessions:
                if sock.exists():
                    try:
                        subprocess.run([str(prim), "ctl", "--socket", str(sock), "session", "quit"], capture_output=True,
                                       timeout=15, env=self.env(env), stdin=subprocess.DEVNULL)
                    except Exception:
                        pass
        # 2. the process groups we spawned, children first
        for p in reversed(self.procs):
            if p.poll() is None:
                try:
                    os.killpg(p.pid, signal.SIGTERM)
                except OSError:
                    pass
        for p in self.procs:
            try:
                p.wait(grace)
            except Exception:
                try:
                    os.killpg(p.pid, signal.SIGKILL)
                except OSError:
                    pass
        # 3. whatever still carries the token (daemonised, reparented, started by a session)
        stragglers = [pid for pid, _ in _carriers(self.token)]
        killed = _kill_all(stragglers, grace) if stragglers else []
        survivors = [pid for pid, _ in _carriers(self.token) if _alive(pid)]
        # 4. keep the sessions' own logs (they live under the runtime dir, which goes next)
        if self.out:
            for f in self.rt.glob("*-state/prim/session*"):
                try:
                    dst = self.out / f"session-{f.parent.parent.name}-{f.name}"
                    if f.is_file():
                        shutil.copy2(f, dst)
                    elif f.is_dir():
                        shutil.copytree(f, dst, dirs_exist_ok=True, ignore_dangling_symlinks=True, ignore=shutil.ignore_patterns("*.sock"))
                except OSError:
                    pass
        # 5. directories
        for d in [self.rt, *self.extra_dirs]:
            shutil.rmtree(d, ignore_errors=True)
        leftover_dirs = [str(d) for d in [self.rt, *self.extra_dirs] if d.exists()]
        self.report = {"stragglers_after_quit": len(stragglers), "needed_sigkill": len(killed), "survivors": survivors,
                       "leftover_dirs": leftover_dirs, "seconds": round(time.time() - t0, 1)}
        if stragglers:
            say(f"harness_teardown: {len(stragglers)} processes outlived their quit and were stopped "
                f"({len(killed)} needed SIGKILL)")
        if survivors or leftover_dirs:
            say(f"harness_teardown: FAILED: surviving pids {survivors}, leftover dirs {leftover_dirs}")
            raise SystemExit(3)
        return self.report


def verify_clean(token: str, dirs=()) -> list[str]:
    """For the oracle-of-the-oracle: problems left after a run with this token, as strings (empty = clean)."""
    bad = [f"pid {p} still carries the token" for p, _ in _carriers(token) if _alive(p)]
    bad += [f"{d} still exists" for d in dirs if Path(d).exists()]
    return bad
