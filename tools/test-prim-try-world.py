#!/usr/bin/env python3
"""prim-try --world (no network, no GPU, no real engine or daemon):

- a name is matched by id, menu name, file name or a part only one world has; anything else stops with the list;
- the room record is the one client/world/world_state.gd reads, one revision above every record in the room;
- nothing is written before the room is open and synced, and a refusal or a room that never comes is said;
- a commit from before rooms had a world is refused.
Run: python3 tools/test-prim-try-world.py
"""
import base64, contextlib, importlib.machinery, importlib.util, io, json, os, random, socket, struct, sys, tempfile, threading
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.dont_write_bytecode = True
loader = importlib.machinery.SourceFileLoader("prim_try", str(ROOT / "tools/prim-try"))
pt = importlib.util.module_from_spec(importlib.util.spec_from_loader("prim_try", loader))
loader.exec_module(pt)
fails = []


def check(name, ok, detail=""):
    print(("  PASS " if ok else "  FAIL ") + name + (f"  {detail}" if not ok and detail else ""))
    if not ok:
        fails.append(name)


def stops(fn):
    """What fn said before it exited, or None when it did not exit."""
    err = io.StringIO()
    with contextlib.redirect_stderr(err):
        try:
            fn()
        except SystemExit:
            return err.getvalue()
    return None


W = [{"id": "greybox", "name": "Greybox (default)", "path": "res://room/greybox.glb"},
     {"id": "theater_r3_b_strata36", "name": "theater r3 b strata36", "path": "/w/theater_r3_b_strata36.glb"},
     {"id": "theater_r3tc", "name": "theater r3tc", "path": "/w/theater_r3tc.glb"},
     {"id": "theater_r3", "name": "theater r3", "path": "/w/theater_r3.glb"},
     {"id": "cave", "name": "The Cave", "path": "/w/long-file.glb"}]
ids = lambda want: [w["id"] for w in pt.match_worlds(W, want)]
for want, got in {"theater_r3tc": ["theater_r3tc"], "Theater R3tc": ["theater_r3tc"], "theater_r3tc.glb": ["theater_r3tc"],
                  "r3tc": ["theater_r3tc"], "the cave": ["cave"], "long_file": ["cave"], "greybox": ["greybox"],
                  "theater_r3": ["theater_r3"], "strata36": ["theater_r3_b_strata36"], "nope": [], "": [], "--": []}.items():
    check(f"'{want}' means {got}", ids(want) == got, ids(want))
check("a part of several worlds is ambiguous", len(ids("theater")) == 3, ids("theater"))

# the record: round trip over random revisions and ids, and rejects what world_state.gd rejects
rng = random.Random(5)
ok = True
for _ in range(500):
    rev, wid = rng.randrange(1 << 32), "".join(rng.choice("abcz019._-") for _ in range(rng.randint(1, 32)))
    b = pt.world_record(rev, wid)
    ok = ok and pt.world_rev(b) == rev and b[6:].decode() == wid and b[5] == len(wid) and b[0] == 1
check("the record keeps any revision", ok)
check("bytes as world_state.gd encodes them", pt.world_record(258, "x") == bytes([1, 2, 1, 0, 0, 1]) + b"x")
check("other bytes count as no record", pt.world_rev(b"") == pt.world_rev(b"\2" + pt.world_record(9, "x")[1:]) == pt.world_rev(pt.world_record(9, "x") + b"!") == 0)


def daemon(path, statuses, records, reply, log):
    """A room daemon that answers status with `statuses` in turn (the last one repeats)."""
    srv = socket.socket(socket.AF_UNIX)
    srv.bind(path)
    srv.listen()

    def send(c, m):
        b = json.dumps(m).encode()
        c.sendall(struct.pack("<I", len(b)) + b)

    def run():
        n = 0
        while True:
            try:
                c, _ = srv.accept()
            except OSError:
                return
            f = c.makefile("rb")
            while len(h := f.read(4)) == 4:
                m = json.loads(f.read(struct.unpack("<I", h)[0]))
                log.append(m)
                if m["op"] == "status":
                    send(c, {"event": "member", "key": "k", "what": "online"})  # other traffic in between
                    send(c, {"event": "reply", "req": m["req"], "reply": {"kind": "status", "status": statuses[min(n, len(statuses) - 1)]}})
                    n += 1
                elif m["op"] == "subscribe":
                    send(c, {"event": "reply", "req": m["req"], "reply": {"kind": "ok"}})
                    vals = [{"kind": "value", "path": f"member/{i}/world", "writer": str(i), "class": "durable",
                             "value": base64.b64encode(r).decode()} for i, r in enumerate(records)]
                    send(c, {"event": "updates", "sub": 1, "updates": [{"kind": "reset"}, *vals]})
                    send(c, {"event": "updates", "sub": 1, "updates": [{"kind": "snapshot_done"}]})
                elif m["op"] == "write":
                    send(c, {"event": "reply", "req": m["req"], "reply": reply})
            c.close()
    threading.Thread(target=run, daemon=True).start()
    return srv


peer = {"key": "b", "connected": True, "online": True, "fresh": True}
UP = {"me": "a", "room": "r", "lifecycle": "open", "synced": True, "members": [{"key": "a", "connected": False, "online": True, "fresh": True}, peer]}
with tempfile.TemporaryDirectory() as d:
    def run(name, statuses, records=(), reply={"kind": "ok"}, secs=5):
        log = []
        srv = daemon(f"{d}/{name}", statuses, records, reply, log)
        why = pt.set_room_world({"PRIM_SOCKET": f"{d}/{name}"}, "cave", secs)
        srv.close()
        return why, [m for m in log if m["op"] == "write"], log

    why, writes, _ = run("new", [UP])
    rec = base64.b64decode(writes[0]["value"]) if writes else b""
    check("a room with no world gets revision 1", why is None and len(writes) == 1 and rec == pt.world_record(1, "cave"), (why, writes))
    check("written as the client writes a pick", {k: writes[0][k] for k in ("scope", "name", "live", "persistent")}
          == {"scope": "member", "name": "world", "live": False, "persistent": True}, writes)
    why, writes, _ = run("old", [UP], [pt.world_record(7, "x"), pt.world_record(41, "y"), b"junk"])
    check("it outranks every world the room had", why is None and pt.world_rev(base64.b64decode(writes[0]["value"])) == 42, writes)
    why, writes, log = run("late", [{}, dict(UP, lifecycle="opening"), dict(UP, synced=False), UP])
    check("it waits for a room that is open and synced", why is None and len(writes) == 1 and [m["op"] for m in log].index("write") > 3, log)
    alone = dict(UP, synced=False, members=UP["members"][:1])
    check("a lone member needs nobody to sync from", run("alone", [alone])[0] is None)
    why, _, _ = run("refused", [UP], reply={"kind": "error", "code": "denied"})
    check("a refusal is reported", why == "the room refused it (denied)", why)
    why, writes, _ = run("never", [{}], secs=0.6)
    check("a room that never opens is reported, nothing written", bool(why) and "gave up" in why and not writes, why)
    check("no daemon at all is reported", "gave up" in (pt.set_room_world({"PRIM_SOCKET": f"{d}/none"}, "cave", 0.5) or ""))

    # picking, with a fake engine that prints a catalog among other lines
    b = Path(d) / "build"
    (b / "client/world").mkdir(parents=True)
    engine = Path(d) / "godot"
    engine.write_text("#!/bin/sh\necho 'Godot Engine v4'\necho 'PRIM_TRY_WORLDS " + json.dumps(W) + "'\n")
    engine.chmod(0o755)
    env = dict(os.environ, PRIM_GODOT=str(engine))
    out = stops(lambda: pt.pick_world(b, env, "r3tc"))
    check("a commit from before rooms had a world is refused", out is not None and "before rooms had a world" in out, out)
    (b / "client/world/world_sync.gd").write_text("")
    with contextlib.redirect_stderr(io.StringIO()):
        got = pt.pick_world(b, env, "r3tc")
    check("the engine's catalog is used", got["id"] == "theater_r3tc")
    out = stops(lambda: pt.pick_world(b, env, "atlantis"))
    check("a wrong name lists every world", out is not None and all(w["id"] in out for w in W), out)
    out = stops(lambda: pt.pick_world(b, env, "theater"))
    check("an ambiguous name lists only its worlds", out is not None and "theater_r3tc" in out and "greybox" not in out, out)
    engine.write_text("#!/bin/sh\necho boom\n")
    out = stops(lambda: pt.pick_world(b, env, "r3tc"))
    check("an engine that lists nothing is an error with its output", out is not None and "boom" in out, out)

print("PRIM_TRY_WORLD_PASSED" if not fails else f"PRIM_TRY_WORLD_FAILED ({len(fails)})")
sys.exit(1 if fails else 0)
