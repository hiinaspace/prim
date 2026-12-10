#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "pillow"]
# ///
"""AV1 M2 and M3 oracle: the solved body travels, through the product path. Desktop, headless, one run.

  tools/test-avatar-body.py [--fault mirror-lr|bone-order|stale-forever|no-flag] [--godot BIN] [--bundle DIR] [--out DIR]

Two `prim session`s (A the viewer, B the friend; one room; loopback), each with its own Godot client in a private
headless sway, attached the way `prim-try --pair` does (PRIM_SOCKET). B runs the scripted `wave` motion
(--drive: head turning, right hand waving, fingers rippling), solves its Alicia with IK and sends the full body
(client/avatar/body_wire.gd) to A as 20 Hz app datagrams next to the unchanged 64 B head-and-hands record. B logs
every datagram it sends (bones and curls as it solved them, CLOCK_MONOTONIC); A logs what it draws every frame.

  F   fidelity   A's drawn bones (positions of head, hands, elbows, feet; every local rotation; the ten finger curls)
                 against B's, at the best time lag; the lag is the reported latency
  S   size       every datagram is the same size, far under the room's 1,100 B payload limit
  L   loss       30% of arriving body datagrams dropped on A (a test hook in the client: the daemon does not drop):
                 the drawn body keeps following, no frame jumps farther than a threshold, the snapshot source stays
  X   malformed  garbage on the body channel (wrong size, wrong version, at and over the payload limit) sent from B's
                 daemon to A: counted and dropped, A keeps drawing, no crash
  N   fallback   B stops sending the body (its record keeps coming): after 0.5 s A draws Alicia from the record with its
                 own IK, and follows B's hands; when B resumes, back to the snapshot within a second
  M3  flag       A says it does not draw avatars: B sends it zero body datagrams for 4 s while the head-and-hands record keeps arriving;
                 flipping it on resumes the body within a second

FAULTS (red before green): mirror-lr (A applies left bones to right), bone-order (B's bone list rotated by one),
stale-forever (A never expires a snapshot), no-flag (B ignores the flag and sends to everyone). A faulted run exits non-zero.
Outputs: OUT/result.json, OUT/a/recv.jsonl, OUT/b/sent.jsonl, OUT/a/probe.jsonl, stills, logs.
"""
import argparse, bisect, glob, json, math, os, re, shutil, signal, subprocess, sys, time
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["mirror-lr", "bone-order", "stale-forever", "no-flag", "flag-lost", "flag-lost-noretry", "keep-seq", "flag-cache"])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
ap.add_argument("--window", type=float, default=10.0, help="seconds per measured phase")
a = ap.parse_args()
BUNDLE = Path(a.bundle).resolve()
OUT = Path(a.out or f"/tmp/prim-avatar-body-{os.getuid()}").resolve()
shutil.rmtree(OUT, ignore_errors=True)
OUT.mkdir(parents=True)
(OUT / "a").mkdir(); (OUT / "b").mkdir()
(OUT / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
RT = Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / f"avbody-{os.getpid()}"
RT.mkdir(parents=True)
RT.chmod(0o700)
prim = BUNDLE / "target/debug/prim"
procs = []
checks = []
CH = 0xA701
EXPECT_SIZE = 248
KEYB = ["Head", "LeftHand", "RightHand", "LeftLowerArm", "RightLowerArm", "LeftFoot", "RightFoot"]


def check(name, ok, detail=""):
    checks.append({"name": name, "pass": bool(ok), "detail": detail})
    print(("PASS " if ok else "FAIL ") + name + ("  -- " + detail if detail else ""), flush=True)
    return ok


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = BUNDLE / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    c = shutil.which("godot")
    if c:
        return c
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


def mesa_env(env):
    try:
        if "ID=nixos" in Path("/etc/os-release").read_text().split():
            return env
    except OSError:
        pass
    icd = "share/vulkan/icd.d/radeon_icd.x86_64.json"
    for c in [os.environ.get("PRIM_MESA"), str(BUNDLE / ".local/mesa")] + sorted(glob.glob(str(Path.home() / ".cache/prim-try/roots/mesa-*"))):
        if c and (Path(c) / icd).exists():
            env["VK_DRIVER_FILES"] = str(Path(c) / icd)
            env["VK_LOADER_LAYERS_DISABLE"] = "~implicit~"
            break
    else:
        print("note: no Mesa Vulkan ICD found (set PRIM_MESA to a mesa store path); using the system driver", file=sys.stderr)
    return env


def spawn(name, argv, env=None):
    lf = open(OUT / f"{name}.log", "w")
    p = subprocess.Popen([str(x) for x in argv], env=env or os.environ.copy(), stdout=lf, stderr=subprocess.STDOUT,
                         stdin=subprocess.DEVNULL, start_new_session=True, cwd=BUNDLE)
    p.pname = name
    procs.append(p)
    return p


def mono_us():
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


envs = {}


def cleanup():
    for n, e in envs.items():
        try:
            subprocess.run([prim, "ctl", "--socket", e["PRIM_SOCKET"], "session", "quit"], capture_output=True, timeout=20, env=e)
        except Exception:
            pass
    for p in reversed(procs):
        if p.poll() is None:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except Exception:
                pass
    for p in procs:
        try:
            p.wait(8)
        except Exception:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except Exception:
                pass
    shutil.rmtree(RT, ignore_errors=True)


def ctl(n, *args, timeout=40):
    return subprocess.run([prim, "ctl", "--socket", envs[n]["PRIM_SOCKET"], *args], env=envs[n], text=True, capture_output=True, timeout=timeout)


def ctl_json(n, *args):
    r = ctl(n, *args)
    try:
        return json.loads(r.stdout)
    except ValueError:
        sys.exit(f"ctl {n} {args}: rc={r.returncode} {r.stdout!r} {r.stderr!r}")


def start_sessions():
    for n in ("a", "b"):
        d = RT / n
        d.mkdir()
        e = {k: v for k, v in os.environ.items() if k not in ("PRIM_SOCKET", "PRIM_EVENT_LOG")}
        e.update(PRIM_SOCKET=str(d / "room.sock"), PRIM_BIN=str(prim), XDG_STATE_HOME=str(RT / f"{n}-state"), XDG_DATA_HOME=str(RT / f"{n}-data"),
                 PRIM_AUDIO_SETTINGS=str(d / "audio.json"), PRIM_NAME=f"avbody-{n}")
        envs[n] = e
        ctl_json(n, "session", "ensure")
    ctl_json("a", "session", "create", "pair")

    def wait_open(n):
        end = time.time() + 30
        while time.time() < end:
            try:
                st = json.loads(ctl(n, "status", "--json").stdout)
                if st.get("room") and st.get("lifecycle") == "open":
                    return st
            except ValueError:
                pass
            time.sleep(0.3)
        sys.exit(f"{n}: no open room")

    wait_open("a")
    tok = ctl("a", "invite").stdout.strip()
    ctl_json("b", "session", "join", tok)
    stb = wait_open("b")
    sta = wait_open("a")
    key_a, key_b = sta.get("me"), stb.get("me")
    if not key_a or not key_b or key_a == key_b:
        sys.exit(f"cannot tell members apart: me={key_a} {key_b}")
    return key_a, key_b


def display():
    d = RT / "sway"
    d.mkdir(); d.chmod(0o700)
    (d / "cfg").write_text("default_border none\nfocus_follows_mouse no\n")
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK")}
    env.update(XDG_RUNTIME_DIR=str(d), WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="gles2", WLR_HEADLESS_OUTPUTS="1")
    spawn("sway", ["sway", "-c", d / "cfg"], env=env)
    for _ in range(100):
        socks = glob.glob(str(d / "wayland-*[0-9]"))
        if socks:
            break
        time.sleep(0.1)
    else:
        sys.exit("sway: no wayland socket")
    env["WAYLAND_DISPLAY"] = Path(socks[0]).name
    return env


def cmd(who, line):
    with open(OUT / who / "cmd.txt", "a") as f:
        f.write(line + "\n")
        f.flush()
        os.fsync(f.fileno())


def rows(path, ev=None):
    out = []
    try:
        for l in open(path):
            try:
                r = json.loads(l)
            except json.JSONDecodeError:
                continue
            if ev is None or r.get("ev") == ev:
                out.append(r)
    except FileNotFoundError:
        pass
    return out


def stats(who="a"):
    r = rows(OUT / who / "probe.jsonl", "stat")
    return r[-1] if r else None


def wait_for(pred, timeout, what, who="a"):
    end = time.time() + timeout
    while time.time() < end:
        s = stats(who)
        if s and pred(s):
            return s
        time.sleep(0.1)
    return None


def avatar_of(s, key):
    return (s or {}).get("avatars", {}).get(key)


# ---- analysis --------------------------------------------------------------------------------
class Sent:
    def __init__(self, path):
        self.r = [json.loads(l) for l in open(path)] if Path(path).exists() else []
        self.t = np.array([x["mono_us"] for x in self.r], dtype=np.float64)
        self.pos = np.array([[x["bones"][b] for b in KEYB] for x in self.r]) if self.r else np.zeros((0, len(KEYB), 3))
        self.rots = np.array([x["rots"] for x in self.r]) if self.r else np.zeros((0, 55, 4))
        self.curls = np.array([x["curls"] for x in self.r]) if self.r else np.zeros((0, 10))

    def at(self, t):
        """linear interpolation of positions, rotations (nlerp) and curls at mono_us t, or None outside the log"""
        i = bisect.bisect_right(self.t, t)
        if i <= 0 or i >= len(self.t):
            return None
        w = (t - self.t[i - 1]) / (self.t[i] - self.t[i - 1])
        pos = self.pos[i - 1] * (1 - w) + self.pos[i] * w
        q0, q1 = self.rots[i - 1], self.rots[i]
        sgn = np.where((q0 * q1).sum(-1, keepdims=True) < 0, -1.0, 1.0)
        q = q0 * (1 - w) + q1 * sgn * w
        q /= np.linalg.norm(q, axis=-1, keepdims=True)
        return pos, q, self.curls[i - 1] * (1 - w) + self.curls[i] * w


def recv_rows(path, t0, t1, src=None):
    out = []
    for r in rows(path):
        if t0 <= r["mono_us"] <= t1 and (src is None or r["src"] == src):
            out.append(r)
    return out


def compare(sent, rr, lag_us, use_rots=True):
    pe, re_, ce = [], [], []
    for r in rr:
        s = sent.at(r["mono_us"] - lag_us)
        if s is None:
            continue
        pos, q, c = s
        rp = np.array([r["bones"][b] for b in KEYB])
        pe.append(np.linalg.norm(rp - pos, axis=1))
        if use_rots:
            rq = np.array(r["rots"])
            re_.append(2 * np.arccos(np.clip(np.abs((rq * q).sum(-1)), 0, 1)))
            ce.append(np.abs(np.array(r["curls"]) - c))
    if not pe:
        return None
    pe = np.array(pe)
    out = {"n": len(pe), "pos_mean": float(pe.mean()), "pos_p95": float(np.percentile(pe, 95)), "pos_max": float(pe.max())}
    if use_rots:
        re_ = np.array(re_)
        ce = np.array(ce)
        out.update(rot_mean=float(re_.mean()), rot_p95=float(np.percentile(re_, 95)), rot_max=float(re_.max()),
                   curl_mean=float(ce.mean()), curl_max=float(ce.max()))
    return out


def best_lag(sent, rr, use_rots=False):
    best = None
    for lag_ms in range(0, 501, 5):
        m = compare(sent, rr, lag_ms * 1000, use_rots)
        if m and (best is None or m["pos_mean"] < best[1]["pos_mean"]):
            best = (lag_ms, m)
    return best


def jumps(rr):
    """per rendered frame: how far the head and hands moved since the previous frame (metres)"""
    out = []
    for p, q in zip(rr, rr[1:]):
        for b in ("Head", "LeftHand", "RightHand"):
            out.append(float(np.linalg.norm(np.array(q["bones"][b]) - np.array(p["bones"][b]))))
    return np.array(out) if out else np.zeros(1)


# ---- the run ---------------------------------------------------------------------------------
def main():
    key_a, key_b = start_sessions()
    env = display()
    base = dict(env)
    mesa_env(base)
    gdt = godot_bin()
    ea, eb = dict(base), dict(base)
    ea.update(envs["a"]); eb.update(envs["b"])
    ea["XDG_RUNTIME_DIR"] = eb["XDG_RUNTIME_DIR"] = env["XDG_RUNTIME_DIR"]
    ea["PRIM_FAULT"] = a.fault if a.fault in ("mirror-lr", "stale-forever", "flag-lost", "flag-lost-noretry", "keep-seq", "flag-cache") else ""
    eb["PRIM_FAULT"] = {"bone-order": "bone-order", "no-flag": "no-flag"}.get(a.fault, "")
    eb["PRIM_SPAWN_X"] = "1.0"
    common = ["--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off", "--resolution", "960x540"]
    spawn("godot-a", [gdt, *common, "--max-fps", "60", "--", "--desktop", "--name", "viewer", "--avatar-test", "body", "--test-dir", OUT / "a",
                      "--body-log", OUT / "a/recv.jsonl"], env=ea)
    spawn("godot-b", [gdt, *common, "--max-fps", "30", "--", "--desktop", "--name", "friend", "--drive", "wave", "--avatar-test", "body", "--test-dir", OUT / "b",
                      "--sent-log", OUT / "b/sent.jsonl"], env=eb)
    if not wait_for(lambda s: True, 90, "a ready") or not wait_for(lambda s: True, 90, "b ready", "b"):
        check("both clients start", False, "no probe stats; see godot-a.log godot-b.log")
        return
    s = wait_for(lambda s: (avatar_of(s, key_b) or {}).get("src") == "snapshot" and (avatar_of(s, key_b) or {}).get("body_rx", 0) > 20, 90, "snapshots flowing")
    if not check("the friend's body arrives (A draws B from snapshots)", s is not None, json.dumps((stats() or {}).get("avatars"))):
        return
    cmd("b", "stop")
    cmd("b", "place -5 1.7 -3")  # the friend stands clear of the theater's glowing capsule
    cmd("b", "drive wave")
    time.sleep(1.0)
    cmd("a", "viewbody")
    time.sleep(2.0)
    cmd("a", "shot still_wave1")
    time.sleep(1.1)
    cmd("a", "shot still_wave2")
    time.sleep(1.0)
    cmd("a", "localbody 0")
    time.sleep(0.5)
    cmd("a", "shot still_nolocal")
    time.sleep(1.0)
    cmd("a", "localbody 1")
    time.sleep(0.5)

    # F, S: clean window ------------------------------------------------------------------------
    t0 = mono_us(); time.sleep(a.window); t1 = mono_us()
    sent = Sent(OUT / "b/sent.jsonl")
    rr = recv_rows(OUT / "a/recv.jsonl", t0 + 500_000, t1, "snapshot")
    check("F0: the receiver drew frames from snapshots through the window", len(rr) > a.window * 30, f"{len(rr)} frames")
    bl = best_lag(sent, rr)
    lag_us = bl[0] * 1000 if bl else 0
    m = compare(sent, rr, lag_us)
    res = {"best_lag_ms": bl[0] if bl else None, "fidelity": m}
    print("latency (best lag):", res["best_lag_ms"], "ms;", json.dumps(m))
    check("F1: drawn bone positions (head, hands, elbows, feet) match the sender's (mean 3 cm, p95 8 cm)", bool(m) and m["pos_mean"] <= 0.03 and m["pos_p95"] <= 0.08,
          json.dumps(m))
    check("F2: every humanoid bone's rotation matches (mean 2 deg, p95 6 deg)", bool(m) and m["rot_mean"] <= math.radians(2) and m["rot_p95"] <= math.radians(6), json.dumps(m))
    check("F3: finger curl shown equals finger curl sent (mean 0.02, max 0.08)", bool(m) and m["curl_mean"] <= 0.02 and m["curl_max"] <= 0.08, json.dumps(m))
    check("F4: latency is the interpolation buffer plus transit (60..250 ms)", bl is not None and 60 <= bl[0] <= 250, f"{res['best_lag_ms']} ms")
    sizes = {r["size"] for r in sent.r}
    check("S: every body datagram is one size, under the 1,100 B limit", len(sizes) == 1 and max(sizes) <= 1100, f"sizes={sorted(sizes)}")
    res["datagram_bytes"] = sorted(sizes)
    base_j = jumps(rr)
    res["jump_clean"] = {"max": float(base_j.max()), "p99": float(np.percentile(base_j, 99))}

    # L: loss -------------------------------------------------------------------------------------
    cmd("a", "loss 0.3")
    time.sleep(1.0)
    s0 = stats()
    t0 = mono_us(); time.sleep(a.window); t1 = mono_us()
    s1 = stats()
    cmd("a", "loss 0")
    rl = recv_rows(OUT / "a/recv.jsonl", t0, t1)
    jl = jumps(rl)
    lost = s1["body_lost_sim"] - s0["body_lost_sim"]
    got = s1["body_rx"] - s0["body_rx"]
    frac = lost / max(1, lost + got)
    snap_frac = sum(1 for r in rl if r["src"] == "snapshot") / max(1, len(rl))
    res["loss"] = {"dropped_frac": frac, "jump_max": float(jl.max()), "jump_p99": float(np.percentile(jl, 99)), "snapshot_frac": snap_frac, "frames": len(rl)}
    print("loss:", json.dumps(res["loss"]))
    check("L1: about 30% of body datagrams were dropped", 0.2 <= frac <= 0.4, f"{frac:.2f}")
    check("L2: no frame jumps more than 15 cm (head, hands) under 30% loss", jl.max() <= 0.15, f"max {jl.max():.3f} m (clean {base_j.max():.3f} m)")
    check("L3: the body stays on snapshots (>= 98% of frames)", snap_frac >= 0.98, f"{snap_frac:.3f}")
    ml = compare(sent_reload(), [r for r in rl if r["src"] == "snapshot"], lag_us, False)
    check("L4: under loss the drawn hands stay near where they were (mean 6 cm)", bool(ml) and ml["pos_mean"] <= 0.06, json.dumps(ml))

    # X: malformed ----------------------------------------------------------------------------------
    s0 = stats()
    outcomes = {}
    for size in (100, EXPECT_SIZE, 1100, 1101, 4000):
        r = subprocess.run([prim, "ctl", "--socket", envs["b"]["PRIM_SOCKET"], "dgram", key_a, str(CH), str(size), "--count", "5"], env=envs["b"], text=True, capture_output=True, timeout=60)
        outcomes[size] = {"rc": r.returncode, "out": (r.stdout + r.stderr).strip()[:120]}
    time.sleep(2.0)
    s1 = stats()
    bad = s1["body_bad"] - s0["body_bad"]
    res["malformed"] = {"outcomes": outcomes, "counted_bad": bad}
    alive = s1["body_rx"] > s0["body_rx"] and (avatar_of(s1, key_b) or {}).get("src") == "snapshot"
    check("X1: garbage datagrams on the body channel are counted and dropped", bad >= 10, f"body_bad +{bad}; {json.dumps(outcomes)}")
    check("X2: the viewer keeps drawing the friend through them (no crash, snapshots still arriving)", alive and Path(OUT / "godot-a.log").exists() and procs[1].poll() is None, f"rx {s0['body_rx']} -> {s1['body_rx']}")

    # N: fallback -------------------------------------------------------------------------------------
    cmd("b", "stopsend")
    t_stop = mono_us()
    time.sleep(2.5)
    t_end = mono_us()
    rr = recv_rows(OUT / "a/recv.jsonl", t_stop + 900_000, t_end)
    ik_frac = sum(1 for r in rr if r["src"] == "ik") / max(1, len(rr))
    check("N1: after 0.9 s without a body, the viewer draws from the head-and-hands record (IK)", ik_frac >= 0.95, f"{ik_frac:.2f} of {len(rr)} frames")
    ik_rows = [r for r in rr if r["src"] == "ik"]
    bl2 = best_lag(sent_reload(), ik_rows) if ik_rows else None
    res["fallback"] = {"ik_frac": ik_frac, "lag_ms": bl2[0] if bl2 else None, "pos": bl2[1] if bl2 else None}
    check("N2: the IK body follows the friend's hands (mean 8 cm from where they are)", bl2 is not None and bl2[1]["pos_mean"] <= 0.08, json.dumps(res["fallback"]))
    cmd("b", "startsend")
    t_res = mono_us()
    ok = None
    end = time.time() + 3
    while time.time() < end:
        s = stats()
        if (avatar_of(s, key_b) or {}).get("src") == "snapshot":
            ok = (mono_us() - t_res) / 1000
            break
        time.sleep(0.05)
    check("N3: the body resumes from snapshots within a second of the sender", ok is not None and ok <= 1000, f"{ok} ms")
    time.sleep(1.0)

    # M3: the flag --------------------------------------------------------------------------------------
    cmd("a", "drawing 0")
    time.sleep(2.0)
    s0, sb0 = stats(), stats("b")
    t_off = mono_us(); time.sleep(4.0)
    s1, sb1 = stats(), stats("b")
    d_rx = s1["body_rx"] - s0["body_rx"]
    d_off = s1["body_off"] - s0["body_off"]
    d_sent = sb1["sent_to"].get(key_a, 0) - sb0["sent_to"].get(key_a, 0)
    d_pose = s1["received_pose"] - s0["received_pose"]
    check("M3a: a peer that is not drawing avatars receives zero body datagrams in 4 s", d_rx == 0 and d_off == 0 and d_sent == 0, f"A body_rx +{d_rx}, body_off +{d_off}; B sent_to[A] +{d_sent}")
    check("M3b: it still gets the head-and-hands record (about 20 Hz)", d_pose >= 40, f"+{d_pose} records in 4 s")
    # the counter moves on by more than half the u16 window while A is not drawing (a long pause), then A resumes
    cmd("b", "seqjump 40000")
    time.sleep(0.5)
    cmd("a", "drawing 1")
    t_on = mono_us()
    ok = None
    end = time.time() + 5
    base_rx = stats()["body_rx"]
    while time.time() < end:
        s = stats()
        if s["body_rx"] > base_rx + 2:
            ok = (mono_us() - t_on) / 1000
            break
        time.sleep(0.05)
    check("M3c: flipping it back on resumes the body within 0.5 s, even after the sender's counter moved on by 40,000", ok is not None and ok <= 500, f"{ok} ms")
    res["flag"] = {"off_rx": d_rx, "off_sent": d_sent, "off_pose_records": d_pose, "resume_ms": ok}
    cmd("a", "shot still_after")
    time.sleep(1.0)

    # M3d: backoff while the write is refused (a), then leave and rejoin (b) ----------------------------
    cmd("a", "rejectflags 1")
    cmd("a", "drawing 0")
    time.sleep(0.3)
    n0 = stats()["flag_attempts"]
    time.sleep(12.0)
    n1 = stats()["flag_attempts"]
    check("M3d: a refused flag write is retried with backoff (2 to 6 tries in 12 s, not one a second)", 2 <= n1 - n0 <= 6, f"{n1 - n0} attempts")
    cmd("a", "rejectflags 0")
    cmd("a", "drawing 1")
    ok = wait_for(lambda s: s.get("flag_sent") == 1, 3, "flag confirmed after the refusal ends")
    check("M3d2: once writes work again the flag is confirmed within 3 s", ok is not None, "")
    ok = wait_for(lambda s: (avatar_of(s, key_b) or {}).get("src") == "snapshot", 8, "bodies before leaving")
    base = (stats() or {}).get("body_rx", 0)
    room_id = json.loads(ctl("a", "status", "--json").stdout).get("room")
    r1 = ctl("a", "session", "leave")
    time.sleep(3.0)
    gap0 = (stats() or {}).get("body_rx", 0)
    time.sleep(1.0)
    gap1 = (stats() or {}).get("body_rx", 0)
    check("M3e0: while A is out of the room no bodies reach it", gap1 == gap0, f"body_rx {gap0} -> {gap1}")
    base = gap1
    t_join = time.time()
    r2 = ctl("a", "session", "resume", room_id)
    print("rejoin:", r1.returncode, r1.stdout.strip()[:200], r1.stderr.strip()[:200], "|", r2.returncode, r2.stdout.strip()[:200], r2.stderr.strip()[:1500], flush=True)
    (OUT / "rejoin.txt").write_text(r1.stdout + r1.stderr + "\n----\n" + r2.stdout + r2.stderr)
    for lg in (RT / "a-state").rglob("room.log"):
        shutil.copy(lg, OUT / "a-room.log")
    time.sleep(3.0)
    print("a status:", ctl("a", "status", "--json").stdout[:300], flush=True)
    ok = None
    end = time.time() + 25
    while time.time() < end:
        s = stats()
        if s and (avatar_of(s, key_b) or {}).get("src") == "snapshot" and s["body_rx"] > base + 5:
            ok = time.time() - t_join
            break
        time.sleep(0.2)
    check("M3e: after leaving and rejoining the room the flag reaches the peer again and bodies resume (within 20 s)", ok is not None and ok <= 20, f"{ok} s; flag_sent={(stats() or {}).get('flag_sent')}")
    res["rejoin_s"] = ok
    cmd("a", "quit"); cmd("b", "quit")
    time.sleep(1.5)
    (OUT / "result.json").write_text(json.dumps(res, indent=1))


def sent_reload():
    return Sent(OUT / "b/sent.jsonl")


try:
    main()
except SystemExit as e:
    print("ABORT:", e.code, flush=True)
    checks.append({"name": "run aborted", "pass": False, "detail": str(e.code)})
finally:
    cleanup()
    fails = [c for c in checks if not c["pass"]]
    (OUT / "checks.json").write_text(json.dumps(checks, indent=1))
    print(f"{len(checks)} checks, {len(fails)} failed (fault={a.fault or 'none'}); out={OUT}")
    sys.exit(1 if fails or not checks else 0)
