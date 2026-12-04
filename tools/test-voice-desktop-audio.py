#!/usr/bin/env python3
"""Does `prim`'s voice process open real desktop audio devices from a CI bundle?

  tools/test-voice-desktop-audio.py [--prim PATH] [--out DIR] [--keep]

Why it exists: every earlier voice oracle ran with null sinks and tone sources, so none opened a
device through a desktop sound server. A bundled `prim` links the Nix build's libasound; a desktop's
stock ALSA config routes `default` to the pipewire plugin, which that libasound cannot load, so the
speakers never opened, voice exited, and the mute toggles snapped back.

What it does, on a machine with PipeWire installed (natto, a Linux desktop):
  1. Starts a PRIVATE PipeWire + WirePlumber + pipewire-pulse (its own XDG_RUNTIME_DIR, no D-Bus,
     the ALSA/Bluetooth/V4L2 monitors off) holding one null sink and one null source. Nothing of
     the real session is touched: no real device is visible to the private graph, and the tool
     refuses to go on if one is.
  2. Runs the real thing against it, as a desktop would: `prim session`, a one-person room, then
     the session's own voice process (speakers on a muted start, then the microphone on), with the
     stock system ALSA config (default -> pipewire) left as it is.
  3. Checks the voice process stays up, that the private server sees its playback and capture
     streams, that the session reports what happened (`voice.state`, `voice.detail`: the text the
     room menu shows as "Voice off: ..."), and that a 440 Hz tone played through the device sink
     arrives at the sink's monitor.

Prints one line per check and `RESULT PASS` or `RESULT FAIL`; exit 0 only on PASS.
Needs: pipewire, wireplumber, pipewire-pulse, pactl, parec on PATH (Ubuntu: pipewire, wireplumber,
pipewire-pulse, pulseaudio-utils).
"""
from __future__ import annotations

import argparse
import json
import math
import os
import shutil
import socket
import struct
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness_teardown as ht  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
SINK, SOURCE = "prim-test-sink", "prim-test-source"

PIPEWIRE_CONF = f"""\
context.objects = [
  {{ factory = adapter
    args = {{ factory.name = support.null-audio-sink node.name = {SINK} node.description = "Prim test sink"
             media.class = Audio/Sink object.linger = true audio.position = [ FL FR ] priority.session = 3000 }} }}
  {{ factory = adapter
    args = {{ factory.name = support.null-audio-sink node.name = {SOURCE} node.description = "Prim test source"
             media.class = Audio/Source/Virtual object.linger = true audio.position = [ FL FR ] priority.session = 3000 }} }}
]
"""

WIREPLUMBER_CONF = """\
# Private graph: no real hardware, Bluetooth or cameras.
wireplumber.profiles = {
  main = { hardware.audio = disabled, hardware.bluetooth = disabled, hardware.video-capture = disabled }
}
"""

results: list[tuple[bool, str, str]] = []


def check(ok: bool, name: str, detail: str = "") -> bool:
    results.append((ok, name, detail))
    print(f"  {'ok  ' if ok else 'FAIL'} {name}{(': ' + detail) if detail else ''}", flush=True)
    return ok


def wait_for(pred, secs: float, step: float = 0.2):
    end = time.time() + secs
    while time.time() < end:
        v = pred()
        if v:
            return v
        time.sleep(step)
    return pred()


def sh(argv, env, timeout=20) -> subprocess.CompletedProcess:
    return subprocess.run([str(a) for a in argv], env=env, text=True, capture_output=True, timeout=timeout)


def start_servers(rig: ht.Rig, env: dict) -> bool:
    cfg = Path(env["XDG_CONFIG_HOME"])
    (cfg / "pipewire/pipewire.conf.d").mkdir(parents=True)
    (cfg / "pipewire/pipewire.conf.d/10-prim-test.conf").write_text(PIPEWIRE_CONF)
    (cfg / "wireplumber/wireplumber.conf.d").mkdir(parents=True)
    (cfg / "wireplumber/wireplumber.conf.d/10-prim-test.conf").write_text(WIREPLUMBER_CONF)
    for d in (env["XDG_STATE_HOME"], env["XDG_CACHE_HOME"]):
        Path(d).mkdir(parents=True, exist_ok=True)
    rt = Path(env["XDG_RUNTIME_DIR"])
    rig.spawn("pipewire", ["pipewire"], env)
    if not check(bool(wait_for(lambda: (rt / "pipewire-0").exists(), 10)), "private PipeWire is up"):
        return False
    rig.spawn("wireplumber", ["wireplumber"], env)
    rig.spawn("pipewire-pulse", ["pipewire-pulse"], env)
    if not check(bool(wait_for(lambda: (rt / "pulse/native").exists(), 10)), "private pipewire-pulse is up"):
        return False
    penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native"}

    def settled():
        p = sh(["pactl", "info"], penv)
        # Default Source may be the sink's monitor: WirePlumber ranks the virtual source and monitors alike.
        return p.returncode == 0 and f"Default Sink: {SINK}" in p.stdout and "Default Source: prim-test-s" in p.stdout and p.stdout

    info = wait_for(settled, 15)
    if not check(bool(info), "WirePlumber made the private null devices the defaults"):
        for argv in (["pactl", "info"], ["pactl", "list", "short", "sinks"], ["pactl", "list", "short", "sources"]):
            q = sh(argv, penv)
            print(f"       $ {' '.join(argv)}\n" + "\n".join("       " + l for l in (q.stdout + q.stderr).splitlines()[-12:]))
        return False
    ours = {SINK, SOURCE, f"{SINK}.monitor", f"{SOURCE}.monitor"}
    seen = set()
    for kind in ("sinks", "sources"):
        for line in sh(["pactl", "list", "short", kind], penv).stdout.splitlines():
            cols = line.split("\t")
            if len(cols) > 1:
                seen.add(cols[1])
    real = sorted(seen - ours)
    return check(not real, "the private graph holds no real device", ", ".join(real))


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def goertzel(samples, rate: int, freq: float) -> float:
    k = 2 * math.cos(2 * math.pi * freq / rate)
    s1 = s2 = 0.0
    for x in samples:
        s0 = x + k * s1 - s2
        s2, s1 = s1, s0
    return (s1 * s1 + s2 * s2 - k * s1 * s2) / max(len(samples), 1) ** 2


def session_status(prim: Path, env: dict) -> dict:
    p = sh([prim, "ctl", "--socket", env["PRIM_SOCKET"], "session", "status"], env, 20)
    try:
        return json.loads(p.stdout)
    except ValueError:
        return {}


def voice_of(st: dict) -> dict:
    return st.get("voice") or {}


def streams(penv: dict, kind: str) -> list[str]:
    p = sh(["pactl", "list", "short", kind], penv)
    return [l for l in p.stdout.splitlines() if l.strip()]


def run_session_checks(rig: ht.Rig, prim: Path, env: dict, out: Path) -> None:
    rt = Path(env["XDG_RUNTIME_DIR"])
    penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native"}
    sock = rt / "prim/room.sock"
    sock.parent.mkdir(parents=True)
    senv = env | {"PRIM_BIN": str(prim), "PRIM_SOCKET": str(sock), "PRIM_AUDIO_SETTINGS": str(out / "audio.json")}
    senv.pop("PRIM_SESSION_VOICE_TEST", None)  # that switch means tone in, null out: never real devices
    senv.pop("PRIM_UI_VOICE_TEST", None)
    rig.spawn("session", [prim, "session", "--socket", sock], senv)
    if not wait_for(lambda: (sock.parent / "session.sock").exists(), 10):
        check(False, "prim session starts")
        return
    port = free_port()
    p = sh([prim, "ctl", "--socket", sock, "session", "create", "voice-desktop-audio", "--relay=none",
            f"--bind=127.0.0.1:{port}", f"--state-dir={out}/room-state"], senv, 60)
    if not check(p.returncode == 0, "a one-person room is created", "" if p.returncode == 0 else (p.stdout + p.stderr).strip()[:200]):
        return

    # 1. Speakers: voice starts muted, so only the output device is opened.
    def settled_voice():
        v = voice_of(session_status(prim, senv))
        return v if (v.get("running") and v.get("state") == "running") or v.get("state") in ("failed", "busy") else None

    v = wait_for(settled_voice, 25) or voice_of(session_status(prim, senv))
    up = bool(v.get("running")) and v.get("state") == "running"
    time.sleep(3)  # a voice client that cannot open its device exits within a second
    v2 = voice_of(session_status(prim, senv))
    stays = up and bool(v2.get("running")) and v2.get("pid") == v.get("pid")
    check(stays, "voice process starts and stays up with the speakers on a muted start",
          "" if stays else f"session reports state={v2.get('state')!r} detail={v2.get('detail')!r}")
    if not stays:
        log = out / "state/prim/session/voice.log"
        print(f"       room menu would show: Voice off: {v2.get('detail') or 'not running'}")
        if log.exists():
            print("       voice.log: " + " | ".join(l for l in log.read_text().splitlines() if l.strip())[-400:])
    playing = streams(penv, "sink-inputs")
    check(bool(playing), "the sound server sees the voice process's playback stream", f"{len(playing)} sink-input(s)")

    # 2. Microphone on: voice restarts with the input device too (the private null source).
    sh([prim, "ctl", "--socket", sock, "session", "mic", "on"], senv)
    v = wait_for(lambda: (lambda x: x if x.get("mic") and (x.get("running") or x.get("state") == "failed") else None)(
        voice_of(session_status(prim, senv))), 25) or voice_of(session_status(prim, senv))
    time.sleep(3)
    v2 = voice_of(session_status(prim, senv))
    mic_ok = bool(v2.get("running")) and v2.get("state") == "running" and v2.get("mic")
    check(mic_ok, "voice process stays up with the microphone on",
          "" if mic_ok else f"session reports state={v2.get('state')!r} detail={v2.get('detail')!r}")
    if not mic_ok:
        print(f"       room menu would show: Voice off: {v2.get('detail') or 'not running'}")
    check(bool(streams(penv, "source-outputs")), "the sound server sees the voice process's capture stream")
    sh([prim, "ctl", "--socket", sock, "session", "quit"], senv, 30)


def run_tone_check(rig: ht.Rig, prim: Path, env: dict, out: Path) -> None:
    """A 440 Hz tone sent through `prim voice test` to the device sink reaches the sink's monitor."""
    rt = Path(env["XDG_RUNTIME_DIR"])
    penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native", "PRIM_AUDIO_SETTINGS": str(out / "audio.json")}
    penv.pop("PRIM_SESSION_VOICE_TEST", None)
    raw = out / "monitor.f32"  # raw samples from parec's stdout
    rec = rig.spawn("parec", ["sh", "-c", f"exec parec --device={SINK}.monitor --raw --format=float32le --rate=48000 "
                              f"--channels=1 > '{raw}'"], penv)
    time.sleep(0.5)
    p = sh([prim, "voice", "test", "--capture", "tone:440", "--output", "device", "--seconds", "2"], penv, 30)
    (out / "voice-test.txt").write_text(p.stdout + p.stderr)
    time.sleep(0.5)
    rec.terminate()
    rec.wait(timeout=5)
    opened = p.returncode == 0
    err = [l for l in (p.stdout + p.stderr).splitlines() if l.strip() and not l.startswith("ALSA lib")]
    if not check(opened, "`prim voice test` plays through the default output device",
                 "" if opened else (err[-1] if err else f"exit {p.returncode}")):
        return
    data = raw.read_bytes() if raw.exists() else b""
    n = len(data) // 4
    xs = list(struct.unpack(f"<{n}f", data[: n * 4])) if n else []
    peak = max((abs(x) for x in xs), default=0.0)
    # The tone plays after the recording phase: take the loudest half second.
    win = 24000
    best, seg = -1.0, []
    for i in range(0, max(len(xs) - win, 0) + 1, 2400):
        w = xs[i : i + win]
        e = sum(x * x for x in w)
        if e > best:
            best, seg = e, w
    on = goertzel(seg, 48000, 440.0) if seg else 0.0
    off = max(goertzel(seg, 48000, f) for f in (300.0, 700.0, 1000.0)) if seg else 1.0
    check(peak > 0.01 and on > 20 * off, "the tone arrives at the sink, at 440 Hz",
          f"peak {peak:.3f}, 440 Hz energy {on:.2e} vs {off:.2e} elsewhere")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--prim", default=str(ROOT / "target/debug/prim"), help="the prim binary to test (a bundle's target/debug/prim)")
    ap.add_argument("--out", default=None, help="keep logs here (default: a temp dir, removed unless --keep)")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    prim = Path(a.prim).resolve()
    if not prim.exists():
        print(f"no such binary: {prim}", file=sys.stderr)
        return 2
    for tool in ("pipewire", "wireplumber", "pipewire-pulse", "pactl", "parec"):
        if not shutil.which(tool):
            print(f"{tool} is not on PATH; this check needs PipeWire installed (it runs a private one)", file=sys.stderr)
            return 2
    out = Path(a.out) if a.out else Path(f"/tmp/prim-vda-out-{os.getpid()}")
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    rig = ht.Rig("vda", out_dir=out)
    env = rig.env()
    rt = rig.rt
    env.update({
        "XDG_RUNTIME_DIR": str(rt),
        "XDG_CONFIG_HOME": str(rt / "cfg"),
        "XDG_STATE_HOME": str(out / "state"),
        "XDG_CACHE_HOME": str(rt / "cache"),
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={rt}/no-bus",
    })
    for k in ("PULSE_SERVER", "PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "PULSE_RUNTIME_PATH", "ALSA_CONFIG_PATH", "ALSA_PLUGIN_DIR"):
        env.pop(k, None)
    print(f"voice on a desktop sound server: {prim}")
    try:
        if start_servers(rig, env):
            run_tone_check(rig, prim, env, out)
            run_session_checks(rig, prim, env, out)
    finally:
        try:
            rig.teardown(prim=prim)
        except SystemExit as e:
            print(f"teardown: {e}", file=sys.stderr)
    ok = bool(results) and all(r[0] for r in results)
    print(f"RESULT {'PASS' if ok else 'FAIL'}")
    if not a.keep and not a.out and ok:
        shutil.rmtree(out, ignore_errors=True)
    else:
        print(f"logs: {out}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
