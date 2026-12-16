#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "soundfile"]
# ///
"""Lip sync video: an avatar's mouth driven by what `prim voice` published for a corpus clip, with the clip's audio.

  lipsync_video.py weights DUMP/CLIP.npz --out W.f32 [--fps 60] [--latency-ms N]   per-video-frame weights from live.py --dump readings
  lipsync_video.py render --bundle DIR --weights W.f32 --avatar alicia|PATH --out DIR [--table reference] [--caption T] [--gpu]
  lipsync_video.py mux AVI WAV OUT.mp4                      H.264 yuv420p + AAC
  lipsync_video.py side OUT.mp4 A.mp4 B.mp4 [C.mp4]         centre 1280x1080 crops side by side (caption stays inside), audio of the first
  lipsync_video.py sync DUMP/CLIP.npz LOG.json VIDEO.mp4    audio onset to first mouth opening: from the render log and from the pixels

The renderer is the windowed Godot client project (the committed avatar/lipsync_video.gd) in a private headless sway, Movie Maker at a
fixed frame rate, so frames are exact whatever the render speed. The avatar path is only ever read (PRIM_AVATAR-style folder or .vrm);
nothing of it is copied. With --gpu the renderer is the real GPU through a private compositor (no XR, no sound server, no session).
Weights are shifted EARLIER by the chain's measured latency (live.py's best-correlation delay) so the picture is in sync with the audio;
`sync` reports the offset left over and the uncompensated one.
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def cmd_weights(a):
    d = np.load(a.npz)
    t, w = d["t"], d["w"]
    lat = (a.latency_ms if a.latency_ms is not None else float(d["delay_ms"])) / 1000.0
    n = int((float(d["lead_s"]) + float(d["clip_s"]) + 1.0) * a.fps)
    k = np.arange(n) / a.fps + lat  # the reading taken `lat` later is what the audio at video time k/fps produced
    idx = np.clip(np.searchsorted(t, k, side="right") - 1, 0, len(t) - 1)
    out = w[idx].astype("<f4")
    out[k < t[0]] = 0
    out.tofile(a.out)
    print(f"frames {n}, latency {lat * 1000:.0f} ms, wrote {a.out}")


def die_with(parent):
    import ctypes
    def f():
        ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)
        if os.getppid() != parent:
            os._exit(1)
    return f


def cmd_render(a):
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
    bundle = Path(a.bundle).resolve()
    godot = str(Path(json.loads((bundle / "prim-try.json").read_text())["engine"]) / "bin/godot")
    rt = Path(tempfile.mkdtemp(prefix="lipsync-rt-"))
    parent = os.getpid()
    procs = []
    try:
        proj = rt / "proj"
        shutil.copytree(ROOT / "client", proj, ignore=shutil.ignore_patterns(".godot", "bin"))
        os.symlink(bundle / "client/bin", proj / "bin")
        (proj / "override.cfg").write_text("[display]\nwindow/size/viewport_width=1920\nwindow/size/viewport_height=1080\n")  # Movie Maker takes its size from here
        for d in ("home", "cfg", "data", "state", "cache", "run"):
            (rt / d).mkdir()
        (rt / "run").chmod(0o700)
        e = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "TZ", "FONTCONFIG_FILE", "FONTCONFIG_PATH", "LD_LIBRARY_PATH") if k in os.environ}
        e.update(HOME=str(rt / "home"), XDG_CONFIG_HOME=str(rt / "cfg"), XDG_DATA_HOME=str(rt / "data"), XDG_STATE_HOME=str(rt / "state"),
                 XDG_CACHE_HOME=str(rt / "cache"), XDG_RUNTIME_DIR=str(rt / "run"), DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/no-bus",
                 PULSE_SERVER="unix:/nonexistent-lipsync", ALSA_CONFIG_PATH=str(rt / "none.conf"), XR_RUNTIME_JSON="/nonexistent")
        (rt / "none.conf").write_text("pcm.!default { type null }\nctl.!default { type null }\n")
        if a.gpu:
            for k in ("__NV_PRIME_RENDER_OFFLOAD", "VK_ICD_FILENAMES", "VK_DRIVER_FILES"):
                if k in os.environ:
                    e[k] = os.environ[k]
        else:
            e.update(VK_DRIVER_FILES=f"{a.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json", VK_LOADER_LAYERS_DISABLE="~implicit~", LIBGL_ALWAYS_SOFTWARE="1")
        subprocess.run([godot, "--headless", "--path", str(proj), "--import"], env=e, capture_output=True, timeout=600, stdin=subprocess.DEVNULL,
                       preexec_fn=die_with(parent))
        (rt / "sway.cfg").write_text("output * mode 1920x1080@60Hz\ndefault_border none\nfocus_follows_mouse no\n")
        se = dict(e)
        se.update(WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_HEADLESS_OUTPUTS="1", WLR_NO_HARDWARE_CURSORS="1",
                  WLR_RENDERER="gles2" if a.gpu else "pixman")
        if a.gpu:
            se["WLR_RENDER_DRM_DEVICE"] = a.render_node
        sway = subprocess.Popen(["sway", "-c", str(rt / "sway.cfg")], env=se, stdout=open(out / "sway.log", "w"), stderr=subprocess.STDOUT,
                                stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=die_with(parent))
        procs.append(sway)
        for _ in range(100):
            socks = glob.glob(str(rt / "run/wayland-*[0-9]"))
            if socks:
                break
            time.sleep(0.1)
        else:
            sys.exit("sway: no wayland socket")
        time.sleep(0.5)
        ipc = glob.glob(str(rt / "run/sway-ipc.*.sock"))
        if ipc:  # the headless output starts at 1280x720: ask for the real size
            r = subprocess.run(["swaymsg", "-s", ipc[0], "output", "*", "resolution", "1920x1080"], env=se, capture_output=True, text=True, timeout=20)
            time.sleep(0.5)
            r = subprocess.run(["swaymsg", "-s", ipc[0], "-t", "get_outputs", "-r"], env=se, capture_output=True, text=True, timeout=20)
            print("outputs", [(o["name"], o["current_mode"]) for o in json.loads(r.stdout)])
        ge = dict(e)
        ge["WAYLAND_DISPLAY"] = Path(socks[0]).name
        n = os.path.getsize(a.weights) // 60
        argv = [godot, "--path", str(proj), "--rendering-driver", "vulkan", "--display-driver", "wayland", "--resolution", "1920x1080",
                "--write-movie", str(out / "frames.avi"), "--fixed-fps", str(a.fps), "-s", "res://avatar/lipsync_video.gd", "--",
                "--avatar", a.avatar, "--weights", str(Path(a.weights).resolve()), "--frames", str(n), "--log", str(out / "log.json"),
                "--caption", a.caption, "--table", a.table, "--light", str(a.light), "--top", str(a.top)]
        t0 = time.time()
        g = subprocess.Popen(argv, env=ge, stdout=open(out / "godot.log", "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                             start_new_session=True, cwd=proj, preexec_fn=die_with(parent))
        procs.append(g)
        try:
            rc = g.wait(a.timeout)
        except subprocess.TimeoutExpired:
            rc = None
        print(f"godot rc {rc} after {time.time() - t0:.0f} s; frames {n}")
    finally:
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
        shutil.rmtree(rt, ignore_errors=True)


def ff(*args):
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", *map(str, args)], check=True)


def cmd_mux(a):
    ff("-i", a.avi, "-i", a.wav, "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-preset", "slow", "-crf", "23", "-vf", "scale=in_range=pc:out_range=tv,format=yuv420p",
       "-r", "60", "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", a.out)


def cmd_side(a):
    ins = a.inputs
    chain = "".join(f"[{i}:v]crop=1280:1080:320:0,scale=800:-2[v{i}];" for i in range(len(ins)))
    labels = "".join(f"[v{i}]" for i in range(len(ins)))
    ff(*sum((["-i", p] for p in ins), []), "-filter_complex", f"{chain}{labels}hstack=inputs={len(ins)},format=yuv420p[v]", "-map", "[v]", "-map", "0:a",
       "-c:v", "libx264", "-preset", "slow", "-crf", "24", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", a.out)


def audio_onset(d):
    import soundfile as sf
    x, _ = sf.read(str(a_wav(d)), dtype="float32")
    hop = 480
    n = len(x) // hop
    db = 10 * np.log10(np.maximum((x[: n * hop].reshape(n, hop) ** 2).mean(axis=1), 1e-12))
    return float(np.argmax(db > -45.0) * 0.01)  # first 10 ms hop above -45 dBFS


def a_wav(npz):
    return Path(str(npz)[:-4] + ".fed.wav")


def cmd_sync(a):
    d = np.load(a.npz)
    log = json.loads(Path(a.log).read_text())
    fps = 60.0
    onset = audio_onset(a.npz)
    sp = np.array(log["spread"])
    thr = 0.1 * sp.max()
    first_log = float(np.argmax(sp > thr) / fps)
    # pixels: mouth-region change in the encoded video against its first frame (the mouth is closed at the start)
    import subprocess as sp_
    w, h = 1920, 1080
    raw = sp_.run(["ffmpeg", "-nostdin", "-v", "error", "-i", a.video, "-vf", f"crop={a.mouth[2]}:{a.mouth[3]}:{a.mouth[0]}:{a.mouth[1]},format=gray", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
    fr = np.frombuffer(raw, dtype=np.uint8).reshape(-1, a.mouth[3], a.mouth[2]).astype(np.float32)
    diff = np.abs(fr - fr[15:23].mean(axis=0)).mean(axis=(1, 2))  # reference: the closed mouth just before the audio starts (video time 0.25 s)
    diff[:24] = 0
    first_px = float(np.argmax(diff > 0.25 * diff.max()) / fps)
    # whole-clip alignment: the lag (video frames) that best correlates the audio's level envelope with the mouth opening / mouth pixel change
    import soundfile as sf
    x, rate = sf.read(str(a_wav(a.npz)), dtype="float32")
    nfr = min(len(sp), len(diff))
    env = np.array([np.sqrt(np.mean(x[max(0, int((k + 1) / fps * rate) - int(rate * 0.025)):int((k + 1) / fps * rate)] ** 2) + 1e-12) for k in range(nfr)])
    def lag(sig):
        best = None
        for L in range(-12, 13):
            u, v = (env[: nfr - L], sig[L:nfr]) if L >= 0 else (env[-L:nfr], sig[: nfr + L])
            c = float(np.corrcoef(u, v)[0, 1])
            if best is None or c > best[1]:
                best = (L, c)
        return best
    lag_log, lag_px = lag(sp[:nfr]), lag(diff[:nfr])
    print(json.dumps(dict(audio_onset_s=onset, first_opening_log_s=first_log, first_opening_pixels_s=first_px,
                          chain_latency_ms=float(d["delay_ms"]), offset_log_ms=(first_log - onset) * 1000, offset_pixels_ms=(first_px - onset) * 1000,
                          uncompensated_offset_ms=(first_log - onset) * 1000 + float(d["delay_ms"]), frame_ms=1000 / fps, envelope_lag_frames_log=lag_log[0], envelope_corr_log=lag_log[1], envelope_lag_frames_pixels=lag_px[0], envelope_corr_pixels=lag_px[1])))


def cmd_stats(a):
    """The largest single blend shape change per video frame (what the face shows) over the frames that hold speech in the fed audio."""
    import soundfile as sf
    x, rate = sf.read(str(a_wav(a.npz)), dtype="float32")
    log = json.loads(Path(a.log).read_text())
    sp = np.array(log["spread"])
    win = int(rate * 0.025)
    db = np.array([10 * np.log10(max(float(np.mean(x[max(0, int((k + 1) / 60 * rate) - win):int((k + 1) / 60 * rate)] ** 2)), 1e-12)) for k in range(len(sp))])
    m = db > max(np.percentile(db, 95) - 30.0, -70.0)
    v = sp[m]
    print(json.dumps(dict(avatar=log["avatar"], table=log["table"], speech_frames=int(m.sum()), p50=float(np.percentile(v, 50)), p90=float(np.percentile(v, 90)),
                          max=float(v.max()), above_0_2=float((v > 0.2).mean()), above_0_4=float((v > 0.4).mean()), above_0_6=float((v > 0.6).mean()),
                          mismatch_frames=log["publish_read_mismatch_frames"])))


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("weights"); p.add_argument("npz"); p.add_argument("--out", required=True); p.add_argument("--fps", type=float, default=60.0)
    p.add_argument("--latency-ms", type=float); p.set_defaults(f=cmd_weights)
    p = sub.add_parser("render"); p.add_argument("--bundle", required=True); p.add_argument("--weights", required=True); p.add_argument("--avatar", required=True)
    p.add_argument("--out", required=True); p.add_argument("--table", default="current"); p.add_argument("--caption", default=""); p.add_argument("--fps", type=int, default=60)
    p.add_argument("--gpu", action="store_true"); p.add_argument("--light", type=float, default=1.0); p.add_argument("--top", type=float, default=1.22); p.add_argument("--mesa", default=os.environ.get("PRIM_MESA")); p.add_argument("--render-node", default="/dev/dri/renderD128")
    p.add_argument("--timeout", type=int, default=3600); p.set_defaults(f=cmd_render)
    p = sub.add_parser("mux"); p.add_argument("avi"); p.add_argument("wav"); p.add_argument("out"); p.set_defaults(f=cmd_mux)
    p = sub.add_parser("side"); p.add_argument("out"); p.add_argument("inputs", nargs="+"); p.set_defaults(f=cmd_side)
    p = sub.add_parser("stats"); p.add_argument("npz"); p.add_argument("log"); p.set_defaults(f=cmd_stats)
    p = sub.add_parser("sync"); p.add_argument("npz"); p.add_argument("log"); p.add_argument("video"); p.add_argument("--mouth", type=int, nargs=4, default=[720, 690, 300, 180], metavar=("X", "Y", "W", "H")); p.set_defaults(f=cmd_sync)
    a = ap.parse_args()
    a.f(a)


main()
