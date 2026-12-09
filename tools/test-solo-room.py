#!/usr/bin/env python3
"""A client in a session started with `--solo`: the room of one, with no host or join step.

Starts `prim session --solo` in a private state directory (loopback only: `--relay=none --bind=127.0.0.1:0`,
so no network at all, also after the Invite opens the endpoint), attaches a headless Godot client to it (client/net/solo_test.gd) and judges its report:
in a room of one without anyone pressing Host, the menu not forced open, the Room page offers Invite
and Join and no Host button, Load on the Theater page either plays (with a rendering device and
--media) or says why it did nothing (headless), and Invite produces an invite.

    tools/test-solo-room.py --root BUILD --godot GODOT [--media FILE]

BUILD is a tree with target/debug/prim and the staged native library (a tried bundle).
"""
import argparse
import ctypes
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


HARNESS_PID = os.getpid()


def die_with_parent():
    ctypes.CDLL("libc.so.6").prctl(1, 9)  # PR_SET_PDEATHSIG, SIGKILL
    # The parent may have died between the fork and the prctl: then the signal never comes.
    if os.getppid() != HARNESS_PID:
        os._exit(1)


def descendants(pid: int) -> set[int]:
    kids: dict[int, list[int]] = {}
    for d in Path("/proc").iterdir():
        if d.name.isdigit():
            try:
                ppid = int((d / "stat").read_text().rsplit(")", 1)[1].split()[1])
            except (OSError, ValueError, IndexError):
                continue
            kids.setdefault(ppid, []).append(int(d.name))
    out, todo = set(), [pid]
    while todo:
        for k in kids.get(todo.pop(), []):
            if k not in out:
                out.add(k)
                todo.append(k)
    return out


def non_loopback_sockets(pids: set[int]) -> list[str]:
    """Local addresses of the IP sockets these processes hold that are not loopback."""
    inodes = set()
    for p in pids:
        try:
            for fd in Path(f"/proc/{p}/fd").iterdir():
                t = os.readlink(fd)
                if t.startswith("socket:["):
                    inodes.add(t[8:-1])
        except OSError:
            pass
    bad = []
    for name in ("udp", "udp6", "tcp", "tcp6"):
        for line in Path(f"/proc/net/{name}").read_text().splitlines()[1:]:
            f = line.split()
            if f[9] not in inodes:
                continue
            ip = f[1].split(":")[0]
            loop = ip == "0100007F" or ip == "00000000000000000000000001000000"
            if not loop:
                bad.append(f"{name} {f[1]}")
    return bad


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True)
    ap.add_argument("--godot", required=True)
    ap.add_argument("--media", default="")
    ap.add_argument("--fault", choices=["control", "closed-reachable", "invite-no-persist", "leave-deletes"], default="control",
                    help="plant one fault in the room daemon (debug builds only); the run must then fail")
    a = ap.parse_args()
    root = Path(a.root)
    prim = root / "target/debug/prim"
    tmp = Path(tempfile.mkdtemp(prefix="prim-solo-"))
    (tmp / "xdg").mkdir()
    (tmp / "run").mkdir()
    sock = tmp / "run/room.sock"
    # Nothing of the real desktop: a scratch HOME and XDG tree, a scratch runtime dir, and none of the
    # session bus, sound server or audio-config variables (the client runs with the Dummy audio driver).
    for d in ("home", "config", "cache", "data", "state"):
        (tmp / d).mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("DBUS_", "PULSE_", "PIPEWIRE_", "ALSA_", "XDG_"))}
    env |= {
        "HOME": str(tmp / "home"),
        "XDG_CONFIG_HOME": str(tmp / "config"),
        "XDG_CACHE_HOME": str(tmp / "cache"),
        "XDG_DATA_HOME": str(tmp / "data"),
        "XDG_STATE_HOME": str(tmp / "state"),
        "XDG_RUNTIME_DIR": str(tmp / "xdg"),
        "PRIM_BIN": str(prim),
        **({} if a.fault == "control" else {"PRIM_ROOM_TEST_FAULT": a.fault}),
        # The opened endpoint (the first Invite opens the closed one) binds loopback only, with no
        # relay: nothing of this test reaches a real network, before or after the Invite.
        "PRIM_SESSION_DAEMON_ARGS": "--relay=none --bind=127.0.0.1:0",
    }
    (tmp / "xdg").chmod(0o700)
    session = subprocess.Popen([str(prim), "session", "--no-voice", "--solo", f"--socket={sock}"], env=env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, preexec_fn=die_with_parent)
    out = tmp / "report.json"
    try:
        for _ in range(100):
            if (tmp / "run/session.sock").exists():
                break
            time.sleep(0.1)
        cmd = [a.godot, "--headless", "--audio-driver", "Dummy", "--xr-mode", "off", "--path", "client", "--", "--desktop", "--socket", str(sock),
               "--solo-test", str(out)]
        if a.media:
            cmd += ["--solo-media", a.media]
        log = open(tmp / "client.log", "w")
        client = subprocess.Popen(cmd, cwd=root, env=env, stdout=log, stderr=subprocess.STDOUT, preexec_fn=die_with_parent)
        pre_stray, pre_rooms = None, None
        try:
            # The client is in the room and about to press Invite: nobody has been invited yet.
            deadline = time.time() + 150
            while time.time() < deadline and not Path(str(out) + ".pre").exists() and client.poll() is None:
                time.sleep(0.2)
            if Path(str(out) + ".pre").exists():
                pre_stray = non_loopback_sockets(descendants(session.pid) | {session.pid})
                pre_rooms = list((tmp / "state/prim/rooms").glob("*"))
                Path(str(out) + ".go").write_text("go")
            client.wait(timeout=max(5, deadline + 30 - time.time()))
        except subprocess.TimeoutExpired:
            client.kill()
            client.wait()
            print("FAIL the client did not finish in time")
        try:
            r = json.loads(out.read_text())
        except (OSError, ValueError):
            print(f"FAIL no report (client log {tmp / 'client.log'})")
            return 1
        # The Invite has opened the endpoint by now: the session's processes still hold no socket
        # beyond loopback.
        stray = non_loopback_sockets(descendants(session.pid) | {session.pid})
        kept_after_invite = list((tmp / "state/prim/rooms").glob("*/room.bin"))
        # Leave the invited room: it stays saved (Leave is not Delete), and the session goes back to a
        # private room of one.
        subprocess.run([str(prim), "ctl", f"--socket={sock}", "session", "leave"], env=env, capture_output=True, timeout=30)
        time.sleep(3)
        kept_after_leave = list((tmp / "state/prim/rooms").glob("*/room.bin"))
    finally:
        subprocess.run([str(prim), "ctl", f"--socket={sock}", "session", "quit"], env=env, capture_output=True, timeout=30)
        try:
            session.wait(timeout=20)
        except subprocess.TimeoutExpired:
            session.kill()
    kept = kept_after_invite
    leftover = list((tmp / "xdg/prim").glob("solo-*"))
    checks = [
        ("in a room of one with no host or join step", r.get("in_room_unprompted") and r.get("members") == 1 and r.get("solo")),
        ("never showed the host/join screen, menu not forced open", not r.get("saw_choose_screen") and not r.get("menu_open_by_itself")),
        ("the Room page offers Invite and Join, no Host", r["room_page"]["invite"] and r["room_page"]["join"] and not r["room_page"]["host"]),
        ("Load played, alone" if r.get("video_available") and a.media else "Load said why it did nothing",
         (r.get("playing") and r.get("members_while_playing") == 1) if r.get("video_available") and a.media else r.get("says_why")),
        # The property: until Invite is pressed nobody can reach the room, and nothing of it is saved.
        ("before the Invite the session's processes hold no socket beyond loopback" + (f" ({pre_stray})" if pre_stray else ""),
         pre_stray is not None and not pre_stray),
        ("before the Invite no room is saved", pre_rooms is not None and not pre_rooms),
        ("the harness looked before the Invite was pressed", r.get("harness_looked")),
        ("Invite people produced an invite", r.get("invite_shown")),
        # An invited room is kept like any room: in the rooms directory, and the runtime directory the
        # solo room started in is gone again.
        ("the invited room is kept in the rooms directory", bool(kept)),
        ("Leave of the invited room keeps the saved room", bool(kept_after_leave)),
        ("the runtime directory of the solo room is gone after the Invite", not leftover),
        ("after the Invite the session's processes hold no socket beyond loopback" + (f" ({stray})" if stray else ""), not stray),
    ]
    bad = 0
    for name, ok in checks:
        print(("PASS " if ok else "FAIL ") + name)
        bad += 0 if ok else 1
    if bad:
        print(json.dumps(r, indent=1))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
