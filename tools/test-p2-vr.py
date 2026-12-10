#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "opencv-python-headless"]
# ///
"""P2 VR check: is the theater video visible and changing in BOTH eyes of a real OpenXR session?

  tools/test-p2-vr.py [--fault pause|hide] [--bundle DIR] [--out DIR] [--xrprobe DIR] [--captures N]

One `prim room` daemon, the Godot room client under xrprobe-run (private Monado with the null
compositor, private headless Weston; never the real Monado or S's desktop). The client's video
test driver (--video-test) moves the XR origin so the head faces the screen, plays the X0
block-clock video through prim-cowatch, and saves a native-resolution central crop of each eye
buffer N times. This script decodes every crop: the frame code must decode in each eye and the
frame number must advance across the captures, with left and right agreeing.
  --fault pause   the video is paused before the captures (nothing changes: must FAIL)
  --fault hide    the screen mesh is hidden (nothing decodes: must FAIL)
GPU gates (GPU desktop): flock /tmp/prim-gpu.lock, Xid baseline before/during/after (a new Xid
aborts, exit 3), >= 8 GiB VRAM free, no client on the real Monado socket.
"""
import argparse, fcntl, importlib.util, json, os, shutil, signal, subprocess, sys, time
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"


def load(path, name):
    s = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(s)
    s.loader.exec_module(m)
    return m


def xids():
    r = subprocess.run(["journalctl", "-k", "-b", "--no-pager"], capture_output=True, text=True)
    return sum(1 for ln in r.stdout.splitlines() if "Xid" in ln)


def vram():
    r = subprocess.run(["nvidia-smi", "--query-gpu=memory.used,memory.total", "--format=csv,noheader,nounits"], capture_output=True, text=True)
    u, t = (int(x) for x in r.stdout.strip().split(","))
    return u, t


def real_clients():
    sock = f"/run/user/{os.getuid()}/monado_comp_ipc"
    r = subprocess.run(["ss", "-xH", "state", "connected"], capture_output=True, text=True)
    return sum(1 for ln in r.stdout.splitlines() if sock in ln)


def read_jsonl(p):
    out = []
    try:
        for ln in open(p):
            try:
                out.append(json.loads(ln))
            except json.JSONDecodeError:
                pass
    except FileNotFoundError:
        pass
    return out


def analyse(d, fps=30):
    import cv2
    bd = load(TOOLS / "blockclock_decode.py", "blockclock_decode")
    caps = [c for c in read_jsonl(d / "vrcaps.jsonl") if c.get("kind") == "cap" and "files" in c]
    res = {"captures": len(caps), "eyes": {}}
    frames = {}
    for e, name in enumerate("LR"):
        fr = []
        for c in caps:
            im = cv2.imread(str(d / c["files"][e]), cv2.IMREAD_COLOR) if e < len(c["files"]) else None
            if im is None:
                fr.append(None)
                continue
            r = bd.decode_image(cv2.cvtColor(im, cv2.COLOR_BGR2RGB))
            fr.append(r["frame"] if r["ok"] else None)
        frames[name] = fr
        ok = [f for f in fr if f is not None]
        res["eyes"][name] = {"decoded": len(ok), "frames": fr, "advance": (max(ok) - min(ok)) if ok else 0,
                             "monotonic": all(b >= a for a, b in zip(ok, ok[1:]))}
    both = [(l, r) for l, r in zip(frames["L"], frames["R"]) if l is not None and r is not None]
    res["max_lr_diff_frames"] = max((abs(l - r) for l, r in both), default=None)
    res["pass"] = bool(caps) and all(
        v["decoded"] >= 0.8 * len(caps) and v["advance"] >= 10 and v["monotonic"] for v in res["eyes"].values()
    ) and res["max_lr_diff_frames"] is not None and res["max_lr_diff_frames"] <= 2
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fault", choices=["pause", "hide"])
    ap.add_argument("--bundle", default=str(ROOT))
    ap.add_argument("--out", default=None)
    ap.add_argument("--xrprobe", default=os.environ.get("XRPROBE", str(Path.home() / "code/xrprobe")))
    ap.add_argument("--captures", type=int, default=10)
    ap.add_argument("--interval-ms", type=int, default=400)
    ap.add_argument("--dist", default="0.8", help="head distance from the screen, in screen widths")
    ap.add_argument("--rect", default="0.1,0.2,0.8,0.6", help="crop of each eye buffer (fractions x,y,w,h)")
    a = ap.parse_args()
    a.out = a.out or f"/tmp/p2vr-{a.fault or 'green'}"
    a.display = "current"
    lock = open("/tmp/prim-gpu.lock", "w")
    fcntl.flock(lock, fcntl.LOCK_EX)  # one GPU job at a time on the GPU desktop
    if real_clients():
        sys.exit("refusing: a client is on the real Monado socket (S's VR session)")
    used, total = vram()
    base = xids()
    print(f"gates: Xid baseline {base}; VRAM {used}/{total} MiB used")
    if total - used < 8192:
        sys.exit("refusing: under 8 GiB VRAM free")
    watch = load(TOOLS / "test-p2-watch.py", "p2watch")
    rig = watch.Rig(a)
    video = Path("/tmp/p2-video-cache/bc30-60.mp4")
    if not video.exists():
        video.parent.mkdir(parents=True, exist_ok=True)
        (video.parent / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
        subprocess.run([sys.executable, str(TOOLS / "blockclock.py"), str(video), "--seconds", "60"], check=True)
    d = rig.out / "a"
    d.mkdir()
    rc = 1
    res = {}
    try:
        rig.daemon_a()
        xp = Path(a.xrprobe)
        env = os.environ.copy()
        monado = xp / ".local/monado-5b133708"
        if monado.exists() and "MONADO" not in env:
            env["MONADO"] = str(monado)
        env.update(PRIM_BIN=str(rig.prim), XDG_DATA_HOME=str(rig.rt / "a-data"), XDG_STATE_HOME=str(rig.rt / "a-state"),
                   PRIM_VR_DIST=a.dist, PRIM_VR_RECT=a.rect)
        env.pop("PRIM_SOCKET", None)
        envs = [x for k in ("PRIM_BIN", "XDG_DATA_HOME", "XDG_STATE_HOME", "PRIM_VR_DIST", "PRIM_VR_RECT") for x in ("--env", f"{k}={env[k]}")]
        cmd = ["uv", "run", "--project", str(xp), "xrprobe-run", "--project", str(rig.bundle / "client"), "--godot", rig.godot,
               "--timeout", "170", "--out", str(rig.out / "xrprobe"), *envs, "--", "--", "--name", "VR",
               "--socket", str(rig.sock["a"]), "--video-test", str(d)]
        p = rig.spawn("xrprobe", cmd, env=env, log="xrprobe.log")
        p.pname = "xrprobe"

        def alive(pred, what, timeout):
            end = time.time() + timeout
            while time.time() < end:
                if xids() > base:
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

        ready = alive(lambda: any(c.get("kind") == "ready" for c in read_jsonl(d / "vrcaps.jsonl")), "vr ready", 90)
        up = ready and alive(lambda: (rig.last("a").get("view", {}) or {}).get("clock_ready") is not None, "cowatch up", 60)
        res["up"] = bool(up)
        if up:
            rig.cmd("a", "menu off")
            rig.cmd("a", f"load {video}")
            res["loaded"] = alive(lambda: rig.last("a").get("state") == "ready" and rig.last("a").get("src") == str(video), "load", 60)
            rig.cmd("a", "play")
            res["playing"] = alive(lambda: not rig.last("a").get("paused", True) and rig.last("a").get("pos", 0) > 3, "playing", 40)
            if a.fault == "pause":
                rig.cmd("a", "pause")
                time.sleep(1.5)
            if a.fault == "hide":
                rig.cmd("a", "screen off")
            time.sleep(1.0)
            rig.cmd("a", f"vrrun {a.captures} {a.interval_ms}")
            res["captured"] = alive(lambda: any(c.get("kind") == "done" for c in read_jsonl(d / "vrcaps.jsonl")), "captures", 60 + a.captures)
            rig.cmd("a", "quit")
            try:
                p.wait(timeout=40)
            except subprocess.TimeoutExpired:
                pass
        res.update(analyse(d))
        res["xrprobe_rc"] = p.poll()
        verdict = rig.out / "xrprobe" / "verdict.md"
        res["xrprobe_verdict"] = verdict.read_text()[:300] if verdict.exists() else None
        res["pass"] = bool(res.get("pass") and res.get("up") and res.get("playing") is not False)
        rc = 0 if res["pass"] else 1
    finally:
        rig.stop()
        after = xids()
        used, total = vram()
        res["xid_before"], res["xid_after"], res["vram_used_after_mib"] = base, after, used
        (rig.out / "result.json").write_text(json.dumps(res, indent=1, default=str))
        print(json.dumps({k: v for k, v in res.items() if k != "eyes"}, indent=1, default=str))
        print(json.dumps(res.get("eyes"), default=str))
        if after > base:
            print("ABORT: new Xid after the run. Stop and tell S.")
            rc = 3
    print(("PASS" if rc == 0 else "FAIL"), "p2-vr", a.fault or "")
    sys.exit(rc)


if __name__ == "__main__":
    main()
