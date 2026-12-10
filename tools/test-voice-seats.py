#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "pillow"]
# ///
"""V1 oracle: voice comes from where the avatar is. Desktop, headless, one run.

  tools/test-voice-seats.py [--product] [--fault flip-azimuth|freeze-listener|invert-yaw|keep-last-pose|seat-shift] [--godot BIN] [--bundle DIR] [--out DIR] [--display sway|current]

Two `prim room` daemons (A founds, B joins; loopback). B's "member" is `prim-bot`, which holds
the head wherever the harness says (--cmd) and logs every pose with a CLOCK_MONOTONIC stamp; B's
`prim voice` sends a 2 kHz tone. A is the viewer: a windowed Godot client (inside a private
headless sway) whose head goes to A's `prim voice` over rt.sock every frame, and A's voice writes
a stereo WAV (its sink, paced like a device). The probe in the client logs where it draws the
avatar (its own camera: local x, unprojected screen x) and saves viewport captures with and
without avatars, so the side on screen comes from pixels.

  A  talker left of the viewer     screen side (capture diff) == louder ear == engine geometry
  B  talker right of the viewer    same, opposite side
  C  viewer yaw 0/180 x6           ears swap each time; head-turn-to-ear latency = time from the
                                   probe setting the yaw (mono_us) to 50% of the level-difference swing
  D  talker walks across           the avatar's crossing of the viewer's centre and the ears' crossing agree
  E  talker posed on the seat      (the seat the voice's table gives that key, recomputed here)
  F  talker stops publishing       the avatar vanishes; ears equal E (+-1 dB); voice counts blocks at the seat
  G  talker resumes                the ears follow the avatar again

--product: the same run, but nothing is started with hand-picked sockets. Each member is a
`prim session` (PRIM_SOCKET, one private state dir), which starts its own room daemon and its own
`prim voice`; the client finds rt.sock beside PRIM_SOCKET, as `prim-try --pair` does. Only what a
test must add goes through a PRIM_BIN wrapper that appends flags to the voices the sessions start
(A: a WAV sink and stats, no microphone; B: a 2 kHz tone) and calls `ctl voice unmute` for B.
Extra check P: while the friend has a pose, A's voice counts blocks at the avatar and none at the seat.

FAULTS (red before green): flip-azimuth (the voice mixes with the left-right sign flipped),
freeze-listener (Godot sends its first head pose forever), invert-yaw (Godot sends the listener's yaw negated: only the quarter turns
C90 see it, since 0 and 180 degrees are their own inverse), keep-last-pose (a stale talker stays where last seen: only H sees it, F
cannot because E posed the friend on the seat first), seat-shift (a pose-less talker is put on the next seat: H and I).
A faulted run must exit non-zero.

Teardown: every process the run starts (and every daemon a `prim session` starts) carries PRIM_HARNESS_TOKEN
and is stopped on exit, failure and SIGINT/SIGTERM by tools/harness_teardown.py; the run's runtime dir is
removed; teardown exits 3 if anything survived. --short runs the product path only as far as the first
screenshot (about 30 s) and --short-fail raises there: the cases tools/test-harness-teardown.py drives.

  C90  quarter turns each way: yaw +90 puts the talker on the right, yaw -90 on the left (derived by hand from the geometry here)
  H    the friend publishes far from the seat (RIGHT), then stops: after the record goes stale they are heard from the seat (E's ears)
  I    (--product) a third member who never published a pose: heard from their table seat; the viewer is turned so it is on the right

Decision for a stale talker (H): the pose expires after 2 s (poses.rs STALE_US, as the avatar does) or when the record is removed,
and the voice then uses the member's table seat. It does not hold the last position.
Outputs: OUT/result.json, OUT/probe.jsonl, OUT/bot.log.jsonl, OUT/a.wav, stills, logs.
"""
import argparse, glob, json, math, os, re, shutil, signal, subprocess, sys, time, wave
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
from pathlib import Path
import numpy as np
sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness_teardown as ht

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["flip-azimuth", "freeze-listener", "invert-yaw", "keep-last-pose", "seat-shift"])
ap.add_argument("--godot", help="the Godot engine binary (else $PRIM_GODOT, the bundle's prim-try.json engine, $PATH)")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
ap.add_argument("--display", default="sway", choices=["sway", "current"])
ap.add_argument("--product", action="store_true",
                help="launch it the way a person does: `prim session` per member (its own daemon and voice), the client attached by PRIM_SOCKET")
ap.add_argument("--offline", action="store_true",
                help="with --product: sessions use no relay, bind 127.0.0.1 and join by explicit peer address (no internet, no LAN: a cluster pod)")
ap.add_argument("--short", action="store_true", help="product path only to the first screenshot (teardown oracle's case)")
ap.add_argument("--short-fail", action="store_true", help="with --short: raise after the first screenshot (teardown oracle's forced failure)")
a = ap.parse_args()
BUNDLE = Path(a.bundle).resolve()
OUT = Path(a.out or f"/tmp/prim-voice-seats-{os.getuid()}").resolve()
shutil.rmtree(OUT, ignore_errors=True)
OUT.mkdir(parents=True)
(OUT / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
rig = ht.Rig("vseat", out_dir=OUT)  # marks everything we start; RT is its private runtime dir (sockets, sway, state)
RT = rig.rt
prim = BUNDLE / "target/debug/prim"
bot = BUNDLE / "target/debug/prim-bot"
FREQ = 2000.0
FREQ_C = 3000.0  # the member who never publishes a pose
THR_DB = 1.5  # an ear difference we call a side
V = (1.0, 1.7, 0.0)  # the viewer's head, facing -Z (yaw 0)
LEFT = (-0.5, 1.7, -2.5)
RIGHT = (2.5, 1.7, -2.5)


VOICE_FAULT = {"flip-azimuth": "--test-flip-azimuth", "keep-last-pose": "--test-keep-last-pose", "seat-shift": "--test-seat-shift"}.get(a.fault, "")
CLIENT_FAULT = {"freeze-listener": "freeze-listener", "invert-yaw": "invert-listener-yaw"}.get(a.fault, "")


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = BUNDLE / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    for c in (BUNDLE / ".local/godot/bin/godot", shutil.which("godot")):
        if c and Path(c).exists():
            return str(c)
    sys.exit("no Godot engine: pass --godot, set PRIM_GODOT, or put godot on PATH")


def spawn(name, argv, env=None):
    return rig.spawn(name, argv, env=env, cwd=BUNDLE)


def wait_line(p, pat, timeout=30):
    end = time.time() + timeout
    rx = re.compile(pat, re.M)
    log = OUT / f"{p.pname}.log"
    while time.time() < end:
        m = rx.search(log.read_text(errors="replace"))
        if m:
            return log.read_text()
        if p.poll() is not None:
            sys.exit(f"{p.pname} exited early rc={p.returncode}; see {log}")
        time.sleep(0.05)
    sys.exit(f"{p.pname}: timed out waiting for {pat!r}")


def mono_us():
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


def cleanup():
    rig.teardown(prim=prim)


# ---- the rig ---------------------------------------------------------------------------------
checks = []


def check(name, ok, detail=""):
    checks.append({"name": name, "pass": bool(ok), "detail": detail})
    print(("PASS " if ok else "FAIL ") + name + ("  -- " + detail if detail else ""), flush=True)
    return ok


def start_rig():
    da, db = RT / "a", RT / "b"
    da.mkdir(); db.mkdir()
    pa = spawn("daemon-a", [prim, "room", "found", "--meta", "vseat", "--socket", da / "room.sock", "--rt-socket", da / "rt.sock",
                            "--state-dir", da / "state", "--relay", "none", "--bind", "127.0.0.1:0"])
    txt = wait_line(pa, r"^ready$")
    key_a = re.search(r"^member (\w+)$", txt, re.M).group(1)
    listen_a = re.search(r"^listen (\S+)$", txt, re.M).group(1)
    tok = subprocess.run([prim, "ctl", "--socket", da / "room.sock", "invite", "--expiry", "1h"], capture_output=True, text=True).stdout.strip().split()[-1]
    pb = spawn("daemon-b", [prim, "room", "join", tok, "--socket", db / "room.sock", "--rt-socket", db / "rt.sock", "--state-dir", db / "state",
                            "--relay", "none", "--bind", "127.0.0.1:0", "--peer-addr", f"{key_a}={listen_a}"])
    txt = wait_line(pb, r"^ready$")
    key_b = re.search(r"^member (\w+)$", txt, re.M).group(1)
    return da, db, key_a, key_b


def start_product():
    """Two `prim session`s the way prim-try --pair starts them. Returns (a_sock, b_sock, key_a, key_b, envs)."""
    real = str(prim)
    wrap = RT / "prim-wrap"
    wrap.write_text(f"""#!/bin/sh
# test shim: the sessions start voices through PRIM_BIN; add the sinks a test needs (the last flag wins)
if [ "$1" = voice ]; then
  case "$(basename "$(dirname "$PRIM_SOCKET")")" in
    a) exec {real} "$@" --capture none --output wav:{OUT}/a.wav --stats {OUT}/voice-a.stats.json $VSEAT_A_EXTRA ;;
    b) exec {real} "$@" --capture tone:{int(FREQ)} --output null --stats {OUT}/voice-b.stats.json ;;
    c) exec {real} "$@" --capture tone:{int(FREQ_C)} --output null --stats {OUT}/voice-c.stats.json ;;
  esac
fi
exec {real} "$@"
""")
    wrap.chmod(0o755)
    envs = {}

    def make_env(n):
        d = RT / n
        d.mkdir()
        e = {k: v for k, v in os.environ.items() if k not in ("PRIM_SOCKET", "PRIM_EVENT_LOG")}
        e.update(PRIM_SOCKET=str(d / "room.sock"), PRIM_BIN=str(wrap), PRIM_SESSION_VOICE_TEST="1", XDG_STATE_HOME=str(RT / f"{n}-state"),
                 XDG_DATA_HOME=str(RT / f"{n}-data"), PRIM_AUDIO_SETTINGS=str(d / "audio.json"), PRIM_NAME=f"vseat-{n}")
        if n == "a" and VOICE_FAULT:
            e["VSEAT_A_EXTRA"] = VOICE_FAULT
        envs[n] = e
        rig.add_session(d / "room.sock", e)

    for n in ("a", "b"):
        make_env(n)
    def peer_addr_of(n):
        """--offline: the member's key and 127.0.0.1 listen address, as `prim room` printed them in the session's room.log."""
        log = RT / f"{n}-state/prim/session/room.log"
        end = time.time() + 20
        while time.time() < end:
            txt = log.read_text(errors="replace") if log.exists() else ""
            k, l = re.search(r"^member (\w+)$", txt, re.M), re.search(r"^listen (127\.\S+)$", txt, re.M)
            if k and l:
                return [f"--peer-addr={k.group(1)}={l.group(1)}"]
            time.sleep(0.2)
        sys.exit(f"{n}: no member/listen line in {log}")

    def ctl(n, *args, timeout=40):
        return subprocess.run([prim, "ctl", "--socket", envs[n]["PRIM_SOCKET"], *args], env=envs[n], text=True, capture_output=True, timeout=timeout)
    def ctl_json(n, *args):
        r = ctl(n, *args)
        try:
            return json.loads(r.stdout)
        except ValueError:
            sys.exit(f"ctl {n} {args}: rc={r.returncode} {r.stdout!r} {r.stderr!r}")
    def wait_open(n):
        end = time.time() + 30
        while time.time() < end:
            r = ctl(n, "status", "--json")
            try:
                st = json.loads(r.stdout)
                if st.get("room") and st.get("lifecycle") == "open":
                    return st
            except ValueError:
                pass
            time.sleep(0.3)
        sys.exit(f"{n}: no open room")
    for n in ("a", "b"):
        ctl_json(n, "session", "ensure")
        ctl_json(n, "session", "voice", "on")
    off = ["--relay=none", "--bind=127.0.0.1:0"] if a.offline else []
    peer = []
    ctl_json("a", "session", "create", "pair", *off)
    if a.offline:
        peer = peer_addr_of("a")
    sta = wait_open("a")
    tok = ctl("a", "invite").stdout.strip()
    ctl_json("b", "session", "join", tok, *off, *peer)
    stb = wait_open("b")
    ctl("b", "voice", "unmute")
    keys = sorted(m["key"] for m in stb["members"])
    me_b = stb.get("self") or stb.get("me") or next((m["key"] for m in stb["members"] if m.get("self")), None)
    key_b = me_b if isinstance(me_b, str) else next(k for k in keys if k not in [m["key"] for m in sta["members"] if m.get("self")])
    key_a = next(k for k in keys if k != key_b)
    (OUT / "status-a.json").write_text(json.dumps(sta, indent=1))
    (OUT / "status-b.json").write_text(json.dumps(stb, indent=1))
    def add_member_c():
        """A third member that never publishes a pose (no client, no bot): session, voice with a 3 kHz tone, joins by invite."""
        make_env("c")
        ctl_json("c", "session", "ensure")
        ctl_json("c", "session", "voice", "on")
        tok2 = ctl("a", "invite").stdout.strip()
        ctl_json("c", "session", "join", tok2, *off, *peer)
        wait_open("c")
        ctl("c", "voice", "unmute")
        end = time.time() + 30
        while time.time() < end:
            st = json.loads(ctl("a", "status", "--json").stdout)
            if len(st["members"]) >= 3:
                (OUT / "status-a3.json").write_text(json.dumps(st, indent=1))
                time.sleep(3.0)  # connected to each other
                return sorted(m["key"] for m in st["members"])
            time.sleep(0.5)
        sys.exit("member c did not appear in the room")

    return envs, key_a, key_b, ctl, add_member_c


def display():
    if a.display == "current":
        return dict(os.environ)
    d = RT / "sway"
    d.mkdir(); d.chmod(0o700)
    (d / "cfg").write_text("default_border none\nfocus_follows_mouse no\n")
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK")}
    env.update(XDG_RUNTIME_DIR=str(d), WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER=os.environ.get("VSEAT_WLR_RENDERER", "gles2"), WLR_HEADLESS_OUTPUTS="1")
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


def cmd(name, line):
    with open(OUT / name, "a") as f:
        f.write(line + "\n")
        f.flush()
        os.fsync(f.fileno())


def probe_rows():
    rows = []
    try:
        for l in open(OUT / "probe.jsonl"):
            try:
                rows.append(json.loads(l))
            except json.JSONDecodeError:
                pass
    except FileNotFoundError:
        pass
    return rows


SLOW = float(os.environ.get("VSEAT_SLOW", "1"))  # stretch the probe waits on a machine that renders slowly (software GL in a pod)
RES = os.environ.get("VSEAT_RES", "1280x720")
GODOT_EXTRA = os.environ.get("VSEAT_GODOT_ARGS", "").split()  # e.g. "--rendering-driver opengl3" in a pod


def wait_probe(pred, timeout, what):
    end = time.time() + timeout * SLOW
    while time.time() < end:
        for r in probe_rows():
            if pred(r):
                return r
        time.sleep(0.05)
    sys.exit(f"timed out waiting for the probe: {what}")


nshot = 0


def shot(name, settle=2.2):
    """Settle, then capture; returns the probe row (geometry from the engine) and the screen side of the diff."""
    global nshot
    time.sleep(settle)
    cmd("cmd.txt", f"shot {name}")
    r = wait_probe(lambda r: r.get("ev") == "shot" and r.get("name") == name, 20, f"shot {name}")
    from PIL import Image
    w = np.asarray(Image.open(OUT / f"{name}.with.png").convert("RGB"), dtype=np.int16)
    wo = np.asarray(Image.open(OUT / f"{name}.without.png").convert("RGB"), dtype=np.int16)
    m = np.abs(w - wo).sum(axis=2) > 30
    npx = int(m.sum())
    side = None
    cx = None
    if npx > 50:
        cx = float(np.nonzero(m)[1].mean())
        side = "left" if cx < w.shape[1] / 2 else "right"
    r["diff_px"], r["diff_cx"], r["diff_side"], r["img_w"] = npx, cx, side, int(w.shape[1])
    return r


# ---- audio -----------------------------------------------------------------------------------
def load_wav(path):
    raw = Path(path).read_bytes()
    i = raw.find(b"data")
    pcm = np.frombuffer(raw[i + 8 : i + 8 + ((len(raw) - i - 8) // 8) * 8], dtype="<f4").reshape(-1, 2)
    return pcm


def ild_series(pcm, freq=None, win_ms=10, hop_ms=1):
    """Level difference left-right in dB at `freq` per hop, and each window's centre sample."""
    freq = freq or FREQ
    n, h = int(48 * win_ms), int(48 * hop_ms)
    k = np.arange(n)
    ref = np.exp(-2j * math.pi * freq * k / 48000.0) * np.hanning(n)
    starts = np.arange(0, len(pcm) - n, h)
    L = np.empty(len(starts))
    R = np.empty(len(starts))
    for c in range(0, len(starts), 20000):
        st = starts[c : c + 20000]
        idx = st[:, None] + k[None, :]
        L[c : c + 20000] = np.abs((pcm[idx, 0] * ref).sum(axis=1))
        R[c : c + 20000] = np.abs((pcm[idx, 1] * ref).sum(axis=1))
    lvl = np.sqrt(L * L + R * R)
    d = 20 * np.log10((L + 1e-9) / (R + 1e-9))
    d[lvl < 1e-4] = np.nan  # no tone
    return starts + n // 2, d


class Audio:
    def __init__(self, pcm, t0_us, freq=None):
        self.t0 = t0_us
        self.centres, self.d = ild_series(pcm, freq)
        self.t = self.t0 + self.centres * 1e6 / 48000.0  # mono_us at each window centre

    def mean_ild(self, t_a_us, t_b_us):
        m = (self.t >= t_a_us) & (self.t <= t_b_us) & ~np.isnan(self.d)
        return float(self.d[m].mean()) if m.any() else float("nan")


def first_cross(t, y, t_from, target, direction, t_to=None):
    """First time after t_from that y crosses `target` going `direction` (+1 up, -1 down)."""
    m = (t >= t_from) & (t <= (t_to or 1e30)) & ~np.isnan(y)
    tt, yy = t[m], y[m]
    for i in range(1, len(yy)):
        if direction > 0 and yy[i - 1] < target <= yy[i]:
            return float(tt[i])
        if direction < 0 and yy[i - 1] > target >= yy[i]:
            return float(tt[i])
    return None


# ---- the run ---------------------------------------------------------------------------------
def main():
    if a.product:
        envs, key_a, key_b, ctl, add_member_c = start_product()
        da, db = Path(envs["a"]["PRIM_SOCKET"]).parent, Path(envs["b"]["PRIM_SOCKET"]).parent
    else:
        da, db, key_a, key_b = start_rig()
    env = display()
    # B: the "friend". The bot is its pose; its voice sends the tone.
    botlog = OUT / "bot.log.jsonl"
    if not a.product:
        spawn("bot", [bot, "--socket", db / "room.sock", "--name", "friend", "--cmd", OUT / "bot-cmd.txt", "--log", botlog])
        cmd("bot-cmd.txt", "hold %g %g %g" % LEFT)
    if a.product:
        spawn("bot", [bot, "--socket", db / "room.sock", "--name", "friend", "--cmd", OUT / "bot-cmd.txt", "--log", botlog])
        cmd("bot-cmd.txt", "hold %g %g %g" % LEFT)
        genv = dict(env)
        genv.update(XDG_DATA_HOME=str(RT / "a-data"), XDG_STATE_HOME=str(RT / "a-state"), PRIM_SOCKET=envs["a"]["PRIM_SOCKET"],
                    PRIM_FAULT=CLIENT_FAULT)
        gargs = ["--desktop", "--name", "viewer", "--voice-test", "main", "--test-dir", OUT]
        va = None
    else:
        spawn("voice-b", [prim, "voice", "--rt-socket", db / "rt.sock", "--room-socket", db / "room.sock", "--capture", f"tone:{int(FREQ)}", "--output", "null",
                          "--stats", OUT / "voice-b.stats.json"])
        # A: the viewer. Voice first (so the listener lease has someone to talk to), then Godot.
        vargs = [prim, "voice", "--rt-socket", da / "rt.sock", "--room-socket", da / "room.sock", "--capture", "none", "--output", f"wav:{OUT / 'a.wav'}",
                 "--stats", OUT / "voice-a.stats.json"]
        if VOICE_FAULT:
            vargs.append(VOICE_FAULT)
        va = spawn("voice-a", vargs)
        genv = dict(env)
        genv.update(XDG_DATA_HOME=str(RT / "a-data"), XDG_STATE_HOME=str(RT / "a-state"), PRIM_FAULT=CLIENT_FAULT)
        genv.pop("PRIM_SOCKET", None)
        gargs = ["--desktop", "--name", "viewer", "--socket", da / "room.sock", "--rt-socket", da / "rt.sock", "--voice-test", "main", "--test-dir", OUT]
    gdt = godot_bin()
    spawn("godot-a", [gdt, "--display-driver", "wayland", "--audio-driver", "Dummy", "--path", BUNDLE / "client", "--xr-mode", "off", "--max-fps", "60",
                      "--resolution", RES, *GODOT_EXTRA, "--", *gargs], env=genv)
    wait_probe(lambda r: r.get("ev") == "ready", 60, "godot ready")
    cmd("cmd.txt", "view %g %g %g 0" % V)
    wait_probe(lambda r: r.get("ev") == "view", 10, "first view")
    # warm up: the avatar is drawn and the voice has the friend
    end = time.time() + 40 * SLOW
    while time.time() < end:
        cmd("cmd.txt", "trace 0.3")
        time.sleep(0.8)
        tr = [r for r in probe_rows() if r.get("ev") == "trace"]
        if tr and tr[-1].get("visible", 0) >= 1:
            break
    else:
        check("the friend's avatar appears", False, "never visible; see godot-a.log")
        return
    time.sleep(2.0)
    if a.short:
        sa = shot("A")
        check("short: the friend's avatar is drawn and the viewer hears the room", sa.get("visible", 0) >= 1, f"visible {sa.get('visible')}")
        if a.short_fail:
            raise RuntimeError("forced failure (--short-fail)")
        return

    # A: left ------------------------------------------------------------------------------
    st_p0 = json.load(open(OUT / "voice-a.stats.json"))
    sa = shot("A")
    # B: right
    cmd("bot-cmd.txt", "hold %g %g %g" % RIGHT)
    sb = shot("B", settle=3.0)
    st_p1 = json.load(open(OUT / "voice-a.stats.json"))
    # C: head turns
    cmd("bot-cmd.txt", "hold %g %g %g" % LEFT)
    cmd("cmd.txt", "view %g %g %g 0" % V)
    time.sleep(3.0)
    turns = []  # (target yaw, mono_us the probe applied it)
    for i in range(6):
        yaw = 180 if i % 2 == 0 else 0
        n0 = len([r for r in probe_rows() if r.get("ev") == "view"])
        cmd("cmd.txt", "view %g %g %g %d" % (*V, yaw))
        r = wait_probe(lambda r, n0=n0: r.get("ev") == "view" and len([x for x in probe_rows() if x.get("ev") == "view"]) > n0, 10, "view applied")
        rows = [x for x in probe_rows() if x.get("ev") == "view"]
        turns.append((yaw, rows[-1]["mono_us"]))
        time.sleep(2.0)
    # C90: quarter turns each way (180 and 0 cannot tell a yaw from its inverse). The talker is at LEFT = (-0.5, -2.5)
    # and the viewer at V = (1, 0): yaw +90 faces -X, so the talker is on the viewer's right; yaw -90 faces +X, so on the left.
    quarter = {}
    for yawq in (90, -90):
        cmd("cmd.txt", "view %g %g %g %d" % (*V, yawq))
        quarter[yawq] = shot(f"Q{yawq}", settle=2.5)
    # D: talker walks across the viewer's centre (viewer yaw 0, at V)
    cmd("cmd.txt", "view %g %g %g 0" % V)
    cmd("bot-cmd.txt", "hold %g %g %g" % LEFT)
    time.sleep(3.0)
    cmd("bot-cmd.txt", "line %g %g %g %g %g %g 2.4" % (*LEFT, *RIGHT))
    cmd("cmd.txt", "trace 4.2")
    t_line = mono_us()
    time.sleep(5.0)
    # E: on the seat
    ks = sorted([key_a, key_b])
    j, n = ks.index(key_b), len(ks)
    beta = -2 * math.pi * j / n
    seat = (1.5 * math.sin(beta), 1.6, -1.5 * math.cos(beta))
    cmd("bot-cmd.txt", "hold %g %g %g" % seat)
    se = shot("E", settle=3.0)
    st_e = json.load(open(OUT / "voice-a.stats.json"))
    # F: the friend stops publishing; no pose -> the seat
    cmd("bot-cmd.txt", "silent")
    time.sleep(4.5)
    sf = shot("F", settle=0.5)
    st_f = json.load(open(OUT / "voice-a.stats.json"))
    time.sleep(1.5)
    st_f2 = json.load(open(OUT / "voice-a.stats.json"))
    # G: the friend is back at left
    cmd("bot-cmd.txt", "resume")
    cmd("bot-cmd.txt", "hold %g %g %g" % LEFT)
    sg = shot("G", settle=3.5)
    # H: the friend publishes far from the seat (RIGHT), then stops. After STALE (2 s) the voice must put them on the seat,
    # not keep them where they were last seen. (E posed the friend on the seat first, so F alone cannot tell.)
    cmd("bot-cmd.txt", "hold %g %g %g" % RIGHT)
    sh1 = shot("H1", settle=3.0)
    st_h1 = json.load(open(OUT / "voice-a.stats.json"))
    cmd("bot-cmd.txt", "silent")
    time.sleep(4.5)
    sh2 = shot("H2", settle=0.5)
    st_h2 = json.load(open(OUT / "voice-a.stats.json"))
    # I: a member who has NEVER published a pose (product mode: a third session with a tone and no client). The viewer stands at
    # the table centre turned so that member's seat is exactly on the right; the seat comes from the table formula below.
    si, seat_c, key_c = None, None, None
    if a.product:
        keys3 = add_member_c()
        key_c = next(k for k in keys3 if k not in (key_a, key_b))
        jc = keys3.index(key_c)
        bc = -2 * math.pi * jc / 3
        seat_c = (1.5 * math.sin(bc), 1.6, -1.5 * math.cos(bc))
        yaw_c = math.degrees(math.atan2(-seat_c[2], seat_c[0]))  # faces so that the seat is at the viewer's right-hand side
        cmd("cmd.txt", "view 0 1.7 0 %g" % yaw_c)
        time.sleep(4.0)
        si = shot("I", settle=1.0)
        st_i = json.load(open(OUT / "voice-a.stats.json"))
    cmd("cmd.txt", "quit")
    time.sleep(1.0)
    st_end = json.load(open(OUT / "voice-a.stats.json"))
    # stop the viewer's voice cleanly so the WAV is finalized
    if a.product:
        ctl("a", "session", "voice", "off")
        time.sleep(2.0)
    else:
        os.killpg(va.pid, signal.SIGTERM)
        va.wait(10)

    # ---- analysis ----
    t0 = st_end["control"]["out_t0_mono_us"] if "control" in st_end else st_e["control"]["out_t0_mono_us"]
    pcm = load_wav(OUT / "a.wav")
    au = Audio(pcm, t0)
    au3 = Audio(pcm, t0, FREQ_C) if a.product else None

    def ear(r, before=1.2, after=0.1):
        return au.mean_ild(r["mono_us"] - before * 1e6, r["mono_us"] + after * 1e6)

    def sgn(x):
        return None if x is None or math.isnan(x) else ("left" if x > 0 else "right")

    ia, ib, ie, ifx, ig = ear(sa), ear(sb), ear(se), ear(sf, 0.4, 0.1), ear(sg)
    for nm, s, i, want in (("A", sa, ia, "left"), ("B", sb, ib, "right")):
        geo = ("left" if s.get("local_x", 0) < 0 else "right") if s.get("visible") else None
        scr = ("left" if s.get("screen_x", 0) < s["img_w"] / 2 else "right") if s.get("visible") and not s.get("behind") else None
        det = f"ear L-R {i:+.1f} dB; capture diff side {s['diff_side']} (centre x {s['diff_cx']}, {s['diff_px']} px); engine local x {s.get('local_x',0):+.2f} m, screen x {s.get('screen_x',0):.0f}/{s['img_w']}"
        check(f"{nm}: talker is on the {want} on screen, in the engine and at the ears", s["diff_side"] == want and geo == want and scr == want and sgn(i) == want and abs(i) > THR_DB, det)
    # C90
    q = {}
    for yawq, want in ((90, "right"), (-90, "left")):
        r = quarter[yawq]
        i = ear(r)
        geo = ("left" if r.get("local_x", 0) < 0 else "right") if r.get("visible") else None
        q[yawq] = (i, geo, want)
    check("C90: a quarter turn each way puts the talker on the right (yaw +90) and the left (yaw -90), engine and ears",
          all(g == w and sgn(i) == w and abs(i) > THR_DB for i, g, w in q.values()),
          "; ".join(f"yaw {y:+d}: ear L-R {i:+.1f} dB, engine side {g}, expected {w}" for y, (i, g, w) in q.items()))
    # P: while the friend has a pose, the voice places them at the avatar
    pa, ps = st_p1["mixer"]["blocks_at_avatar"] - st_p0["mixer"]["blocks_at_avatar"], st_p1["mixer"]["blocks_at_seat"] - st_p0["mixer"]["blocks_at_seat"]
    check("P: with a posed talker the viewer's voice counts blocks at the avatar and none at the seat", pa > 100 and ps == 0,
          f"during A and B: blocks_at_avatar +{pa}, blocks_at_seat +{ps}; pose records seen {st_p1['mixer'].get('pose_records')}")
    # C
    ok_c, lats, det = True, [], []
    for k, (yaw, tv) in enumerate(turns):
        want_after = "right" if yaw == 180 else "left"  # talker at left; behind the viewer after the turn the sides swap
        before = au.mean_ild(tv - 1.2e6, tv - 0.1e6)
        after = au.mean_ild(tv + 1.2e6, tv + 1.9e6)
        swing_ok = (sgn(before) == ("left" if yaw == 180 else "right")) and sgn(after) == want_after and abs(before) > THR_DB and abs(after) > THR_DB
        ok_c &= swing_ok
        mid = (before + after) / 2
        tc = first_cross(au.t, au.d, tv - 0.05e6, mid, -1 if after < before else 1, tv + 1.0e6)
        if tc is not None:
            lats.append((tc - tv) / 1000.0)
        det.append(f"yaw->{yaw}: {before:+.1f}->{after:+.1f} dB, {'%.0f ms' % ((tc - tv) / 1000.0) if tc else 'no crossing'}")
    check("C: turning the listener 180 degrees swaps the ears every time (6 turns)", ok_c and len(lats) == 6, "; ".join(det))
    lat = float(np.median(lats)) if lats else float("nan")
    # D
    tr = [r for r in probe_rows() if r.get("ev") == "trace" and r["mono_us"] >= t_line - 0.1e6 and "local_x" in r]
    tx = np.array([r["mono_us"] for r in tr], float)
    lx = np.array([r["local_x"] for r in tr], float)
    t_av = first_cross(tx, lx, t_line, 0.0, +1)
    # The HRTF is not left-right symmetric (the same 31 degrees gives +3.3 dB one side and -7.6 the other),
    # so "centre" for the ears is the level halfway between the A and B steady values, not 0 dB.
    mid_db = (ia + ib) / 2
    t_ear = first_cross(au.t, au.d, t_line, mid_db, -1, t_line + 4.5e6)
    d_ok = t_av is not None and t_ear is not None and abs(t_av - t_ear) < 0.3e6
    check("D: moving the talker across the viewer swaps the ears when the avatar crosses", d_ok,
          f"ears' centre level {mid_db:+.1f} dB (halfway between A and B); avatar crosses centre at +{(t_av - t_line) / 1e6 if t_av else float('nan'):.2f} s, ears cross at +{(t_ear - t_line) / 1e6 if t_ear else float('nan'):.2f} s")
    # E, F, G
    vis_e = se.get("visible", 0) >= 1
    check("E: talker posed on the seat is heard from that side", vis_e and sgn(ie) == "left" and abs(ie) > THR_DB, f"seat {tuple(round(x, 2) for x in seat)}; ear L-R {ie:+.1f} dB")
    be = lambda s, k: s["mixer"][k]
    blocks_seat = be(st_f2, "blocks_at_seat") - be(st_e, "blocks_at_seat")
    blocks_avatar = be(st_f2, "blocks_at_avatar") - be(st_f, "blocks_at_avatar")
    check("F: a talker with no pose lands on the defined seat (same ears as E, voice counts blocks at the seat, avatar gone)",
          sf.get("visible", 1) == 0 and abs(ifx - ie) < 1.0 and blocks_seat > 50 and blocks_avatar == 0,
          f"ear L-R {ifx:+.1f} dB vs E {ie:+.1f} dB; blocks_at_seat +{blocks_seat}, blocks_at_avatar +{blocks_avatar} while silent; avatars drawn {sf.get('visible')}")
    # H
    ih1, ih2 = ear(sh1), ear(sh2, 0.4, 0.1)
    hs = st_h2["mixer"]["blocks_at_seat"] - st_h1["mixer"]["blocks_at_seat"]
    ha = st_h2["mixer"]["blocks_at_avatar"] - st_h1["mixer"]["blocks_at_avatar"]
    check("H: a talker who published far from the seat and stopped is heard from the seat after the record goes stale, not from where they were",
          sh2.get("visible", 1) == 0 and abs(ih2 - ie) < 1.0 and abs(ih2 - ih1) > 3.0 and hs > 50,
          f"far pose ear L-R {ih1:+.1f} dB; after stopping {ih2:+.1f} dB; seat reference (E) {ie:+.1f} dB; blocks_at_seat +{hs}, blocks_at_avatar +{ha} between the two shots")
    # I
    if a.product:
        ii = au3.mean_ild(si["mono_us"] - 1.2e6, si["mono_us"] + 0.1e6)
        sc = st_i["mixer"]["blocks_at_seat"]
        check("I: a member who never published a pose is heard from their seat (table formula, viewer turned so it is on the right)",
              sgn(ii) == "right" and abs(ii) > THR_DB, f"seat {tuple(round(x, 2) for x in seat_c)} of {len(keys3)}; 3 kHz ear L-R {ii:+.1f} dB (expected right, below 0); blocks_at_seat so far {sc}")
    check("G: the friend resumes and the ears follow the avatar again", sg.get("visible", 0) >= 1 and sgn(ig) == "left" and be(st_end, "blocks_at_avatar") > be(st_f2, "blocks_at_avatar"), f"ear L-R {ig:+.1f} dB")
    print(f"head-turn-to-ear latency (median of {len(lats)} turns, 50% of the ear swing, probe-applied yaw -> WAV sink): {lat:.0f} ms; all: {['%.0f' % x for x in lats]}")
    json.dump({"fault": a.fault, "checks": checks, "latency_ms_median": lat, "latencies_ms": lats,
               "ild_db": {"A": ia, "B": ib, "E": ie, "F": ifx, "G": ig}, "keys": {"viewer": key_a, "friend": key_b}, "seat": seat}, open(OUT / "result.json", "w"), indent=1)


try:
    main()
finally:
    cleanup()
bad = [c for c in checks if not c["pass"]]
print(f"{'RED' if bad else 'GREEN'}: {len(checks) - len(bad)}/{len(checks)} checks pass" + (f" (fault: {a.fault})" if a.fault else ""))
if not (OUT / "result.json").exists():
    json.dump({"fault": a.fault, "checks": checks}, open(OUT / "result.json", "w"), indent=1)
sys.exit(1 if bad or not checks else 0)
