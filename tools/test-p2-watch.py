#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "opencv-python-headless"]
# ///
"""P2 oracles: two Godot room clients (each on its own `prim room` daemon, loopback, no relay) play the
X0 block-clock video on the theater screen through prim-cowatch.

  tools/test-p2-watch.py SCENARIO [--fault NAME] [--bundle DIR] [--out DIR] [--display sway|current]

SCENARIO
  drift      A loads and plays; the frame number read from each rendered screen must agree (< 0.1 s).
  propagate  load / play / pause / seek from either client reach the other within 1 s.
  late       B joins the room mid-play and lands on A's moment.
  eof        a range server resets the connection mid-stream: the clients reload at position and
             never show Finished early.
  screen     one client alone, in the world named by --world: the block clock must be readable on the rendered
             screen (a flat colour fails). --world WORLD.glb picks the room; none means the greybox.
  end        one client alone plays the clip to its end and sits 20 s after it: median frame time after the
             end must be within 20% of the median before playback (frames.jsonl, from `ft on`).
  start      one client alone, over a slow link, on a clip whose first keyframe is about a megabyte: the first audio the mixer
             pulls must not come before the first picture on the screen (captured every 100 ms from before Play).
  av         drift, plus the audio tick recorded at each client's private null sink (reported only).
FAULT (red-before-green: the matching scenario must exit non-zero)
  offset     drift/late: B plays 0.5 s (late: 1.0 s) ahead with the correction off
  droppause  propagate: both clients drop the pause request before it is sent
  truncate   eof: early-EOF handling off (every end of stream counts as finished)
  endstall   end: the client sleeps 40 ms a frame once the film has ended (the shape of the reported stall)
  nogate     start: the client starts the film the moment the room says play, before its first picture
  slowpic    start: the screen shows the video only 3 s after the load (a slow picture path); with the start gate this must pass
  slowpic-nogate  start: the same without the gate; sound runs ahead of the picture, so this must exit non-zero

The tree it runs in (a checkout or an unpacked prim-try bundle) needs target/debug/prim and
libprim_native.so, client/bin/linux with libmpv-zero staged (tools/stage-video.py) and an engine
($PRIM_GODOT, or prim-try.json's). It opens real windows only inside private headless sway instances.
Outputs: OUT/result.json, OUT/{a,b}/state.jsonl, the decoded rows, and the verdict line on stdout.
"""
import argparse, glob, http.server, importlib.util, json, os, re, shutil, signal, socket, socketserver, struct, subprocess, sys, threading, time
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"


def load_mod(name):
    s = importlib.util.spec_from_file_location(name, TOOLS / f"{name}.py")
    m = importlib.util.module_from_spec(s)
    s.loader.exec_module(m)
    return m


# ---- range server with a reset fault ---------------------------------------------------------

class Server:
    """Serves FILE with Range support. With reset_frac, the first `resets` body requests die at that
    fraction of the file (at once for a range that starts beyond it) with a TCP reset, like
    crates/prim/tests/watch.rs's flaky server; mpv's own reconnects absorb the first few."""

    def __init__(self, path: Path, reset_frac=None, resets=1, bps=None):
        self.path, self.size, self.bps = path, path.stat().st_size, bps
        self.cut = int(self.size * reset_frac) if reset_frac else None
        self.resets_total, self.reset_count, self.requests, self.n = resets, 0, [], 0
        srv = self

        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def do_HEAD(self):
                self._serve(head=True)

            def do_GET(self):
                self._serve()

            def _serve(self, head=False):
                lo, hi = 0, srv.size - 1
                m = re.match(r"bytes=(\d*)-(\d*)", self.headers.get("Range", ""))
                part = False
                if m:
                    part = True
                    if m.group(1) == "":
                        lo = max(0, srv.size - int(m.group(2)))
                    else:
                        lo = int(m.group(1))
                        if m.group(2):
                            hi = min(hi, int(m.group(2)))
                # Ranges inside the body die; the last 30% (where this mp4 keeps its index) is served, so
                # the file opens and plays until the buffered part runs out.
                dying = bool(srv.cut) and srv.n < srv.resets_total and lo < srv.size * 0.7
                srv.n += 1 if dying else 0
                srv.requests.append((lo, hi, dying))
                self.send_response(206 if part else 200)
                self.send_header("Content-Type", "video/mp4")
                self.send_header("Accept-Ranges", "bytes")
                self.send_header("Content-Length", str(hi - lo + 1))
                self.send_header("Connection", "close")
                if part:
                    self.send_header("Content-Range", f"bytes {lo}-{hi}/{srv.size}")
                self.end_headers()
                self.close_connection = True
                if head:
                    return
                with open(srv.path, "rb") as f:
                    f.seek(lo)
                    pos = lo
                    try:
                        while pos <= hi:
                            if dying and pos >= srv.cut:
                                # the flaky CDN: the connection dies partway through the promised body
                                time.sleep(0.3)
                                srv.reset_count += 1
                                self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                                self.connection.close()
                                return
                            n = min(65536, hi - pos + 1, (srv.cut - pos) if (dying and pos < srv.cut) else 1 << 30)
                            if srv.bps:
                                n = min(n, 8192)  # a slow link: bytes arrive at bps, so a big keyframe takes seconds
                                time.sleep(n / srv.bps)
                            self.wfile.write(f.read(n))
                            pos += n
                    except (BrokenPipeError, ConnectionResetError):
                        pass

        class S(socketserver.ThreadingMixIn, http.server.HTTPServer):
            daemon_threads = True

        self.httpd = S(("127.0.0.1", 0), H)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def url(self, tag=""):
        return f"http://127.0.0.1:{self.port}/bc.mp4" + (f"?v={tag}" if tag else "")


# ---- processes --------------------------------------------------------------------------------

class Rig:
    def __init__(self, a):
        self.a = a
        self.out = Path(a.out).resolve()
        shutil.rmtree(self.out, ignore_errors=True)
        self.out.mkdir(parents=True)
        (self.out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
        self.procs: list[subprocess.Popen] = []
        self.bundle = Path(a.bundle).resolve()
        self.prim = self.bundle / "target/debug/prim"
        self.godot = self._godot()
        self.sinks: dict[str, str] = {}
        self.rt = Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / f"p2w-{os.getpid()}"
        self.rt.mkdir(parents=True)
        self.rt.chmod(0o700)

    def _godot(self):
        c = os.environ.get("PRIM_GODOT")
        if c and Path(c).exists():
            return c
        m = self.bundle / "prim-try.json"
        if m.exists():
            c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
            if c.exists():
                return str(c)
        for c in (self.bundle / ".local/godot/bin/godot", Path.home() / "code/prim-gw/.local/godot/bin/godot", shutil.which("godot")):
            if c and Path(c).exists():
                return str(c)
        sys.exit("no Godot engine: set PRIM_GODOT")

    def spawn(self, name, argv, env=None, log=None):
        lf = open(self.out / (log or f"{name}.log"), "w")
        p = subprocess.Popen([str(x) for x in argv], env=env or os.environ.copy(), stdout=lf, stderr=subprocess.STDOUT,
                             stdin=subprocess.DEVNULL, start_new_session=True, cwd=self.bundle)
        p.pname = name
        self.procs.append(p)
        return p

    def wait_line(self, p, log, pat, timeout=30):
        end = time.time() + timeout
        rx = re.compile(pat, re.M)
        while time.time() < end:
            txt = (self.out / log).read_text(errors="replace")
            m = rx.search(txt)
            if m:
                return txt
            if p.poll() is not None:
                sys.exit(f"{p.pname} exited early rc={p.returncode}; see {self.out / log}")
            time.sleep(0.05)
        sys.exit(f"{p.pname}: timed out waiting for {pat!r}; see {self.out / log}")

    def daemon_a(self):
        d = self.rt / "a"
        d.mkdir()
        p = self.spawn("daemon-a", [self.prim, "room", "found", "--meta", "p2", "--socket", d / "room.sock", "--rt-socket", d / "rt.sock",
                                    "--state-dir", d / "state", "--relay", "none", "--bind", "127.0.0.1:0"])
        txt = self.wait_line(p, "daemon-a.log", r"^ready$")
        self.key_a = re.search(r"^member (\w+)$", txt, re.M).group(1)
        self.listen_a = re.search(r"^listen (\S+)$", txt, re.M).group(1)
        self.sock = {"a": d / "room.sock"}

    def daemon_b(self):
        d = self.rt / "b"
        d.mkdir()
        r = subprocess.run([self.prim, "ctl", "--socket", self.sock["a"], "invite", "--expiry", "1h"], capture_output=True, text=True)
        tok = r.stdout.strip().split()[-1]
        p = self.spawn("daemon-b", [self.prim, "room", "join", tok, "--socket", d / "room.sock", "--rt-socket", d / "rt.sock",
                                    "--state-dir", d / "state", "--relay", "none", "--bind", "127.0.0.1:0",
                                    "--peer-addr", f"{self.key_a}={self.listen_a}"])
        self.wait_line(p, "daemon-b.log", r"^ready$")
        self.sock["b"] = d / "room.sock"

    def display(self, who):
        if self.a.display == "current":
            return dict(os.environ)
        d = self.rt / f"sway-{who}"
        d.mkdir()
        d.chmod(0o700)
        (d / "cfg").write_text("default_border none\nfocus_follows_mouse no\n")
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK")}
        env.update(XDG_RUNTIME_DIR=str(d), WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER=os.environ.get("P2_WLR_RENDERER", "pixman"),
                   WLR_HEADLESS_OUTPUTS="1")
        p = self.spawn(f"sway-{who}", ["sway", "-c", d / "cfg"], env=env)
        for _ in range(100):
            socks = glob.glob(str(d / "wayland-*[0-9]"))
            if socks:
                break
            time.sleep(0.1)
        else:
            sys.exit(f"sway-{who}: no wayland socket; see {self.out / f'sway-{who}.log'}")
        env["WAYLAND_DISPLAY"] = Path(socks[0]).name
        return env

    def swaymsg(self, who, *args):
        d = self.rt / f"sway-{who}"
        socks = glob.glob(str(d / "sway-ipc.*.sock"))
        env = {**os.environ, "SWAYSOCK": socks[0]}
        return subprocess.run(["swaymsg", *args], env=env, capture_output=True, text=True, timeout=10)

    def throttle(self, who, how):
        """Unfocus/occlude WHO's window. `hidden`: the window's workspace goes off screen, so its
        compositor stops sending frame callbacks (what a covered window or another workspace does
        on S's desktop). `fpsN`: the engine's frame cap drops to N."""
        if how == "hidden":
            r = self.swaymsg(who, "workspace", "number", "2")
            assert r.returncode == 0, r.stderr
        elif how.startswith("fps"):
            self.cmd(who, f"fps {int(how[3:])}")

    def unthrottle(self, who, how):
        if how == "hidden":
            self.swaymsg(who, "workspace", "number", "1")
        elif how.startswith("fps"):
            self.cmd(who, "fps 60")

    def sink(self, who):
        name = f"p2null-{os.getpid()}-{who}"
        mod = subprocess.check_output(["pactl", "load-module", "module-null-sink", f"sink_name={name}",
                                       f"sink_properties=device.description={name}"], text=True).strip()
        self.sinks[who] = (name, mod)
        return name

    def client(self, who, fault="", audio=False):
        d = self.out / who
        d.mkdir(exist_ok=True)
        env = self.display(who)
        env.update(PRIM_BIN=str(self.prim), PRIM_VIDEO_FAULT=fault, XDG_DATA_HOME=str(self.rt / f"{who}-data"),
                   XDG_STATE_HOME=str(self.rt / f"{who}-state"))
        env.pop("PRIM_SOCKET", None)
        env.pop("PRIM_EVENT_LOG", None)
        if getattr(self.a, "world", None):
            env["PRIM_WORLD"] = str(Path(self.a.world).resolve())
        if audio:
            env["PULSE_SINK"] = self.sink(who)
            env.setdefault("PULSE_SERVER", f"unix:/run/user/{os.getuid()}/pulse/native")
        drv = ["--audio-driver", "PulseAudio"] if audio else ["--audio-driver", "Dummy"]
        argv = [self.godot, "--display-driver", "wayland", *drv, "--path", self.bundle / "client", "--xr-mode", "off",
                "--max-fps", "60", "--resolution", "1280x720", "--", "--desktop", "--name", who.upper(),
                "--socket", self.sock[who], "--video-test", d]
        return self.spawn(f"godot-{who}", argv, env=env)

    def cmd(self, who, line):
        with open(self.out / who / "cmd.txt", "a") as f:
            f.write(line + "\n")
            f.flush()
            os.fsync(f.fileno())
        return time.time()

    def rows(self, who):
        out = []
        try:
            for line in open(self.out / who / "state.jsonl"):
                try:
                    out.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
        except FileNotFoundError:
            pass
        return out

    def last(self, who):
        r = self.rows(who)
        return r[-1] if r else {}

    def wait_for(self, what, pred, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if pred():
                return True
            for p in self.procs:
                if p.poll() is not None and p.pname.startswith("godot"):
                    sys.exit(f"{p.pname} died rc={p.returncode}: {(self.out / (p.pname + '.log')).read_text()[-1500:]}")
            time.sleep(0.1)
        print(f"timeout waiting for {what}")
        return False

    def stop(self):
        for who in ("a", "b"):
            if (self.out / who).exists():
                try:
                    self.cmd(who, "quit")
                except OSError:
                    pass
        time.sleep(1.5)
        for p in reversed(self.procs):
            if p.poll() is None:
                try:
                    os.killpg(p.pid, signal.SIGTERM)
                except OSError:
                    pass
        for p in self.procs:
            try:
                p.wait(timeout=8)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)
        for name, mod in self.sinks.values():
            subprocess.run(["pactl", "unload-module", mod], capture_output=True)
        # The daemons start `prim session` helpers of their own that outlive their parent's process
        # group: find every process of ours by the per-run runtime dir on its command line or in
        # its environment, stop it, and check that none is left.
        left = []
        for sig in (signal.SIGTERM, signal.SIGKILL):
            left = self.leftovers()
            for pid in left:
                try:
                    os.kill(pid, sig)
                except OSError:
                    pass
            end = time.time() + 5
            while time.time() < end and self.leftovers():
                time.sleep(0.1)
        left = self.leftovers()
        if left:
            print(f"WARNING: processes of this run still alive: {left}", file=sys.stderr)
        shutil.rmtree(self.rt, ignore_errors=True)

    def leftovers(self):
        """PIDs (not ours) whose command line or environment names this run's runtime dir."""
        needle = str(self.rt).encode()
        me = os.getpid()
        found = []
        for d in Path("/proc").iterdir():
            if not d.name.isdigit() or int(d.name) == me:
                continue
            try:
                blob = (d / "cmdline").read_bytes() + b"\0" + (d / "environ").read_bytes()
            except OSError:
                continue
            if needle in blob:
                found.append(int(d.name))
        return found


# ---- analysis ---------------------------------------------------------------------------------

def decode_caps(rig, who):
    bd = load_mod("blockclock_decode")
    import cv2
    rows = []
    for f in sorted((rig.out / who).glob("cap-*.png")):
        t = int(f.stem.split("-")[1]) / 1000.0
        im = cv2.imread(str(f), cv2.IMREAD_COLOR)
        if im is None:
            continue
        r = bd.decode_image(cv2.cvtColor(im, cv2.COLOR_BGR2RGB))
        rows.append({"eye": "D", "kind": "play", "t_unix": t, "ok": bool(r["ok"]), "frame": r.get("frame") if r["ok"] else None,
                     "w": im.shape[1], "why": r.get("why", "")})
    json.dump(rows, open(rig.out / who / "decoded.json", "w"))
    return rows


def pic(rows, fps=30, t_from=None):
    t = load_mod("x0_timing")
    rs = [r for r in rows if t_from is None or r["t_unix"] >= t_from]
    if sum(1 for r in rs if r["ok"]) < 10:
        return None
    return t.pic_zero(rs, fps, "D")


def interp_pos(rows, t):
    """Position A reported at unix t (linear between its 100 ms rows)."""
    prev = None
    for r in rows:
        if r["t"] >= t:
            if prev is None:
                return r["pos"]
            w = (t - prev["t"]) / max(1e-6, r["t"] - prev["t"])
            return prev["pos"] + (r["pos"] - prev["pos"]) * w
        prev = r
    return rows[-1]["pos"] if rows else None


# ---- scenarios ----------------------------------------------------------------------------------

def both_playing(rig, url, timeout=40):
    t_cmd = rig.cmd("a", f"load {url}")
    ok = rig.wait_for("both loaded", lambda: all(rig.last(w).get("state") == "ready" and rig.last(w).get("src") == url for w in "ab"), timeout)
    return ok, t_cmd


def sc_drift(rig, srv, a, audio=False):
    res = {}
    url = srv.url()
    ok, _ = both_playing(rig, url)
    res["loaded"] = ok
    t_play = rig.cmd("a", "play")
    ok = rig.wait_for("playing", lambda: all(not rig.last(w).get("paused", True) and rig.last(w).get("pos", 0) > 3 for w in "ab"), 30)
    res["playing"] = ok
    for w in "ab":
        rig.cmd(w, "menu off")
    time.sleep(1.0)
    for w in "ab":
        rig.cmd(w, "shot drift")
        rig.cmd(w, "cap 150")
    secs = 28
    time.sleep(secs)
    for w in "ab":
        rig.cmd(w, "cap off")
    time.sleep(1.5)
    pa, pb = (pic(decode_caps(rig, w), t_from=t_play + 4) for w in "ab")
    res["a"], res["b"] = pa, pb
    if pa and pb:
        d = pb["t0_mean"] - pa["t0_mean"]
        res["delta_s"] = d
        res["sem_s"] = (pa["t0_sem"] ** 2 + pb["t0_sem"] ** 2) ** 0.5
        res["pass"] = bool(ok and abs(d) < 0.1)
    else:
        res["pass"] = False
        res["why"] = "too few decoded captures (screen not visible or <60 px wide)"
    return res


def audio_report(rig, pa, pb):
    """Audio zero (the unix time the stream's second 0 reaches the sink) from the tick onsets, with the
    whole-second index of each tick taken from the picture clock (they agree to far better than 0.5 s),
    so an audio start that is late by whole seconds cannot hide as an offset."""
    import numpy as np
    out = {}
    ba = load_mod("blockclock_audio")
    zs = {}
    for w, p in (("a", pa), ("b", pb)):
        try:
            r = ba.ticks(str(rig.out / w / "audio"))
            if not p:
                raise RuntimeError("no picture zero")
            t0 = p["t0_mean"]
            us = np.array([x["unix"] for x in r["ticks"]])
            k = np.round(us - t0)
            sel = (k >= 1) & (k <= 25)
            z = float(np.mean(us[sel] - k[sel]))
            resid = us[sel] - k[sel] - z
            zs[w] = z
            out[f"audio_{w}"] = {"n_ticks": int(len(us)), "first_tick_k": int(k[0]) if len(k) else None, "err_bar_ms": r["err_s"] * 1e3,
                                  "resid_std_ms": float(resid.std() * 1e3), "audio_zero_unix": z}
            out[f"audio_minus_picture_{w}_ms"] = (z - t0) * 1e3
        except Exception as e:
            out[f"audio_{w}"] = repr(e)
    if len(zs) == 2:
        out["audio_delta_b_minus_a_ms"] = (zs["b"] - zs["a"]) * 1e3
    return out


def sc_propagate(rig, srv, a):
    url = srv.url()
    url2 = srv.url("2")
    steps, res = [], {}
    ok, _ = both_playing(rig, url)
    res["loaded"] = ok

    def step(name, who, line, other, pred):
        t0 = rig.cmd(who, line)
        lat = None
        end = time.time() + 4
        while time.time() < end:
            for r in rig.rows(other)[-60:]:
                if r["t"] >= t0 and pred(r, r["t"] - t0):
                    lat = r["t"] - t0
                    break
            if lat is not None:
                break
            time.sleep(0.05)
        steps.append({"step": name, "latency_s": lat, "pass": lat is not None and lat < 1.0})
        time.sleep(1.0)

    step("A play -> B playing", "a", "play", "b", lambda r, dt: not r["paused"])
    step("B pause -> A paused", "b", "pause", "a", lambda r, dt: r["paused"])
    step("B play -> A playing", "b", "play", "a", lambda r, dt: not r["paused"])
    step("A seek 30 -> B near 30", "a", "seekto 30", "b", lambda r, dt: 29.5 <= r["pos"] <= 30 + dt + 1.5)
    step("B seek 12 -> A near 12", "b", "seekto 12", "a", lambda r, dt: 11.5 <= r["pos"] <= 12 + dt + 1.5)
    step("A pause -> B paused", "a", "pause", "b", lambda r, dt: r["paused"])
    step("B load other URL -> A has it", "b", f"load {url2}", "a", lambda r, dt: r["src"] == url2)
    res["steps"] = steps
    res["pass"] = bool(ok and all(s["pass"] for s in steps))
    return res


def sc_late(rig, srv, a):
    url = srv.url()
    rig.cmd("a", f"load {url}")
    rig.wait_for("a loaded", lambda: rig.last("a").get("state") == "ready", 40)
    rig.cmd("a", "play")
    rig.wait_for("a playing", lambda: not rig.last("a").get("paused", True) and rig.last("a").get("pos", 0) > 8, 40)
    time.sleep(6)
    rig.daemon_b()
    t_join = time.time()
    rig.client("b", fault=("offset:1.0" if a.fault == "offset" else ""))
    for w in "ab":
        rig.cmd(w, "menu off")
    time.sleep(0.5)
    for w in "ab":
        rig.cmd(w, "cap 150")

    def b_live():
        r = rig.last("b")
        return r.get("src") == url and r.get("state") == "ready" and not r.get("paused", True)

    ok = rig.wait_for("b live", b_live, 60)
    t_live = time.time()
    time.sleep(12)
    for w in "ab":
        rig.cmd(w, "cap off")
    time.sleep(1.5)
    ra = rig.rows("a")
    after = [r for r in rig.rows("b") if r["t"] >= t_live and r.get("state") == "ready" and not r.get("paused", True)]
    diffs = [r["pos"] - interp_pos(ra, r["t"]) for r in after if interp_pos(ra, r["t"]) is not None]
    first_in = next((r["t"] for r, d in zip(after, diffs) if abs(d) < 0.75), None)
    pa, pb = (pic(decode_caps(rig, w), t_from=t_live + 3) for w in "ab")
    res = {"b_live_after_join_s": t_live - t_join, "state_diff_max_s": max(map(abs, diffs)) if diffs else None,
           "state_diff_median_s": sorted(map(abs, diffs))[len(diffs) // 2] if diffs else None,
           "in_window_after_live_s": (first_in - t_live) if first_in else None, "pixel_a": pa, "pixel_b": pb}
    if pa and pb:
        res["pixel_delta_s"] = pb["t0_mean"] - pa["t0_mean"]
    res["pass"] = bool(ok and diffs and first_in is not None and max(map(abs, diffs[len(diffs) // 3:])) < 0.75
                       and ("pixel_delta_s" in res and abs(res["pixel_delta_s"]) < 0.75))
    return res


def sc_eof(rig, srv, a):
    url = srv.url()
    ok, _ = both_playing(rig, url)
    rig.cmd("a", "play")
    t0 = time.time()
    time.sleep(48)
    early = []
    max_pos = {"a": 0, "b": 0}
    reloads = 0
    for w in "ab":
        for r in rig.rows(w):
            max_pos[w] = max(max_pos[w], r["pos"])
            v = r.get("view") or {}
            reloads = max(reloads, int(v.get("reload_attempts", 0)))
            dur = 60.0
            if (v.get("finished") or r.get("state") == "ended" and v.get("finished")) and r["pos"] < dur - 5:
                early.append({"who": w, "t": r["t"] - t0, "pos": r["pos"]})
    res = {"resets_served": srv.reset_count, "requests": len(srv.requests), "request_log": srv.requests, "max_reload_attempts": reloads, "max_pos": max_pos,
           "shown_finished_early": early[:3]}
    res["pass"] = bool(ok and srv.reset_count >= 1 and reloads >= 1 and not early and all(p > 0.52 * 60 for p in max_pos.values()))
    return res


def sc_screen(rig, srv, a):
    """The screen shows the picture: decode the block clock from crops of the rendered screen."""
    url = srv.url()
    rig.cmd("a", f"load {url}")
    ok = rig.wait_for("loaded", lambda: rig.last("a").get("state") == "ready" and rig.last("a").get("src") == url, 60)
    rig.cmd("a", "play")
    ok = ok and rig.wait_for("playing", lambda: not rig.last("a").get("paused", True) and rig.last("a").get("pos", 0) > 2, 40)
    rig.cmd("a", "menu off")
    time.sleep(1.0)
    rig.cmd("a", "cap 150")
    time.sleep(6)
    rig.cmd("a", "cap off")
    time.sleep(1.5)
    rows = decode_caps(rig, "a")
    good = [r for r in rows if r["ok"]]
    frames = sorted({r["frame"] for r in good})
    res = {"world": a.world or "greybox", "playing": ok, "crops": len(rows), "decoded": len(good), "distinct_frames": len(frames),
           "first_frame": frames[0] if frames else None, "last_frame": frames[-1] if frames else None}
    res["pass"] = bool(ok and len(rows) >= 10 and len(good) >= 0.8 * len(rows) and len(frames) >= 30)
    return res


def sc_start(rig, srv, a):
    """Picture and sound start together. The clip's first frame is a ~1 MB keyframe and the link is slow, so its first picture
    is seconds later than its first audio. The screen is captured every 100 ms from before Play; the audio side is the
    player's own count of frames the mixer has pulled (state.jsonl). Sound before the first picture fails."""
    url = srv.url()
    rig.cmd("a", "menu off")
    rig.cmd("a", "cap 100")
    time.sleep(1.0)
    # Load and Play together, as a room does: the room is already playing when the file opens, so Play reaches the
    # player the moment the file is loaded, long before the megabyte keyframe has crossed the slow link.
    rig.cmd("a", f"load {url}")
    t_play = rig.cmd("a", "play")
    ok = rig.wait_for("playing", lambda: rig.last("a").get("src") == url and not rig.last("a").get("paused", True) and rig.last("a").get("pos", 0) > 4, 90)
    time.sleep(1.0)
    rig.cmd("a", "cap off")
    time.sleep(1.5)
    rows = decode_caps(rig, "a")
    pic_t = next((r["t_unix"] for r in rows if r["ok"] and r["t_unix"] >= t_play), None)
    st = rig.rows("a")
    aud_t = next((r["t"] for r in st if r["t"] >= t_play and any(c > 0 for c in (r.get("audio") or {}).get("consumed", []))), None)
    res = {"playing": ok, "t_play": t_play, "first_picture_s": pic_t and round(pic_t - t_play, 2), "first_audio_s": aud_t and round(aud_t - t_play, 2),
           "audio_minus_picture_s": (round(aud_t - pic_t, 2) if aud_t and pic_t else None), "caps": len(rows), "decoded": sum(1 for r in rows if r["ok"])}
    # Sound starts after the picture, by at least 0.1 s: the capture and the state rows are each 100 ms apart, so a gate that
    # waits for the picture and then plays lands a few hundred ms behind it, and an ungated start (measured: sound 0.1 s
    # ahead, on a clip whose first keyframe takes seconds to arrive) lands before it.
    res["pass"] = bool(ok and pic_t and aud_t and aud_t - pic_t >= 0.1 and pic_t - t_play < 60)
    return res


def _median(xs):
    xs = sorted(xs)
    return xs[len(xs) // 2] if xs else None


def sc_end(rig, srv, a):
    """Frame times before playback, during it, and for 20 s after the film ends."""
    url = srv.url()
    rig.cmd("a", f"load {url}")
    ok = rig.wait_for("loaded", lambda: rig.last("a").get("state") == "ready" and rig.last("a").get("src") == url, 60)
    rig.cmd("a", "menu off")
    time.sleep(1.0)
    rig.cmd("a", "ft on")
    time.sleep(8)
    t_play = rig.cmd("a", "play")
    ended = rig.wait_for("ended", lambda: rig.last("a").get("state") == "ended" or (rig.last("a").get("view") or {}).get("finished"), a.seconds + 40)
    t_end = time.time()
    time.sleep(22)
    rig.cmd("a", "ft off")
    time.sleep(1)
    fr = []
    for line in open(rig.out / "a" / "frames.jsonl"):
        try:
            fr.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    before = [us for t, us in fr if t < t_play]
    during = [us for t, us in fr if t_play + 1 <= t < t_end - 1]
    after = [us for t, us in fr if t_end + 2 <= t < t_end + 22]
    mb, md, ma = _median(before), _median(during), _median(after)
    res = {"loaded": ok, "ended": ended, "frames": {"before": len(before), "during": len(during), "after": len(after)},
           "median_ms": {"before": mb and mb / 1000, "during": md and md / 1000, "after": ma and ma / 1000},
           "p95_after_ms": sorted(after)[int(len(after) * 0.95)] / 1000 if after else None,
           "after_over_before": (ma / mb) if mb and ma else None}
    res["pass"] = bool(ok and ended and mb and ma and len(before) > 100 and len(after) > 100 and ma <= 1.2 * mb)
    return res


def tone_dropouts(rig, who, t0, t1):
    """Dropouts in the steady 600 Hz tone of the block-clock video (made with --tone) at WHO's sink
    between unix t0 and t1: runs where the tone's 2 ms envelope falls below 40% of its median."""
    import numpy as np, wave
    pre = str(rig.out / who / "audio")
    with wave.open(pre + ".wav") as w:
        d = np.frombuffer(w.readframes(w.getnframes()), "<i2").astype(np.float32) / 32768
    x = d.reshape(-1, 2).mean(1)
    ch = np.array(json.load(open(pre + ".json"))["chunks"])
    rate = 48000
    z = float((ch[:, 0] - ch[:, 1] / rate).min())  # unix time of sample 0, to within a chunk
    i0, i1 = int((t0 - z) * rate), int((t1 - z) * rate)
    seg = x[max(0, i0):i1]
    n = len(seg)
    t = np.arange(n) / rate
    win = int(rate * 0.002)
    k = np.ones(win, np.float32) / win
    env = np.sqrt(np.convolve(seg * np.cos(2 * np.pi * 600 * t), k, "same") ** 2 + np.convolve(seg * np.sin(2 * np.pi * 600 * t), k, "same") ** 2)
    env = env[win:-win]
    med = float(np.median(env))
    low = env < 0.4 * med
    runs, small, i = [], [], 0
    while i < len(low):
        if low[i]:
            j = i
            while j < len(low) and low[j]:
                j += 1
            if (j - i) / rate >= 0.010:  # shorter dips are in the control client too, at the same moments (recorder, resampler); a chop is 190 ms or more
                runs.append({"at_s": (i + win) / rate, "ms": (j - i) / rate * 1e3})
            elif (j - i) / rate >= 0.003:
                small.append({"at_s": (i + win) / rate, "ms": (j - i) / rate * 1e3})
            i = j
        else:
            i += 1
    return {"seconds": n / rate, "tone_median": med, "dropouts": len(runs), "dropout_total_ms": sum(r["ms"] for r in runs),
            "longest_ms": max([r["ms"] for r in runs], default=0.0), "first": runs[:5],
            "dips_3_10ms": len(small), "dips_3_10ms_at": [round(r["at_s"], 1) for r in small[:8]]}


def tick_timeline(rig, who, t0, t1):
    """Tick onsets at WHO's sink inside [t0, t1]: how many, the largest deviation of consecutive
    onsets from 1.000 s, and how many seconds have no tick at all."""
    ba = load_mod("blockclock_audio")
    r = ba.ticks(str(rig.out / who / "audio"))
    us = [x["unix"] for x in r["ticks"] if t0 <= x["unix"] <= t1]
    gaps = [b - a for a, b in zip(us, us[1:])]
    missing = sum(max(0, round(g) - 1) for g in gaps)
    return {"ticks": len(us), "max_dev_ms": max([abs(g - round(g)) for g in gaps], default=0.0) * 1e3, "missing": missing}


def cmd_events(rows, t0, t1):
    """(seconds after t0, kind) for each player command the machine issued to this client in [t0, t1]."""
    ev, prev = [], None
    for r in rows:
        if prev is not None and r["t"] >= t0 and r["t"] <= t1:
            for k, v in r["cmds"].items():
                if v > prev.get(k, 0):
                    ev.append((round(r["t"] - t0, 2), k, v - prev.get(k, 0)))
        prev = r["cmds"]
    return ev


def counter_delta(rows, key, t0, t1):
    rs = [r for r in rows if t0 <= r["t"] <= t1]
    if len(rs) < 2:
        return None
    return rs[-1][key] - rs[0][key] if not isinstance(rs[0][key], dict) else {k: rs[-1][key].get(k, 0) - rs[0][key].get(k, 0) for k in rs[-1][key]}


def sc_unfocus(rig, srv, a):
    """A is throttled for --seconds-window s while the film plays: the audio at A's sink must have no
    dropouts, A's underrun counter must stay flat, the machine must send A no seek or speed
    commands, and B (never throttled) is the control."""
    res = {"throttle": a.throttle, "peer": a.peer}
    # With --peer the room's authority is B, the client that is not covered: A follows its seeks
    # and pauses, which reach A while A's frames are stalled.
    drv = "b" if a.peer != "none" else "a"
    t_cmd = rig.cmd(drv, f"load {srv.url()}")
    ok = rig.wait_for("both loaded", lambda: all(rig.last(w).get("state") == "ready" and rig.last(w).get("src") == srv.url() for w in "ab"), 40)
    res["loaded"] = ok
    rig.cmd(drv, "play")
    res["playing"] = rig.wait_for("playing", lambda: all(not rig.last(w).get("paused", True) and rig.last(w).get("pos", 0) > 3 for w in "ab"), 30)
    for w in "ab":
        rig.cmd(w, "menu off")
    time.sleep(4)
    stall = a.throttle.startswith("stall")
    if not stall:
        rig.throttle("a", a.throttle)
    time.sleep(2)
    if a.throttle == "hidden":
        (rig.out / "sway-after-hide.json").write_text(rig.swaymsg("a", "-t", "get_workspaces").stdout + rig.swaymsg("a", "-t", "get_tree").stdout)
    t0 = time.time()
    if stall:
        # Main-thread stalls (the window's frame callbacks withheld): 3 s and 8 s gaps with
        # 60 fps between. stall-a stalls A alone; stall-both stalls both at once.
        who = "ab" if a.throttle == "stall-both" else "a"
        peer_seeks = 0
        for i, gap in enumerate(__import__("itertools").cycle([3000, 8000] if a.peer == "none" else [8000])):
            if time.time() - t0 + gap / 1000 + 6 > a.window:
                break
            for w in who:
                rig.cmd(w, f"stall {gap}")
            if a.peer == "seek":
                time.sleep(1.0)
                rig.cmd("b", "seekby 8" if i % 2 == 0 else "seekby -5")
                peer_seeks += 1
                time.sleep(gap / 1000 - 1.0 + 6)
            elif a.peer == "pause":
                time.sleep(1.0)
                rig.cmd("b", "pause")
                time.sleep(3.0)
                rig.cmd("b", "play")
                time.sleep(gap / 1000 - 4.0 + 6)
            else:
                time.sleep(gap / 1000 + 4)
        res["peer_seeks"] = peer_seeks
        time.sleep(max(0, a.window - (time.time() - t0)))
    else:
        time.sleep(a.window)
    t1 = time.time()
    if not stall:
        rig.unthrottle("a", a.throttle)
    time.sleep(1.5)
    for w in "ab":
        rig.cmd(w, "menu on")
    res["_win"] = (t0, t1)
    res["pass"] = False  # decided in unfocus_analyze once the recorders have finished
    return res


def unfocus_analyze(rig, res):
    t0, t1 = res.pop("_win")
    out = {}
    for w in "ab":
        rows = rig.rows(w)
        out[w] = {"frames": counter_delta(rows, "frames", t0, t1), "cmds": counter_delta(rows, "cmds", t0, t1),
                  "underruns": counter_delta([{**r, "u": r["audio"]["underruns"]} for r in rows], "u", t0, t1),
                  "pulls": counter_delta([{**r, "p": sum(r["audio"]["pulls"])} for r in rows], "p", t0, t1),
                  "events": [e for e in cmd_events(rows, t0, t1) if e[1] != "set_speed"][:20],
                  "tone": tone_dropouts(rig, w, t0 + 1, t1 - 1), "ticks": tick_timeline(rig, w, t0 + 1, t1 - 1)}
    res.update(out)
    res["small_dips_3_10ms"] = {w: out[w]["tone"]["dips_3_10ms"] for w in "ab"}  # test (a) beside control (b)
    good = True
    for w in ("a", "b") if res["throttle"].startswith("stall") else ("a",):
        cw = out[w]["cmds"] or {}
        good = good and (out[w]["tone"]["dropouts"] == 0 and out[w]["underruns"] == 0 and out[w]["ticks"]["missing"] == 0
                         and out[w]["ticks"]["max_dev_ms"] < 60 and not any(cw.get(k, 0) for k in ("seek", "load")))
    if res["peer"] != "none":
        # A follows the peer's seeks and pauses: at most one seek of its own per peer seek, none for a
        # pause; it ends in step with B; and no holes in its sound beyond the seeks themselves
        # (a paused room is silent, so holes are only judged for seeks).
        ra, rb = rig.rows("a"), rig.rows("b")
        seeks_a = (out["a"]["cmds"] or {}).get("seek", 0)
        tail = [r for r in ra if r["t"] >= t1 - 3]
        drift_end = max((abs((r["view"] or {}).get("drift_s") or 0.0) for r in tail), default=9.0)
        pa, pb = ra[-1]["pos"], min(rb, key=lambda r: abs(r["t"] - ra[-1]["t"]))["pos"]
        res["peer_check"] = {"seeks_a": seeks_a, "peer_seeks": res.get("peer_seeks", 0), "holes_a": out["a"]["tone"]["dropouts"],
                             "drift_end_s": drift_end, "pos_a_minus_b_s": pa - pb}
        allowed = res.get("peer_seeks", 0) if res["peer"] == "seek" else 0
        good = (out["a"]["underruns"] == 0 and seeks_a <= allowed and drift_end < 0.15 and abs(pa - pb) < 0.25
                and (res["peer"] == "pause" or out["a"]["tone"]["dropouts"] <= seeks_a))
    res["pass"] = bool(res["loaded"] and res["playing"] and good)
    return res


def main():
    # `timeout`, Ctrl-C and a closed terminal must still run the cleanup in `finally`.
    for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, lambda *_: sys.exit(130))
    ap = argparse.ArgumentParser()
    ap.add_argument("scenario", choices=["drift", "propagate", "late", "eof", "av", "unfocus", "covered", "screen", "end", "start"])
    ap.add_argument("--throttle", default="hidden", help="unfocus: hidden (window on an off-screen workspace) or fpsN (engine frame cap N)")
    ap.add_argument("--peer", choices=["none", "seek", "pause"], default="none", help="unfocus, stall-a: B (the authority) seeks or pauses while A is stalled")
    ap.add_argument("--window", type=int, default=60, help="unfocus: seconds throttled")
    ap.add_argument("--fault", choices=["offset", "droppause", "truncate", "nocorrect", "stale", "endstall", "nogate", "slowpic", "slowpic-nogate"])
    ap.add_argument("--world", help="screen/end: a PRIM_world .glb to load instead of the greybox")
    ap.add_argument("--bundle", default=str(ROOT))
    ap.add_argument("--out", default=None)
    ap.add_argument("--display", choices=["sway", "current"], default="sway")
    ap.add_argument("--video", help="block-clock mp4 (default: generated into OUT/../bc30.mp4)")
    ap.add_argument("--seconds", type=int, default=60)
    ap.add_argument("--video-late", type=float, default=0.0, help="start: the clip's picture starts this many seconds after its sound")
    ap.add_argument("--bps", type=int, default=250000, help="start: link speed in bytes per second")
    ap.add_argument("--resets", type=int, default=40, help="eof: how many responses crossing the cut are reset (mpv's own reconnect absorbs the first few)")
    a = ap.parse_args()
    if a.scenario == "covered":  # the window is covered: the old name was `unfocus`
        a.scenario = "unfocus"
    a.out = a.out or f"/tmp/p2w-{a.scenario}{'-' + a.fault if a.fault else ''}"
    rig = Rig(a)
    if a.scenario == "unfocus":
        a.seconds = max(a.seconds, a.window + 40)
    video = Path(a.video) if a.video else Path(f"/tmp/p2-video-cache/bc30-{a.seconds}{'-tone' if a.scenario == 'unfocus' else ''}{'-heavy' if a.scenario == 'start' else ''}{('-late%g' % a.video_late) if a.video_late else ''}.mp4")
    if not video.exists():
        video.parent.mkdir(parents=True, exist_ok=True)
        (video.parent / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
        subprocess.run([sys.executable, str(TOOLS / "blockclock.py"), str(video), "--seconds", str(a.seconds)] + (["--tone"] if a.scenario == "unfocus" else []) + (["--heavy-first", "--tone"] + (["--video-late", str(a.video_late)] if a.video_late else []) if a.scenario == "start" else []), check=True)
    srv = Server(video, reset_frac=0.5 if a.scenario == "eof" else None, resets=a.resets, bps=a.bps if a.scenario == "start" else None)
    rc = 1
    rec = []
    try:
        rig.daemon_a()
        if a.scenario not in ("late", "screen", "end", "start"):
            rig.daemon_b()
        fault_a = ""
        fault_b = ""
        if a.fault == "offset" and a.scenario in ("drift", "av"):
            fault_b = "offset:0.5"
        if a.fault == "nocorrect" and a.scenario == "unfocus":
            fault_a = "no_correction"
        if a.fault == "stale" and a.scenario == "unfocus":
            fault_a = "stale_sample"
        if a.fault == "nogate":
            fault_a = "no_start_gate"
        if a.fault in ("slowpic", "slowpic-nogate"):
            fault_a = "late_picture:3" + (",no_start_gate" if a.fault == "slowpic-nogate" else "")
        if a.fault == "droppause":
            fault_a = fault_b = "ignore_pause"
        if a.fault == "endstall":
            fault_a = "end_stall"
        if a.fault == "truncate":
            fault_a = fault_b = "truncate_off"
        audio = a.scenario in ("av", "unfocus")
        rig.client("a", fault=fault_a, audio=audio)
        if a.scenario not in ("late", "screen", "end", "start"):
            rig.client("b", fault=fault_b, audio=audio)
        want = ("a",) if a.scenario in ("late", "screen", "end", "start") else ("a", "b")
        if not rig.wait_for("clients up", lambda: all(rig.last(w).get("view", {}).get("clock_ready") is not None for w in want), 90):
            sys.exit("clients did not come up; see " + str(rig.out))
        if audio:
            for w in "ab":
                name = rig.sinks[w][0]
                rec.append(subprocess.Popen(["uv", "run", str(TOOLS / "blockclock_audio.py"), "record", name, str(rig.out / w / "audio"), "--parent", str(os.getpid())],
                                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            time.sleep(2)
        res = {"drift": sc_drift, "av": lambda r, s, x: sc_drift(r, s, x, audio=True), "propagate": sc_propagate,
               "late": sc_late, "screen": sc_screen, "start": sc_start, "end": sc_end, "eof": sc_eof, "unfocus": sc_unfocus}[a.scenario](rig, srv, a)
        for r in rec:
            r.send_signal(signal.SIGTERM)
        for r in rec:
            try:
                r.wait(timeout=20)
            except subprocess.TimeoutExpired:
                r.kill()
        if a.scenario == "av":
            res.update(audio_report(rig, res.get("a"), res.get("b")))
        if a.scenario == "unfocus":
            res = unfocus_analyze(rig, res)
        res["scenario"], res["fault"] = a.scenario, a.fault
        (rig.out / "result.json").write_text(json.dumps(res, indent=1, default=str))
        brief = {k: v for k, v in res.items() if k not in ("pixel_a", "pixel_b", "steps") and (a.scenario == "unfocus" or k not in ("a", "b"))}
        print(json.dumps(brief, indent=1, default=str))
        for s in res.get("steps", []):
            print("  ", s)
        print(("PASS" if res["pass"] else "FAIL"), a.scenario, a.fault or "")
        rc = 0 if res["pass"] else 1
    finally:
        for r in rec:
            if r.poll() is None:
                r.kill()
        rig.stop()
    sys.exit(rc)


if __name__ == "__main__":
    main()
