#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "soundfile"]
# ///
"""The real-time path: the actual `prim voice` process against a PRIVATE PulseAudio server whose virtual
microphone is fed corpus clips in real time, and what reaches the mouth read the way `PrimMouth` reads it.

    live.py --prim PATH_TO_prim --clips vctk-p237,ami-EN2002a-MEE073 --scenario steady [--agc on|off] [--out DIR]

Scenarios (the device side; the voice process is the shipped one):
  steady      10 ms chunks (the pipe delivers what the clock asks for), mono s16 48 kHz: the XR runtime's format
  irregular   chunks of random 1..40 ms, as a network-fed source delivers
  gaps        steady with a 150 ms hole every 2 s (an underrun: nothing is written)
  drift+/-    the feed runs 1 percent fast / slow against the source clock
  rate44100   a source that runs at 44.1 kHz (the file is resampled first)
  stereo      a stereo source (the same samples on both channels)
  load        steady, with busy processes on the cores (the renderer's share of the machine)

Every scenario runs inside whatever scope launched this script (use local-job): the private server, the voice
process and the load generators are its children and are stopped when it ends. No real audio device is opened:
PULSE_SERVER points at the private socket and PIPEWIRE_* is removed from the environment.

Output: one JSON line per clip with the opening statistics, the update rate and the staleness the reader saw.
"""
import argparse, json, os, random, shutil, signal, subprocess, sys, tempfile, threading, time
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common, conditions  # noqa: E402

FRESH_S = 0.150
VIS_LEN = 72


class Reader(threading.Thread):
    """Reads the VIS1 file at 90 Hz the way client/avatar/mouth.gd + PrimMouth.weights() do, and runs expressions.gd's
    one-pole smoothing on what it gets. Records every frame."""

    def __init__(self, path):
        super().__init__(daemon=True)
        self.path, self.stop_flag = path, threading.Event()
        self.rows = []  # (t, seq, live, age_s, opening_after_smoothing, weights[15])

    def run(self):
        cur = np.zeros(15)
        t_prev = time.perf_counter()
        nxt = t_prev
        while not self.stop_flag.is_set():
            now = time.perf_counter()
            dt = now - t_prev
            t_prev = now
            w, seq, live, age = np.zeros(15), -1, False, 9.9
            try:
                with open(self.path, "rb") as f:
                    b = f.read(VIS_LEN)
                    age = time.time() - os.fstat(f.fileno()).st_mtime
                if len(b) == VIS_LEN and b[:4] == b"VIS1":
                    seq = int.from_bytes(b[4:8], "little")
                    live = bool(int.from_bytes(b[8:12], "little") & 1)
                    if live and age <= FRESH_S:
                        w = np.clip(np.frombuffer(b[12:72], dtype="<f4").astype(np.float64), 0, 1)
                        w[~np.isfinite(w)] = 0
            except OSError:
                pass
            if not w.any():
                cur[:] = 0  # expressions.gd resets on an all-zero reading
            else:
                closure = max(w[0], w[1])
                target = w.copy()
                target[2:] *= 1 - closure
                k = np.where(target > cur, 45.0, 35.0)
                cur = cur + (target - cur) * (1 - np.exp(-max(dt, 0) * k))
            self.rows.append((now, seq, live, age, common.mouth_open_nonclosure(cur), w.copy()))
            nxt += 1 / 90
            time.sleep(max(0.0, nxt - time.perf_counter()))


def start_pulse(d, rate, channels, env):
    fifo = d / "mic.fifo"
    cmd = ["pulseaudio", "-n", "--daemonize=no", *(["-vvvv"] if os.environ.get("LIVE_PA_VERBOSE") else []), "--exit-idle-time=-1", f"--log-target=file:{d}/pa.log",
           "-L", f"module-native-protocol-unix socket={d}/pulse.sock auth-anonymous=1",
           "-L", f"module-pipe-source source_name=vmic file={fifo} format=s16le rate={rate} channels={channels}",
           "-L", "module-null-sink sink_name=nul"]
    p = subprocess.Popen(cmd, env=env, preexec_fn=lambda: signal.signal(signal.SIGTERM, signal.SIG_DFL))
    for _ in range(100):
        if (d / "pulse.sock").exists():
            break
        time.sleep(0.1)
    else:
        sys.exit("private pulseaudio did not start; see " + str(d / "pa.log"))
    for _ in range(50):  # the pipe source makes its own fifo
        if fifo.exists():
            break
        time.sleep(0.1)
    return p, fifo


def feed(fifo_w, pcm_s16, rate, channels, scenario, stop):
    """Write int16 samples to the fifo paced by the wall clock (optionally skewed / chunked / with holes)."""
    rng = random.Random(7)
    skew = {"drift+": 1.01, "drift-": 0.99}.get(scenario, 1.0)
    pos, t0, n = 0, time.perf_counter(), len(pcm_s16)
    next_hole = 2.0
    while pos < n and not stop.is_set():
        elapsed = (time.perf_counter() - t0) * skew
        due = int(elapsed * rate)
        if scenario == "irregular":
            step = rng.randint(rate // 1000, rate * 40 // 1000)
            if due - pos < step:
                time.sleep(0.0005)
                continue
            take = step
        else:
            take = due - pos
            if take < rate // 100:
                time.sleep(0.0005)
                continue
        if scenario == "gaps" and elapsed >= next_hole:
            time.sleep(0.15)  # nothing written: the source underruns
            t0 += 0.15 / skew
            next_hole += 2.0
            continue
        chunk = pcm_s16[pos : pos + take]
        if channels == 2:
            chunk = np.repeat(chunk, 2)
        data = chunk.astype("<i2").tobytes()
        deadline = time.perf_counter() + 2.0
        while data and not stop.is_set() and time.perf_counter() < deadline:
            try:
                wrote = os.write(fifo_w, data)
                data = data[wrote:]
            except BlockingIOError:  # nobody is reading the pipe (no capture stream): the samples are lost, like a stalled source
                time.sleep(0.005)
            except BrokenPipeError:
                print("feed: broken pipe", file=sys.stderr)
                return
        pos += take
    print(f"feed: done {pos}/{n} samples in {time.perf_counter() - t0:.2f}s", file=sys.stderr)


def busy(stop_after):
    end = time.time() + stop_after
    x = 0
    while time.time() < end:
        x = (x * 1103515245 + 12345) & 0xFFFFFFFF


def main():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))  # still run the cleanup below
    ap = argparse.ArgumentParser()
    ap.add_argument("--prim", required=True)
    ap.add_argument("--clips", required=True)
    ap.add_argument("--scenario", default="steady")
    ap.add_argument("--agc", choices=["on", "off"], default="on")
    ap.add_argument("--corpus", default=str(common.CORPUS))
    ap.add_argument("--load", type=int, default=6, help="busy processes in the load scenario")
    ap.add_argument("--level", type=float, default=conditions.BASE_LEVEL, help="speech RMS in dBFS fed to the source")
    ap.add_argument("--out", default="")
    ap.add_argument("--dump", default="", help="directory for per-clip recordings (npz of the 90 Hz VIS1 readings, wav of the audio fed)")
    a = ap.parse_args()
    d = Path(tempfile.mkdtemp(prefix="vlive-"))
    (d / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    (d / "run").mkdir(mode=0o700)
    (d / "home").mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PULSE_", "PIPEWIRE_", "XDG_RUNTIME_DIR", "DBUS_", "WAYLAND", "DISPLAY"))}
    env.update(HOME=str(d / "home"), XDG_RUNTIME_DIR=str(d / "run"), PULSE_SERVER=f"unix:{d}/pulse.sock")
    rate = 44100 if a.scenario == "rate44100" else 48000
    channels = 2 if a.scenario == "stereo" else 1
    procs = []
    results = []
    try:
        pa, fifo = start_pulse(d, rate, channels, env)
        procs.append(pa)
        # An audio.json for this private HOME: the AGC on or off (the per-computer settings file, read live).
        cfg = d / "home/.config/prim"  # (setting XDG_*_HOME here makes the pulse server kick the voice client: "protocol error")
        cfg.mkdir(parents=True)
        (cfg / "audio.json").write_text(json.dumps({"agc": a.agc == "on"}))
        vis = d / "voice.visemes"
        # A closed, loopback-only room daemon provides the realtime socket the voice client connects to (nothing is published).
        session = subprocess.Popen([a.prim, "room", "found", "--closed", "--relay", "none", "--state-dir", str(d / "room"), "--socket", str(d / "room.sock"),
                                    "--rt-socket", str(d / "rt.sock")], env=env,
                                   stdout=open(d / "session.log", "wb"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        procs.append(session)
        for _ in range(100):
            if (d / "rt.sock").exists():
                break
            time.sleep(0.1)
        else:
            sys.exit("session: no rt.sock; see session.log")
        fd = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)  # keeps the pipe open across clips
        # The capture stream only counts as open once samples flow: feed silence while the voice client starts.
        warm = threading.Thread(target=feed, args=(fd, np.zeros(rate * 6, dtype="<i2"), rate, channels, "steady", threading.Event()), daemon=True)
        warm.start()
        voice = subprocess.Popen([a.prim, "voice", f"--rt-socket={d}/rt.sock", f"--room-socket={d}/room.sock", f"--visemes={vis}",
                                  f"--levels={d}/voice.levels", "--capture=device", "--input-device=pulseaudio:vmic", "--output=null", f"--stats={d}/stats.json",
                                  f"--audio-state={d}/audio-state.json"], env=env, stderr=open(d / "voice.log", "wb"), stdout=subprocess.DEVNULL)
        procs.append(voice)
        t_voice = time.perf_counter()
        for _ in range(100):
            if vis.exists():
                break
            time.sleep(0.1)
        loaders = []
        if a.scenario == "load":
            import multiprocessing as mp
            loaders = [mp.Process(target=busy, args=(600,), daemon=True) for _ in range(a.load)]
            for p in loaders:
                p.start()
        reader = Reader(vis)
        reader.start()
        warm.join()
        live_rows = [r for r in reader.rows if r[2]]
        startup = dict(first_live_s=(live_rows[0][0] - t_voice) if live_rows else None,
                       first_nonzero_s=next((r[0] - t_voice for r in reader.rows if r[5].any()), None))
        for cid in a.clips.split(","):
            x48 = common.load_clip(cid, a.corpus)
            mask = common.speech_mask(x48)
            y = conditions.q16(conditions.at_level(x48, mask, a.level))
            src = conditions.resample(y, rate) if rate != 48000 else y
            pcm = np.round(src * 32767).astype("<i2")
            pcm = np.concatenate([np.zeros(rate // 2, dtype="<i2"), pcm, np.zeros(rate, dtype="<i2")])  # 0.5 s lead, 1 s tail
            i0 = len(reader.rows)
            t_start = time.perf_counter()
            stop = threading.Event()
            feed(fd, pcm, rate, channels, a.scenario, stop)
            time.sleep(0.6)
            rows = reader.rows[i0:]
            t_end = time.perf_counter()
            # Offline twin: the same chain on the same samples (the evaluator alone), for comparison and latency.
            results.append(analyse(cid, rows, t_start, t_end, mask, y, a))
            if a.dump:  # what lipsync_video.py renders from: reader frames (time from feed start) and the audio as fed
                Path(a.dump).mkdir(parents=True, exist_ok=True)
                np.savez(Path(a.dump) / f"{cid}.npz", t=np.array([r[0] for r in rows]) - t_start, live=np.array([r[2] for r in rows]),
                         age=np.array([r[3] for r in rows]), w=np.stack([r[5] for r in rows]), delay_ms=results[-1].get("delay_ms", -1.0),
                         lead_s=0.5, clip_s=len(y) / 48000)
                sf.write(Path(a.dump) / f"{cid}.fed.wav", np.concatenate([np.zeros(24000, dtype=np.float32), y, np.zeros(48000, dtype=np.float32)]), 48000, subtype="PCM_16")
            results[-1]["startup"] = startup
            print(json.dumps(results[-1]), flush=True)
            time.sleep(1.0)
        reader.stop_flag.set()
        for p in loaders:
            p.terminate()
    finally:
        for p in procs[::-1]:
            if p.poll() is None:
                p.terminate()
        for p in procs:
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
        try:
            os.close(fd)
        except Exception:
            pass
        if a.out:
            Path(a.out).mkdir(parents=True, exist_ok=True)
            for n in ("voice.log", "pa.log", "stats.json", "session.log"):
                if (d / n).exists():
                    shutil.copy(d / n, Path(a.out) / f"{a.scenario}-{a.agc}{a.level:+.0f}-{n}")
            (Path(a.out) / f"{a.scenario}-{a.agc}{a.level:+.0f}.json").write_text(json.dumps(results))
        shutil.rmtree(d, ignore_errors=True)


def analyse(cid, rows, t_start, t_end, mask, y48, a):
    """Statistics over the frames the reader saw while the clip played (plus the 0.5 s lead)."""
    t = np.array([r[0] for r in rows]) - t_start
    seq = np.array([r[1] for r in rows])
    live = np.array([r[2] for r in rows])
    age = np.array([r[3] for r in rows])
    op = np.array([r[4] for r in rows])
    w = np.stack([r[5] for r in rows]) if rows else np.zeros((0, 15))
    # Offline opening for the same samples, per hop, then find the delay that best lines the two up.
    import subprocess as sp
    f = Path(tempfile.mkdtemp(prefix="vl-off-")) / "x.f32"
    y48.astype("<f4").tofile(f)
    ev = os.environ.get("VISEME_EVAL", "")
    off = None
    if ev:
        sp.run([ev, f"{f}:48000:{f}.bin"], check=True, cwd=common.ROOT)
        arr = np.fromfile(f"{f}.bin", dtype="<f4").reshape(-1, 110)
        off = common.prim_smoothed_open(arr[:, 95:])
    shutil.rmtree(f.parent, ignore_errors=True)
    speech_t0 = 0.5  # the clip starts this far into the feed
    res = dict(clip=cid, scenario=a.scenario, agc=a.agc, level=a.level, frames=len(rows), seconds=float(t_end - t_start))
    if len(rows) == 0:
        return res
    # Update rate and gaps while talking: sequence changes per second over the clip, and the longest stretch the file did not change.
    in_clip = (t >= speech_t0) & (t <= speech_t0 + len(y48) / 48000)
    ch = np.r_[False, seq[1:] != seq[:-1]] & in_clip
    tc = t[ch]
    res["updates_per_s"] = float(ch.sum() / max(in_clip.sum() / 90.0, 1e-9))
    res["max_gap_ms"] = float(np.max(np.diff(tc)) * 1000) if len(tc) > 1 else None
    res["stale_frames_in_clip"] = int(((~live | (age > FRESH_S)) & in_clip).sum())
    res["closed_frames_in_clip"] = int((~(w.any(axis=1)) & in_clip).sum())
    res["max_age_ms_in_clip"] = float(age[in_clip].max() * 1000) if in_clip.any() else None
    # Opening statistics over speech hops, mapped to reader frames with the best delay.
    best = None
    if off is not None:
        grid = np.arange(len(off)) * 0.01 + speech_t0
        for delay in np.arange(0.0, 0.5, 0.01):
            live_on_grid = np.interp(grid + delay, t, op)
            c = float(np.corrcoef(live_on_grid, off)[0, 1]) if live_on_grid.std() > 0 and off.std() > 0 else -1
            if best is None or c > best[1]:
                best = (delay, c)
        delay = best[0]
        res["delay_ms"] = float(delay * 1000)
        res["corr_with_offline"] = best[1]
        live_g = np.interp(grid + delay, t, op)
        m = mask[: len(off)]
        for name, o in (("live", live_g), ("offline", off)):
            v = o[: len(m)][m]
            res[name] = dict(frac=float((v > 0.2).mean()), p50=float(np.percentile(v, 50)), p90=float(np.percentile(v, 90)))
    return res


main()
