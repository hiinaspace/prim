#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "opencv-python-headless"]
# ///
"""M1 oracle on the desktop client: the film's sound comes from the theater's two speakers.

  prim-try REF --tool test-m1-speakers.py -- [--fault swap|freeze|lowpass] [--out DIR]

One room client (own `prim room` daemon, headless sway, private null sink recorded with parec) plays a
film whose LEFT channel is white noise and whose right channel is silent. The recording is cut into
phases, each a few seconds:
  facing   spatial, looking at the screen: the left ear must be louder than the right by >= 3 dB
  turned   after `turn 180`: the ears must have swapped (right louder by >= 3 dB)
  left90   after `turn 90` (head turned to its left): right ear louder by >= 3 dB
  right90  after `turn -90`: left ear louder by >= 3 dB (a yaw applied backwards passes 0 and 180 but fails these)
  direct   `audio direct`: the film as plain stereo (left ear only; the reference spectrum)
and the spatial spectrum (both ears' power summed, facing) is compared to direct in 22 third-octave
bands from 100 Hz to 12.7 kHz after removing the median level: every band within BAND dB of the plain
stereo band, and the 3-12 kHz mean within TILT dB of the 0.1-1 kHz mean.

Red-before-green: --fault swap fails `facing`, --fault freeze fails `turned`, --fault lowpass fails
the spectrum, --fault invert fails left90 and right90. (PRIM_MOVIE_FAULT inside the client; the unfaulted run must exit 0.)
Exit 0 when every check passes. Writes OUT/result.json.
"""
import argparse, importlib.util, json, os, subprocess, sys, time, wave
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
BAND_DB, TILT_DB, EAR_DB = 12.0, 3.0, 3.0

spec = importlib.util.spec_from_file_location("p2w", TOOLS / "test-p2-watch.py")
p2w = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p2w)


def make_film(path: Path, seconds: int):
    path.parent.mkdir(parents=True, exist_ok=True)
    (path.parent / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", f"testsrc=size=640x360:rate=30:duration={seconds}",
                    "-f", "lavfi", "-i", f"anoisesrc=color=white:amplitude=0.3:sample_rate=48000:duration={seconds}",
                    "-af", "pan=stereo|c0=c0|c1=0*c0", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "30", "-c:a", "aac", "-b:a", "256k",
                    "-shortest", str(path)], check=True)


def record(sink, prefix, seconds):
    return subprocess.run(["uv", "run", str(TOOLS / "blockclock_audio.py"), "record", sink, prefix, "--seconds", str(seconds)],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=seconds + 60)


def load(prefix):
    with wave.open(prefix + ".wav") as w:
        d = np.frombuffer(w.readframes(w.getnframes()), "<i2").astype(np.float64) / 32768
    return d.reshape(-1, 2)


def db(x):
    return 10 * np.log10(max(float(x), 1e-20))


def ears(pcm):
    """Left and right ear power in dB re full scale, skipping the first half second."""
    p = pcm[24000:]
    return db((p[:, 0] ** 2).mean()), db((p[:, 1] ** 2).mean())


def band_powers(pcm):
    """Welch power in 22 third-octave bands from 99 Hz, summed over both ears."""
    p = pcm[24000:]
    n = 8192
    win = np.hanning(n)
    acc = np.zeros(n // 2 + 1)
    k = 0
    for i in range(0, len(p) - n, n // 2):
        for ear in range(2):
            acc += np.abs(np.fft.rfft(p[i:i + n, ear] * win)) ** 2
        k += 1
    acc /= max(k, 1)
    f = np.fft.rfftfreq(n, 1 / 48000)
    edges = [99.0 * 2 ** (i / 3) for i in range(23)]
    out = []
    for lo, hi in zip(edges[:-1], edges[1:]):
        m = (f >= lo / 2 ** (1 / 6)) & (f < hi / 2 ** (1 / 6))
        out.append(db(acc[m].mean()))
    return np.array(out), edges[:-1]


def spectrum_check(spatial, direct):
    s, edges = band_powers(spatial)
    d, _ = band_powers(direct)
    diff = s - d
    diff = diff - np.median(diff)
    e = np.array(edges)
    tilt = diff[e >= 3000].mean() - diff[e < 1000].mean()
    worst = float(np.abs(diff).max())
    return {"worst_band_db": worst, "tilt_db": float(tilt), "bands_db": [round(float(x), 1) for x in diff],
            "overall_db": float(db((spatial[24000:] ** 2).sum(1).mean()) - db((direct[24000:] ** 2).sum(1).mean())),
            "pass": bool(worst <= BAND_DB and abs(tilt) <= TILT_DB)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fault", choices=["swap", "freeze", "lowpass", "invert"])
    ap.add_argument("--bundle", default=str(ROOT))
    ap.add_argument("--out", default=None)
    ap.add_argument("--display", choices=["sway", "current"], default="sway")
    ap.add_argument("--phase", type=float, default=6.0)
    a = ap.parse_args()
    a.out = a.out or f"/tmp/m1-speakers{'-' + a.fault if a.fault else ''}"
    if a.fault:
        os.environ["PRIM_MOVIE_FAULT"] = a.fault
    os.environ["PRIM_MOVIE_AUDIO"] = "spatial"
    film = Path("/tmp/m1-film-cache/leftnoise-60.mp4")
    if not film.exists():
        make_film(film, 60)
    rig = p2w.Rig(a)
    srv = p2w.Server(film)
    rc, res = 1, {"fault": a.fault}
    try:
        rig.daemon_a()
        rig.client("a", audio=True)
        if not rig.wait_for("client up", lambda: rig.last("a").get("view", {}).get("clock_ready") is not None, 90):
            sys.exit("client did not come up; see " + str(rig.out))
        sink = rig.sinks["a"][0]
        rig.cmd("a", f"load {srv.url()}")
        rig.wait_for("loaded", lambda: rig.last("a").get("state") == "ready", 40)
        rig.cmd("a", "menu off")
        rig.cmd("a", "play")
        rig.wait_for("playing", lambda: not rig.last("a").get("paused", True) and rig.last("a").get("pos", 0) > 3, 30)
        res["movie_stats_facing"] = rig.last("a").get("movie")
        pre = str(rig.out / "a" / "ph-")
        time.sleep(1.0)
        record(sink, pre + "facing", a.phase)
        rig.cmd("a", "turn 180")
        time.sleep(1.5)
        res["movie_stats_turned"] = rig.last("a").get("movie")
        record(sink, pre + "turned", a.phase)
        qd = {}
        for name, deg in (("left90", 90), ("right90", -90)):
            rig.cmd("a", f"turn {deg}")
            time.sleep(1.5)
            record(sink, pre + name, a.phase)
            qd[name] = ears(load(pre + name))
        rig.cmd("a", "turn 0")
        rig.cmd("a", "audio direct")
        time.sleep(2.0)
        res["movie_stats_direct"] = rig.last("a").get("movie")
        record(sink, pre + "direct", a.phase)
        facing, turned, direct = (load(pre + n) for n in ("facing", "turned", "direct"))
        fl, fr = ears(facing)
        tl, tr = ears(turned)
        dl, dr = ears(direct)
        res["facing_left_minus_right_db"] = fl - fr
        res["turned_left_minus_right_db"] = tl - tr
        res["direct_left_minus_right_db"] = dl - dr
        res["facing_ear_dbfs"] = [fl, fr]
        res["direct_ear_dbfs"] = [dl, dr]
        res["left90_left_minus_right_db"] = qd["left90"][0] - qd["left90"][1]
        res["right90_left_minus_right_db"] = qd["right90"][0] - qd["right90"][1]
        res["spatial_active_facing"] = bool((res["movie_stats_facing"] or {}).get("active_spatial"))
        res["checks"] = {
            "recording_is_live": bool(dl > -60),
            "direct_is_left_only": bool(dl - dr > 20),
            "facing_left_louder": bool(fl - fr >= EAR_DB and res["spatial_active_facing"]),
            "turned_ears_swapped": bool(tr - tl >= EAR_DB),
            "left90_right_ear_louder": bool(res["left90_left_minus_right_db"] <= -EAR_DB),
            "right90_left_ear_louder": bool(res["right90_left_minus_right_db"] >= EAR_DB),
        }
        res["spectrum"] = spectrum_check(facing, direct)
        res["checks"]["spectrum_in_band"] = res["spectrum"]["pass"]
        res["pass"] = all(res["checks"].values())
        (rig.out / "result.json").write_text(json.dumps(res, indent=1, default=str))
        brief = {k: v for k, v in res.items() if not k.startswith("movie_stats")}
        brief["spectrum"] = {k: v for k, v in res["spectrum"].items() if k != "bands_db"}
        print(json.dumps(brief, indent=1, default=str))
        print(("PASS" if res["pass"] else "FAIL"), "m1-speakers", a.fault or "")
        rc = 0 if res["pass"] else 1
    finally:
        rig.stop()
    sys.exit(rc)


if __name__ == "__main__":
    main()
