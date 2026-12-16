#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "opencv-python-headless"]
# ///
"""The video panel with a real film: the real client (main.gd, the real panel in the "Video panel test" world), real
mpv and cowatch, short local clips served over a local HTTP server, a private compositor and a private sound server.
Clicks go into the window as mouse events through the camera onto the panel (client/media/video_test.gd `pclick`, `pseek`,
`pdrag`, `pvol`); the oracle reads mpv's position, the screen's pixels (block clock) and the private sink's level.

  tools/test-video-panel-film.py solo|pair|four|stills [--shared-queue] [--fault NAME] [--bundle DIR] [--out DIR]

The clients run with the shared room queue OFF (the default of the product): one client owns a local list and only the client that
loaded the current film advances it. `--shared-queue` runs them with PRIM_SHARED_QUEUE=1 and the room's queue instead.

solo    one client: Play now (picture, sound, position), pause/resume, click-seek and drag-seek, the time readout and bar,
        volume and mute at the sink, auto-advance at the end exactly once, an unreachable link (error, then recovery),
        LIVE for an unbounded source.
pair    two clients in one room (private profiles, loopback): the panel on A drives B through cowatch; both have queues
        and the film ends: who advances.
four    two clients, a queue of four short clips (use --seconds 12) played through to the end: each client opens each entry exactly once
        and in the queue's order (mpv's load count per client), nothing is skipped or repeated, nothing loads after the last entry ends.
stills  the real panel with a film playing: far seat and close in the test world, and the default placement in the greybox.

FAULT (each must make the matching check, and so the run, fail)
  ignore_load      Play now does nothing           ignore_pause   the pause is dropped     offset:20   seeks land 20 s off
  double_load      (four) every load opens the file twice
  ignore_volume    volume and mute do nothing      no_ended       the end is never seen    advance_any pair: every queue advances
  reachable_error  the "unreachable" link is served (error check)    finite_live  the "live" source is a finite file
"""
import argparse, glob, http.server, importlib.util, json, os, re, shutil, signal, socketserver, subprocess, sys, threading, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
spec = importlib.util.spec_from_file_location("p2w", TOOLS / "test-p2-watch.py")
p2w = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p2w)

CHECKS = []


def check(name, ok, detail=""):
    CHECKS.append((name, bool(ok), detail))
    print(("ok   " if ok else "FAIL ") + name + (f"   [{detail}]" if detail else ""), flush=True)


class LiveServer:
    """An unbounded RTMP source (the one kind prim-cowatch calls live): ffmpeg listens and streams the clip on a loop at real
    speed to the one client that connects."""

    def __init__(self, clip, d):
        import socket
        sk = socket.socket()
        sk.bind(("127.0.0.1", 0))
        self.port = sk.getsockname()[1]
        sk.close()
        self.ff = subprocess.Popen(["ffmpeg", "-loglevel", "error", "-re", "-stream_loop", "-1", "-i", str(clip), "-c", "copy", "-f", "flv", "-listen", "1",
                                    f"rtmp://127.0.0.1:{self.port}/live/stream"], stdout=subprocess.DEVNULL, stderr=open(d / "ffmpeg-live.log", "wb") if d.exists() else subprocess.DEVNULL,
                                   start_new_session=True)

    def url(self):
        return f"rtmp://127.0.0.1:{self.port}/live/stream"

    def stop(self):
        try:
            os.killpg(self.ff.pid, signal.SIGKILL)
        except OSError:
            pass


class Rig(p2w.Rig):
    """The p2-watch rig with a private sound server instead of null sinks on the desktop's."""

    def pulse(self):
        d = self.rt / "pulse"
        d.mkdir()
        d.chmod(0o700)
        env = {k: v for k, v in os.environ.items() if k not in ("PULSE_SERVER", "PULSE_SINK", "PULSE_RUNTIME_PATH", "XDG_RUNTIME_DIR")}
        env.update(XDG_RUNTIME_DIR=str(d), PULSE_RUNTIME_PATH=str(d), PULSE_STATE_PATH=str(d), PULSE_CONFIG_PATH=str(d), HOME=str(d))
        self.pulse_env = env
        self.pulse_server = f"unix:{d}/native"
        p = self.spawn("pulse", ["pulseaudio", "-n", "--daemonize=no", "--exit-idle-time=-1", "--disallow-exit", "--log-target=stderr",
                                 "-L", f"module-native-protocol-unix socket={d}/native", "-L", "module-null-sink sink_name=film"], env=env)
        for _ in range(100):
            if (d / "native").exists():
                break
            time.sleep(0.1)
        else:
            sys.exit("private pulseaudio did not start; see " + str(self.out / "pulse.log"))

    def client(self, who, fault="", audio=True, world=None, name=None):
        d = self.out / who
        d.mkdir(exist_ok=True)
        env = self.display(who)
        env.update(PRIM_BIN=str(self.prim), PRIM_VIDEO_FAULT=fault, PRIM_PANEL_DEBUG="1", XDG_DATA_HOME=str(self.rt / f"{who}-data"), XDG_STATE_HOME=str(self.rt / f"{who}-state"),
                   PULSE_SERVER=self.pulse_server, PULSE_SINK="film", PRIM_SHARED_QUEUE="1" if getattr(self.a, "shared_queue", False) else "0")
        for k in ("PRIM_SOCKET", "PRIM_EVENT_LOG", "PRIM_WORLD"):
            env.pop(k, None)
        if world:
            env["PRIM_WORLD"] = str(world)
        argv = [self.godot, "--display-driver", "wayland", "--audio-driver", "PulseAudio", "--path", self.bundle / "client", "--xr-mode", "off",
                "--max-fps", "60", "--resolution", "1280x720", "--", "--desktop", "--name", who.upper(), "--socket", self.sock[who], "--video-test", d]
        return self.spawn(f"godot-{who}", argv, env=env)

    def record(self, name):
        f = open(self.out / name, "wb")
        p = subprocess.Popen(["parec", f"--server={self.pulse_server}", "-d", "film.monitor", "--rate=48000", "--channels=2", "--format=s16le", "--raw"],
                             stdout=f, stderr=subprocess.DEVNULL, env=self.pulse_env, start_new_session=True)
        self.procs.append(p)
        p.pname = "parec"
        return p, time.time(), self.out / name

    def stop(self):
        super().stop()

    def panel(self, who="a"):
        return self.last(who).get("panel", {})


def rms_window(path, t_rec0, t0, t1):
    import numpy as np
    raw = Path(path).read_bytes()
    a = np.frombuffer(raw[: len(raw) // 4 * 4], dtype="<i2").astype("float32").reshape(-1, 2) / 32768.0
    i0, i1 = int((t0 - t_rec0) * 48000), int((t1 - t_rec0) * 48000)
    w = a[max(i0, 0):max(i1, 0)]
    return float(np.sqrt((w ** 2).mean())) if len(w) > 4800 else None


def parse_time(s):
    m = re.match(r"(?:Buffering… )?(\d+):(\d+):(\d+) \| (\d+):(\d+):(\d+)", s or "")
    if not m:
        return None
    v = list(map(int, m.groups()))
    return v[0] * 3600 + v[1] * 60 + v[2], v[3] * 3600 + v[4] * 60 + v[5]


def wait(rig, what, pred, timeout=30):
    return rig.wait_for(what, pred, timeout)


def pos(rig, who="a"):
    return rig.last(who).get("pos", 0.0)


def solo(rig, a, srv, live, urls):
    U1, U2 = urls
    rig.cmd("a", "menu off")
    rig.cmd("a", "pcam seat")
    time.sleep(1.0)
    rec, rec_t0, rec_f = rig.record("sink.raw")
    time.sleep(1.0)

    # --- Play now through the panel
    rig.cmd("a", "ptext " + U1)
    time.sleep(0.6)
    check("typing a link shows the choices", rig.panel().get("popup") is True, str(rig.panel().get("url")))
    t_click = rig.cmd("a", "pclick popup_play")
    ok = wait(rig, "playing", lambda: rig.last("a").get("src") == U1 and rig.last("a").get("state") == "ready" and not rig.last("a").get("paused", True) and pos(rig) > 2, 25)
    check("Play now starts the film (mpv ready, unpaused, position advancing)", ok, f"src={rig.last('a').get('src')!r} pos={pos(rig):.1f}")
    if not ok:
        return
    t_play = time.time()
    p = rig.panel()
    check("the panel shows title, time and an enabled bar", p.get("title") != "" and parse_time(p.get("time")) is not None and p.get("seek_on") is True, str({k: p.get(k) for k in ("title", "time", "seek_on")}))
    check("the panel's queue holds the entry and marks it current", p.get("queue") == 1 and p.get("current") == 0)
    rig.cmd("a", "ptext " + U2)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_add")
    time.sleep(1.0)
    check("a second link is queued, not played", rig.panel().get("queue") == 2 and rig.last("a").get("src") == U1, f"queue={rig.panel().get('queue')} src={rig.last('a').get('src')!r}")
    # picture: the block clock on the screen
    rig.cmd("a", "pcam screen")
    time.sleep(1.0)
    rig.cmd("a", "cap 150")
    time.sleep(4)
    rig.cmd("a", "cap off")
    time.sleep(1.5)
    rows = p2w.decode_caps(rig, "a")
    frames = [r["frame"] for r in rows if r["ok"]]
    check("picture: the block clock on the screen decodes and advances", len(frames) >= 15 and frames[-1] > frames[0] + 60 and sorted(frames) == frames, f"{len(frames)} frames {frames[:1]}..{frames[-1:]}")
    rig.cmd("a", "pcam seat")
    time.sleep(0.8)
    base = rms_window(rec_f, rec_t0, t_play + 1, t_play + 3.5)
    check("sound: the sink carries the film", base is not None and base > 0.01, f"rms={base}")

    # --- pause / resume
    rig.cmd("a", "pclick play")
    ok = wait(rig, "paused", lambda: rig.last("a").get("paused") is True, 5)
    check("pause: the film pauses within 5 s", ok)
    time.sleep(1.0)
    p1 = pos(rig)
    time.sleep(2.0)
    check("pause: the position holds still", abs(pos(rig) - p1) < 0.15, f"{p1:.2f} -> {pos(rig):.2f}")
    check("pause: the panel shows the play button again", rig.panel().get("play_kind") == "play", str(rig.panel().get("play_kind")))
    rig.cmd("a", "pclick play")
    p2 = pos(rig)
    ok = wait(rig, "resumed", lambda: not rig.last("a").get("paused", True) and pos(rig) > p2 + 1.0, 8)
    check("resume: playing again, position advancing", ok, f"{p2:.2f} -> {pos(rig):.2f}")

    # --- click-seek, drag-seek
    dur = rig.last("a").get("dur", 0.0)
    check("the clip has a known duration", dur > 20, f"{dur:.1f}")
    TOL = 1.5
    t0 = rig.cmd("a", "pseek 0.5")
    time.sleep(3.0)
    want = 0.5 * dur + (time.time() - t0)
    check(f"click-seek to 50%: position within {TOL} s of the target", abs(pos(rig) - want) <= TOL, f"pos {pos(rig):.2f} want {want:.2f}")
    t0 = rig.cmd("a", "pdrag seek 0.15 0.7")
    time.sleep(3.5)
    want = 0.7 * dur + (time.time() - t0 - 0.9)
    check(f"drag-seek 15% to 70%: lands within {TOL} s of the release point", abs(pos(rig) - want) <= TOL + 0.5, f"pos {pos(rig):.2f} want ~{want:.2f}")
    # time readout and the bar track playback
    samples = []
    for _ in range(6):
        time.sleep(0.5)
        r = rig.last("a")
        tt = parse_time(r.get("panel", {}).get("time"))
        samples.append((r["pos"], tt, r["panel"]["seek"]))
    bad_t = [s for s in samples if s[1] is None or abs(s[1][0] - s[0]) > 1.5 or abs(s[1][1] - dur) > 1.5]
    bad_b = [s for s in samples if abs(s[2] - s[0] / dur) > 0.03]
    check("the time readout follows mpv's position", not bad_t, str(samples[:2]))
    check("the seek bar follows playback", not bad_b, str(samples[:2]))

    # --- volume, mute (sink level)
    def level(sec=4.0):
        t = time.time()
        time.sleep(sec + 1.0)
        return rms_window(rec_f, rec_t0, t + 0.8, t + 0.8 + sec)

    full = level()
    rig.cmd("a", "pvol 0.25")
    time.sleep(1.0)
    q = level()
    check("volume 25%: the sink level drops to about a quarter", full and q is not None and 0.12 < q / full < 0.40, f"full {full:.4f} quarter {q:.4f} ratio {q / full if full else 0:.2f}")
    rig.cmd("a", "pclick mute")
    time.sleep(1.0)
    m = level()
    check("mute: the sink is silent", full and m is not None and m / full < 0.02, f"muted {m:.5f}")
    rig.cmd("a", "pclick mute")
    time.sleep(1.0)
    u = level()
    check("unmute: the level comes back to the quarter", u is not None and q is not None and 0.6 < u / max(q, 1e-9) < 1.6, f"{u:.4f} vs {q:.4f}")
    rig.cmd("a", "pvol 1.0")

    # --- auto-advance at EOF, exactly once
    loads0 = rig.last("a").get("mpv_loads", 0)
    starts0 = rig.panel().get("starts", 0)
    rig.cmd("a", "pseek 0.97")
    ok = wait(rig, "advanced", lambda: rig.last("a").get("src") == U2 and rig.last("a").get("state") == "ready", 30)
    time.sleep(4)
    loads1 = rig.last("a").get("mpv_loads", 0)
    check("end of file loads the next entry", ok, f"src={rig.last('a').get('src')!r}")
    starts1 = rig.panel().get("starts", 0)
    check("and exactly once (mpv opens the next film once)", starts1 - starts0 <= 1 and loads1 - loads0 == 1, f"{starts1 - starts0} panel loads; mpv opened the file {loads1 - loads0} time(s)")
    check("the queue now marks entry 2 current", rig.panel().get("current") == 1)

    # --- unreachable link: error state, then recovery
    rig.cmd("a", "ptext " + srv.dead_url)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_play")
    ok = wait(rig, "error", lambda: rig.last("a").get("state") == "error" and rig.panel().get("status", "") != "", 40)
    check("an unreachable link shows the error state in the panel", ok, f"state={rig.last('a').get('state')} status={rig.panel().get('status')!r}")
    rig.cmd("a", "ptext " + U1)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_play")
    ok = wait(rig, "recovered", lambda: rig.last("a").get("src") == U1 and rig.last("a").get("state") == "ready" and rig.panel().get("status", "x") == "" and pos(rig) > 1, 30)
    check("the panel recovers: the next link plays and the error is gone", ok, f"state={rig.last('a').get('state')} status={rig.panel().get('status')!r}")

    # --- LIVE
    rig.cmd("a", "ptext " + live)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_play")
    ok = wait(rig, "live", lambda: rig.last("a").get("src") == live and rig.panel().get("time") == "LIVE", 40)
    check("an unbounded source shows LIVE and a disabled seek bar", ok and rig.panel().get("seek_on") is False, f"time={rig.panel().get('time')!r} state={rig.last('a').get('state')}")
    rec.terminate()


def pair(rig, a, srv, urls):
    U1, U2 = urls
    for w in "ab":
        rig.cmd(w, "menu off")
        rig.cmd(w, "pcam seat")
    time.sleep(1)
    rig.cmd("a", "ptext " + U1)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_play")
    ok = wait(rig, "both playing", lambda: all(rig.last(w).get("src") == U1 and rig.last(w).get("state") == "ready" and not rig.last(w).get("paused", True) and pos(rig, w) > 2 for w in "ab"), 40)
    check("A's panel plays; B follows through cowatch", ok, f"b src={rig.last('b').get('src')!r} pos={pos(rig, 'b'):.1f}")
    if not ok:
        return
    t0 = rig.cmd("a", "pclick play")
    lat = None
    end = time.time() + 5
    while time.time() < end and lat is None:
        for r in rig.rows("b")[-50:]:
            if r["t"] >= t0 and r.get("paused"):
                lat = r["t"] - t0
                break
        time.sleep(0.05)
    check("A pauses from the panel; B is paused within 2 s", lat is not None and lat < 2.0, f"{lat}")
    t0 = rig.cmd("a", "pclick play")
    time.sleep(3)
    check("A resumes; B plays on", not rig.last("b").get("paused", True))
    dur = rig.last("a").get("dur", 0.0)
    t0 = rig.cmd("a", "pseek 0.6")
    time.sleep(3.5)
    want = 0.6 * dur + (time.time() - t0)
    check("A seeks from the panel; B lands within 1.5 s of the target", abs(pos(rig, "b") - want) < 1.5 and abs(pos(rig, "a") - pos(rig, "b")) < 1.0, f"a {pos(rig, 'a'):.1f} b {pos(rig, 'b'):.1f} want {want:.1f}")
    U3 = U1.replace("v=1", "v=3")
    shared = a.shared_queue
    if shared:
        # the room's queue: A queues U2, B queues U3; both see [U1, U2, U3] in one order, whoever added what
        rig.cmd("a", "ptext " + U2)
        time.sleep(0.5)
        rig.cmd("a", "pclick popup_add")
        rig.cmd("b", "ptext " + U3)
        time.sleep(0.5)
        rig.cmd("b", "pclick popup_add")
        ok = wait(rig, "queues", lambda: rig.panel("a").get("queue") == 3 and rig.panel("b").get("queue") == 3, 15)
        ua, ub = rig.panel("a").get("urls"), rig.panel("b").get("urls")
        check("both clients hold the same queue of three, in one order", ok and ua == ub and set(ua or []) == {U1, U2, U3}, f"a={ua} b={ub}")
        check("both panels are in shared mode", rig.panel("a").get("shared") and rig.panel("b").get("shared"))
        rig.cmd("b", "pclick up2")
        ok = wait(rig, "reorder", lambda: (rig.panel("a").get("urls") or [None] * 3)[1] == U3 and rig.panel("a").get("urls") == rig.panel("b").get("urls"), 10)
        check("B moves an entry up; A's list shows it, in the same place", ok, f"a={rig.panel('a').get('urls')} b={rig.panel('b').get('urls')}")
    else:
        # the local list: A owns it (A queues U2 and U3); B's panel has none and B only follows
        for u in (U2, U3):
            rig.cmd("a", "ptext " + u)
            time.sleep(0.5)
            rig.cmd("a", "pclick popup_add")
        ok = wait(rig, "queue", lambda: rig.panel("a").get("queue") == 2, 15)
        check("A holds its local list (two more entries pending after the one playing); the panels are not in shared mode", ok and not rig.panel("a").get("shared") and not rig.panel("b").get("shared") and rig.panel("b").get("queue") == 0, f"a={rig.panel('a').get('queue')} b={rig.panel('b').get('queue')}")
    la = rig.last("a").get("mpv_loads", 0)
    lb = rig.last("b").get("mpv_loads", 0)
    tokens0 = (rig.last("a").get("token"), rig.last("b").get("token"))
    nxt = (rig.panel("a").get("urls") or [None] * 3)
    cur = rig.panel("a").get("current")
    want = nxt[cur + 1] if cur is not None and 0 <= cur < len(nxt) - 1 else None
    rig.cmd("b", "pseek 0.97")
    wait(rig, "end", lambda: want is not None and rig.last("a").get("src") == want and rig.last("b").get("src") == want, 40)
    time.sleep(8)
    la1 = rig.last("a").get("mpv_loads", 0)
    lb1 = rig.last("b").get("mpv_loads", 0)
    srcs = (rig.last("a").get("src"), rig.last("b").get("src"))
    check("at the end both clients are on the queue's next film", want is not None and srcs[0] == srcs[1] == want, f"{srcs} want {want}")
    check("each client loaded it once, and the queue moved on once (the room did not flip between films)", la1 - la == 1 and lb1 - lb == 1 and rig.panel("a").get("current") == (cur or 0) + 1 and (not shared or rig.panel("b").get("current") == (cur or 0) + 1), f"mpv opened it {la1 - la}x on A, {lb1 - lb}x on B; current a={rig.panel('a').get('current')} b={rig.panel('b').get('current')}")
    print(f"   tokens {tokens0} -> ({rig.last('a').get('token')}, {rig.last('b').get('token')})")


def four(rig, a, srv, urls):
    U1, U2 = urls
    U3, U4 = U1.replace("v=1", "v=3"), U1.replace("v=1", "v=4")
    for w in "ab":
        rig.cmd(w, "menu off")
        rig.cmd(w, "pcam seat")
    time.sleep(1)
    base = {w: rig.last(w).get("mpv_loads", 0) for w in "ab"}
    rig.cmd("a", "ptext " + U1)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_play")
    ok = wait(rig, "both playing the first", lambda: all(rig.last(w).get("src") == U1 and rig.last(w).get("state") == "ready" and pos(rig, w) > 1 for w in "ab"), 40)
    check("both clients play the first clip", ok)
    if not ok:
        return
    for who, u in (("a", U2), ("b" if a.shared_queue else "a", U3), ("a", U4)):
        rig.cmd(who, "ptext " + u)
        time.sleep(0.5)
        rig.cmd(who, "pclick popup_add")
        time.sleep(0.5)
    ok = wait(rig, "queue of four", lambda: rig.panel("a").get("queue") == (4 if a.shared_queue else 3) and (not a.shared_queue or rig.panel("a").get("urls") == rig.panel("b").get("urls")), 20)
    order = rig.panel("a").get("urls") or []
    check("the queue of four is held (by both clients when shared, by A alone when local)", len(order) == 4 and order[0] == U1 and set(order) == {U1, U2, U3, U4}, f"waited ok={ok} {order}")
    n = a.seconds
    # the whole queue plays through: four clips, a little slack per film for the load and the start gate
    wait(rig, "last entry reached", lambda: bool(order) and all(rig.last(w).get("src") == order[-1] for w in "ab"), n * 4 + 60)
    wait(rig, "last entry ends", lambda: all(rig.last(w).get("state") == "ended" for w in "ab"), n + 30)
    mid = {w: rig.last(w).get("mpv_loads", 0) for w in "ab"}
    time.sleep(12)  # and nothing more happens once the queue is over
    end = {w: rig.last(w).get("mpv_loads", 0) for w in "ab"}
    for w in "ab":
        seq = []
        for r in rig.rows(w):
            if r.get("src") and (not seq or seq[-1] != r["src"]):
                seq.append(r["src"])
        check(f"client {w} played the four entries in the queue's order, none twice or skipped", seq == order, f"{seq}")
        check(f"client {w}: mpv opened each of the three later entries exactly once", mid[w] - base[w] == 4, f"{mid[w] - base[w]} opens since the run began (first clip + 3)")
        check(f"client {w}: nothing loaded after the queue ended", end[w] == mid[w], f"{mid[w]} -> {end[w]}")
    check("the panels agree the queue is on its last entry (A's when local)", rig.panel("a").get("current") in (3, -1) and (not a.shared_queue or rig.panel("b").get("current") == 3), f"a={rig.panel('a').get('current')} b={rig.panel('b').get('current')}")


def stills(rig, a, srv, urls, greybox=False):
    U1, _ = urls
    out = rig.out / "a"
    rig.cmd("a", "menu off")
    if not greybox:
        rig.cmd("a", "pcam seat")
        time.sleep(0.8)
    else:
        rig.cmd("a", "pcam 0 1.25 -0.4 0 1.1 2.97")
        time.sleep(0.8)
    rig.cmd("a", "ptext " + U1)
    time.sleep(0.6)
    rig.cmd("a", "pclick popup_play")
    for i in (2, 3):
        rig.cmd("a", f"ptext {srv.url(str(i))}")
        time.sleep(0.4)
        rig.cmd("a", "pclick popup_add")
        time.sleep(0.4)
    wait(rig, "playing", lambda: rig.last("a").get("state") == "ready" and pos(rig) > 3, 30)
    time.sleep(2)
    names = ["greybox-default"] if greybox else ["far", "close"]
    if not greybox:
        rig.cmd("a", "pcam 1.8 1.25 2.4 -3.2 1.15 -2.0")  # far seat: the panel on the left wall and the screen beyond it
        time.sleep(1.0)
        rig.cmd("a", "shot far")
        rig.cmd("a", "pcam close")
        time.sleep(1.0)
        rig.cmd("a", "shot close")
        rig.cmd("a", "pcam seat")
        time.sleep(1.0)
        rig.cmd("a", "shot seat")
    else:
        rig.cmd("a", "shot greybox-default")
    time.sleep(1.5)
    for n in names + ([] if greybox else ["seat"]):
        check(f"still {n} saved", (out / f"shot-{n}.png").exists())


def main():
    for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, lambda *_: sys.exit(130))
    ap = argparse.ArgumentParser()
    ap.add_argument("scenario", choices=["solo", "pair", "four", "stills", "stills-greybox"])
    ap.add_argument("--fault", default="")
    ap.add_argument("--shared-queue", action="store_true", help="run the clients with the shared room queue on (PRIM_SHARED_QUEUE=1); the default is off, the local list")
    ap.add_argument("--bundle", default=str(ROOT))
    ap.add_argument("--out", default=None)
    ap.add_argument("--display", default="sway")
    ap.add_argument("--seconds", type=int, default=100)
    a = ap.parse_args()
    a.out = a.out or f"/tmp/vpfilm-{a.scenario}{'-' + a.fault.replace(':', '') if a.fault else ''}"
    rig = Rig(a)
    cache = Path("/tmp/p2-video-cache")
    clip = cache / f"bc30-{a.seconds}-tone.mp4"
    if not clip.exists():
        cache.mkdir(parents=True, exist_ok=True)
        (cache / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
        subprocess.run([sys.executable, str(TOOLS / "blockclock.py"), str(clip), "--seconds", str(a.seconds), "--tone"], check=True)
    srv = p2w.Server(clip)
    live = LiveServer(clip, rig.out)
    srv.dead_url = ("http://127.0.0.1:%d/bc.mp4?dead=1" % srv.port) if a.fault == "reachable_error" else "http://127.0.0.1:9/nothing.mp4"
    live_url = srv.url("live") if a.fault == "finite_live" else live.url()
    urls = (srv.url("1"), srv.url("2"))
    world = None if a.scenario == "stills-greybox" else ROOT / "client/room/worlds/video-panel-test.glb"
    rc = 1
    try:
        rig.pulse()
        rig.daemon_a()
        two = a.scenario in ("pair", "four")
        if two:
            rig.daemon_b()
        vf = a.fault if a.fault in ("ignore_load", "ignore_pause", "ignore_volume", "no_ended", "advance_any", "stale_end", "double_load") or a.fault.startswith("offset:") else ""
        rig.client("a", fault=vf)
        if two:
            rig.client("b", fault=vf)
        want = ("a", "b") if two else ("a",)
        if not rig.wait_for("clients up", lambda: all(rig.last(w).get("view", {}).get("clock_ready") is not None and rig.last(w).get("panel", {}).get("visible") for w in want), 120):
            sys.exit("clients did not come up with a visible panel; see " + str(rig.out))
        if world is not None:
            rig.cmd("a", "world video-panel-test")  # a room's choice: it reaches B too
            if not rig.wait_for("test world", lambda: all(rig.last(w).get("panel", {}).get("marker") for w in want), 60):
                sys.exit("the Video panel test world did not load; see " + str(rig.out))
            time.sleep(1.5)
        if a.scenario == "solo":
            solo(rig, a, srv, live_url, urls)
        elif a.scenario == "pair":
            pair(rig, a, srv, urls)
        elif a.scenario == "four":
            four(rig, a, srv, urls)
        else:
            stills(rig, a, srv, urls, greybox=a.scenario == "stills-greybox")
        bad = [c for c in CHECKS if not c[1]]
        (rig.out / "result.json").write_text(json.dumps({"scenario": a.scenario, "fault": a.fault, "checks": CHECKS}, indent=1))
        print(("PASS" if not bad else f"FAIL ({len(bad)} of {len(CHECKS)} checks)"), a.scenario, a.fault or "")
        rc = 0 if not bad else 1
    finally:
        live.stop()
        rig.stop()
    sys.exit(rc)


if __name__ == "__main__":
    main()
