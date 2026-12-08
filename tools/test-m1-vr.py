#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "opencv-python-headless"]
# ///
"""M1 VR head-turn check: in a real OpenXR session the film's sound stays in the room when the head turns.

  ~/org/tools/sayu-run -- tools/test-m1-vr.py [--fault swap|freeze] [--bundle DIR] [--out DIR] [--xrprobe DIR]

Same rig as test-p2-vr.py (one `prim room` daemon, the client under xrprobe-run: private Monado with the
null compositor and a private headless Weston, never the real Monado socket; the same GPU lock, Xid
baseline before and after, VRAM gate). The film has noise in its LEFT channel only. The client's
audio goes to a private null sink that this script records with parec. Phases:
  facing   the XR head looks at the screen: left ear louder than right by >= 3 dB
  turned   `turn 180` rotates the XR origin 180 degrees: the ears swap (right louder by >= 3 dB)
  left90 / right90  the origin turned +90 / -90 degrees: right / left ear louder by >= 3 dB
  head90  the origin stays put (`aim off`) and the private Monado's remote driver turns the HMD itself
          +90 then -90 degrees (the sound must follow the head: same ears as left90 / right90)
Faults (red first): swap -> facing fails; freeze -> turned fails; invert -> the 90 degree phases fail.
"""
import argparse, fcntl, importlib.util, json, os, signal, subprocess, sys, time
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"


def load(path, name):
    s = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(s)
    s.loader.exec_module(m)
    return m


vr = load(TOOLS / "test-p2-vr.py", "p2vr")
m1 = load(TOOLS / "test-m1-speakers.py", "m1sp")
watch = vr.load(TOOLS / "test-p2-watch.py", "p2watch")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fault", choices=["swap", "freeze", "invert"])
    ap.add_argument("--bundle", default=str(ROOT))
    ap.add_argument("--out", default=None)
    ap.add_argument("--xrprobe", default=os.environ.get("XRPROBE", str(Path.home() / "code/xrprobe")))
    ap.add_argument("--phase", type=float, default=6.0)
    a = ap.parse_args()
    a.out = a.out or f"/tmp/m1vr-{a.fault or 'green'}"
    a.display = "current"
    lock = open("/tmp/prim-sayu-gpu.lock", "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    if vr.real_clients():
        sys.exit("refusing: a client is on the real Monado socket (S's VR session)")
    used, total = vr.vram()
    base = vr.xids()
    print(f"gates: Xid baseline {base}; VRAM {used}/{total} MiB used")
    if total - used < 8192:
        sys.exit("refusing: under 8 GiB VRAM free")
    film = Path("/tmp/m1-film-cache/leftnoise-60.mp4")
    if not film.exists():
        m1.make_film(film, 60)
    rig = watch.Rig(a)
    srv = watch.Server(film)
    d = rig.out / "a"
    d.mkdir()
    rc, res = 1, {"fault": a.fault}
    try:
        rig.daemon_a()
        sink = rig.sink("a")
        xp = Path(a.xrprobe)
        env = os.environ.copy()
        monado = xp / ".local/monado-5b133708"
        if monado.exists() and "MONADO" not in env:
            env["MONADO"] = str(monado)
        env.update(PRIM_BIN=str(rig.prim), XDG_DATA_HOME=str(rig.rt / "a-data"), XDG_STATE_HOME=str(rig.rt / "a-state"),
                   PRIM_MOVIE_AUDIO="spatial", PULSE_SINK=sink,
                   PULSE_SERVER=os.environ.get("PULSE_SERVER", f"unix:/run/user/{os.getuid()}/pulse/native"))
        if a.fault:
            env["PRIM_MOVIE_FAULT"] = a.fault
        env.pop("PRIM_SOCKET", None)
        keys = ("PRIM_BIN", "XDG_DATA_HOME", "XDG_STATE_HOME", "PRIM_MOVIE_AUDIO", "PRIM_MOVIE_FAULT", "PULSE_SINK", "PULSE_SERVER")
        envs = [x for k in keys if k in env for x in ("--env", f"{k}={env[k]}")]
        cmd = ["uv", "run", "--project", str(xp), "xrprobe-run", "--project", str(rig.bundle / "client"), "--godot", rig.godot,
               "--timeout", "200", "--out", str(rig.out / "xrprobe"), *envs, "--", "--audio-driver", "PulseAudio", "--", "--name", "VR",
               "--socket", str(rig.sock["a"]), "--video-test", str(d)]
        p = rig.spawn("xrprobe", cmd, env=env, log="xrprobe.log")
        p.pname = "xrprobe"

        def alive(pred, what, timeout):
            end = time.time() + timeout
            while time.time() < end:
                if vr.xids() > base:
                    os.killpg(p.pid, signal.SIGTERM)
                    print("ABORT: new Xid appeared during the run. Stop and tell S.")
                    raise SystemExit(3)
                if pred():
                    return True
                if p.poll() is not None:
                    print(f"client ended early rc={p.returncode}")
                    return False
                time.sleep(0.25)
            print(f"timeout waiting for {what}")
            return False

        ready = alive(lambda: any(c.get("kind") == "ready" for c in vr.read_jsonl(d / "vrcaps.jsonl")), "vr ready", 90)
        up = ready and alive(lambda: (rig.last("a").get("view", {}) or {}).get("clock_ready") is not None, "cowatch up", 60)
        res["up"] = bool(up)
        if up:
            rig.cmd("a", "menu off")
            rig.cmd("a", f"load {srv.url()}")
            res["loaded"] = alive(lambda: rig.last("a").get("state") == "ready", "load", 60)
            rig.cmd("a", "play")
            res["playing"] = alive(lambda: not rig.last("a").get("paused", True) and rig.last("a").get("pos", 0) > 3, "playing", 40)
            res["xr_active_audio"] = rig.last("a").get("movie")
            pre = str(d / "ph-")
            time.sleep(1.0)
            m1.record(sink, pre + "facing", a.phase)
            rig.cmd("a", "turn 180")
            time.sleep(1.5)
            res["movie_after_turn"] = rig.last("a").get("movie")
            m1.record(sink, pre + "turned", a.phase)
            for name, deg in (("left90", 90), ("right90", -90)):
                rig.cmd("a", f"turn {deg}")
                time.sleep(1.5)
                m1.record(sink, pre + name, a.phase)
            head = {}
            rig.cmd("a", "turn 0")
            time.sleep(1.5)
            rig.cmd("a", "aim off")
            time.sleep(0.5)
            try:
                sys.path.insert(0, str(xp / "src"))
                from xrprobe.remote import RemoteClient
                rc_ = RemoteClient()
                import math
                for name, deg in (("head_left90", 90), ("head_right90", -90)):
                    h = math.radians(deg) / 2
                    rc_.state.head[24:31] = [0.0, math.sin(h), 0.0, math.cos(h), 0.0, 1.6, 0.0]
                    rc_.hold(1.5)
                    res["movie_" + name] = rig.last("a").get("movie")
                    m1.record(sink, pre + name, a.phase)
                    head[name] = m1.ears(m1.load(pre + name))
                rc_.close()
            except Exception as e:  # the remote driver is private ABI; say so instead of failing the rest
                res["head_pose_run"] = f"skipped: {e!r}"
            rig.cmd("a", "quit")
            try:
                p.wait(timeout=40)
            except subprocess.TimeoutExpired:
                pass
            facing, turned = m1.load(pre + "facing"), m1.load(pre + "turned")
            fl, fr = m1.ears(facing)
            tl, tr = m1.ears(turned)
            res.update(facing_left_minus_right_db=fl - fr, turned_left_minus_right_db=tl - tr, facing_ear_dbfs=[fl, fr], turned_ear_dbfs=[tl, tr])
            res["checks"] = {"recording_is_live": bool(max(fl, fr) > -60),
                             "facing_left_louder": bool(fl - fr >= m1.EAR_DB),
                             "turned_ears_swapped": bool(tr - tl >= m1.EAR_DB)}
            for name, sign in (("left90", -1), ("right90", 1)):
                l, r = m1.ears(m1.load(pre + name))
                res[name + "_left_minus_right_db"] = l - r
                res["checks"][name + ("_right_ear_louder" if sign < 0 else "_left_ear_louder")] = bool(sign * (l - r) >= m1.EAR_DB)
            for name, sign in (("head_left90", -1), ("head_right90", 1)):
                if name in head:
                    l, r = head[name]
                    res[name + "_left_minus_right_db"] = l - r
                    res["checks"][name + "_follows_head"] = bool(sign * (l - r) >= m1.EAR_DB)
                else:
                    res["checks"][name + "_follows_head"] = False
            res["pass"] = all(res["checks"].values())
        res["xrprobe_rc"] = p.poll()
        verdict = rig.out / "xrprobe" / "verdict.md"
        res["xrprobe_verdict"] = verdict.read_text()[:300] if verdict.exists() else None
        res["pass"] = bool(res.get("pass") and res.get("up") and res.get("playing") is not False)
        rc = 0 if res["pass"] else 1
    finally:
        rig.stop()
        after = vr.xids()
        used, total = vr.vram()
        res["xid_before"], res["xid_after"], res["vram_used_after_mib"] = base, after, used
        (rig.out / "result.json").write_text(json.dumps(res, indent=1, default=str))
        print(json.dumps(res, indent=1, default=str))
        if after > base:
            print("ABORT: new Xid after the run. Stop and tell S.")
            rc = 3
    print(("PASS" if rc == 0 else "FAIL"), "m1-vr", a.fault or "")
    sys.exit(rc)


if __name__ == "__main__":
    main()
