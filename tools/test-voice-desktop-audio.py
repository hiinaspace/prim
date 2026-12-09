#!/usr/bin/env python3
"""Does `prim`'s voice process open real desktop audio devices from a CI bundle?

  tools/test-voice-desktop-audio.py [--prim PATH] [--out DIR] [--keep]

(--out DIR keeps the logs in a NEW directory made inside DIR; nothing already there is touched.)

Why it exists: every earlier voice oracle ran with null sinks and tone sources, so none opened a
device through a desktop sound server. A bundled `prim` links the Nix build's libasound; a desktop's
stock ALSA config routes `default` to the pipewire plugin, which that libasound cannot load, so the
speakers never opened, voice exited, and the mute toggles snapped back.

What it does, on a machine with PipeWire installed (a Linux desktop):
  1. Starts a PRIVATE PipeWire + WirePlumber + pipewire-pulse (its own XDG_RUNTIME_DIR, no D-Bus,
     the ALSA/Bluetooth/V4L2 monitors off) holding a null sink, a null source and a 24-bit null
     source (what a 24-bit USB microphone looks like to Pulse). Nothing of
     the real session is touched: no real device is visible to the private graph, and the tool
     refuses to go on if one is.
  2. Runs the real thing against it, as a desktop would: `prim session`, a one-person room, then
     the session's own voice process (speakers on a muted start, then the microphone on), with the
     stock system ALSA config (default -> pipewire) left as it is.
  3. Checks the voice process stays up, that the private server sees its playback and capture
     streams, that the capture stream is on the null source and carries its samples (a tone fed
     into the source shows in the mic level file), that a 440 Hz tone played through the device
     sink arrives at the sink's monitor, and that the session reports what happened
     (`voice.audio_open`, `voice.audio_error`: the text the room menu shows as "Voice off: ...").
  4. Stops the private sound server while voice runs and starts it again: the same voice
     process must report audio closed with a reason, then open again. Then it picks the 24-bit
     source as the microphone and checks unmuting it works.

Prints one line per check and `RESULT PASS` or `RESULT FAIL`; exit 0 only on PASS (a teardown that
leaves a process or directory behind is a FAIL too).
Needs: pipewire, wireplumber, pipewire-pulse, pw-cat, pw-link, pactl, parec on PATH (Ubuntu:
pipewire, pipewire-bin, wireplumber, pipewire-pulse, pulseaudio-utils).
"""
from __future__ import annotations

import argparse
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
import json
import math
import os
import shutil
import socket
import struct
import tempfile
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness_teardown as ht  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
SINK, SOURCE, SOURCE24 = "prim-test-sink", "prim-test-source", "prim-test-source24"

def node_args(name: str, media_class: str, priority: int, fmt: str | None = None) -> str:
    extra = f" audio.format = {fmt}" if fmt else ""
    return (f'factory.name = support.null-audio-sink node.name = {name} node.description = "{name}" '
            f"media.class = {media_class} object.linger = true audio.position = [ FL FR ] priority.session = {priority}{extra}")


NODES = {
    SINK: ("Audio/Sink", 3000, None),
    SOURCE: ("Audio/Source/Virtual", 3000, None),
    SOURCE24: ("Audio/Source/Virtual", 1000, "S24LE"),
}


def pipewire_conf() -> str:
    """Built when the servers start, so a test that adds to NODES (tools/test-voice-devices.py) gets its nodes."""
    return "context.objects = [\n" + "".join(
        f"  {{ factory = adapter args = {{ {node_args(n, *v)} }} }}\n" for n, v in NODES.items()) + "]\n"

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
    (cfg / "pipewire/pipewire.conf.d/10-prim-test.conf").write_text(pipewire_conf())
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
        return p.returncode == 0 and f"Default Sink: {SINK}" in p.stdout and "Default Source: prim-test-s" in p.stdout and p.stdout

    info = wait_for(settled, 15)
    if info:
        # WirePlumber may rank the sink's monitor first: the microphone must be the null source.
        sh(["pactl", "set-default-source", SOURCE], penv)
        info = wait_for(lambda: f"Default Source: {SOURCE}\n" in sh(["pactl", "info"], penv).stdout, 10)
    if not check(bool(info), "WirePlumber made the private null devices the defaults"):
        for argv in (["pactl", "info"], ["pactl", "list", "short", "sinks"], ["pactl", "list", "short", "sources"]):
            q = sh(argv, penv)
            print(f"       $ {' '.join(argv)}\n" + "\n".join("       " + l for l in (q.stdout + q.stderr).splitlines()[-12:]))
        return False
    ours = set(NODES) | {f"{n}.monitor" for n in NODES}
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


def source_of_capture(penv: dict):
    """Names of the sources the voice process's capture streams are reading."""
    idx = {}
    for line in sh(["pactl", "list", "short", "sources"], penv).stdout.splitlines():
        c = line.split("\t")
        if len(c) > 1:
            idx[c[0]] = c[1]
    names = []
    for line in sh(["pactl", "list", "source-outputs"], penv).stdout.splitlines():
        line = line.strip()
        if line.startswith("Source:"):
            names.append(idx.get(line.split(":", 1)[1].strip(), "?"))
    return names


def diag(penv: dict) -> None:
    for argv in (["pactl", "list", "short", "sinks"], ["pactl", "list", "short", "sources"],
                 ["pactl", "list", "short", "sink-inputs"], ["pactl", "list", "short", "source-outputs"], ["pw-link", "-l"]):
        q = sh(argv, penv)
        print(f"       $ {' '.join(argv)}\n" + "\n".join("       " + l for l in (q.stdout + q.stderr).splitlines()[-12:]))


def write_tone_wav(path: Path, secs: int = 60, freq: float = 523.0) -> None:
    import wave
    n = 48000 * secs
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(48000)
        w.writeframes(b"".join(struct.pack("<h", int(12000 * math.sin(2 * math.pi * freq * i / 48000)))
                               for i in range(0, n)))


def start_feeder(rig: ht.Rig, env: dict, wav: Path, target: str):
    """Play the tone into the null source `target` (a stand-in for a person talking)."""
    # A null *source* is not a playback target by name: start the stream unconnected and link
    # it to the source's input ports ourselves.
    f = rig.spawn(f"feeder-{target}", ["pw-cat", "--playback", "-P", "{ node.autoconnect = false }", wav], env)
    if not wait_for(lambda: "pw-cat:output_MONO" in sh(["pw-link", "-o"], env).stdout, 10):
        return f
    for ch in ("FL", "FR"):
        sh(["pw-link", "pw-cat:output_MONO", f"{target}:input_{ch}"], env)
    return f


def mic_peak(levels: Path, secs: float = 1.5) -> float:
    """Largest microphone peak in the voice process's levels file over `secs`."""
    best, end = 0.0, time.time() + secs
    while time.time() < end:
        try:
            b = levels.read_bytes()[:32]
            if len(b) == 32 and b[:4] == b"LVL1":
                best = max(best, struct.unpack_from("<f", b, 8)[0])
        except OSError:
            pass
        time.sleep(0.03)
    return best


class Click:
    """The real voice panel in headless Godot, talking to the real session (tools/test-voice-click.gd)."""

    def __init__(self, rig: ht.Rig, godot: str, client: Path, senv: dict, out: Path, name: str = "click"):
        self.dir = out / name
        self.dir.mkdir()
        self.n = 0
        genv = senv | {"XDG_DATA_HOME": str(Path(senv["XDG_RUNTIME_DIR"]) / "godot-data")}
        Path(genv["XDG_DATA_HOME"]).mkdir(exist_ok=True)
        script = ROOT / "tools/test-voice-click.gd"
        self.proc = rig.spawn("godot-" + ("menu" if name == "click" else name), [godot, "--headless", "--audio-driver", "Dummy", "--path", client,
                                             "--script", script, "--", self.dir], genv)

    def do(self, op: str, on: bool = False, wait: float = 12.0, node: str = "", **extra) -> dict:
        self.n += 1
        (self.dir / "cmd").write_text(json.dumps({"id": self.n, "op": op, "on": on, "node": node, **extra}))
        res = self.dir / f"res.{self.n}.json"
        if not wait_for(res.exists, wait):
            return {}
        time.sleep(0.05)
        return json.loads(res.read_text())


def run_session_checks(rig: ht.Rig, prim: Path, env: dict, out: Path, godot: str | None, client: Path) -> None:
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

    def voice_now() -> dict:
        return voice_of(session_status(prim, senv))

    def menu_says(v: dict) -> str:
        if v.get("running") and v.get("audio_open"):
            return "(controls live)"
        return "Voice off: " + (v.get("audio_error") or v.get("detail") or "not running")

    # 1. Speakers: voice starts muted, so only the output device is opened.
    def settled_voice():
        v = voice_now()
        return v if (v.get("running") and v.get("state") == "running") or v.get("state") in ("failed", "busy") else None

    v = wait_for(settled_voice, 25) or voice_now()
    up = bool(v.get("running")) and v.get("state") == "running"
    v2 = wait_for(lambda: (lambda x: x if x.get("audio_open") or x.get("state") != "running" else None)(voice_now()), 15) or voice_now()
    stays = up and bool(v2.get("running")) and v2.get("pid") == v.get("pid") and bool(v2.get("audio_open"))
    check(stays, "voice process starts, stays up and reports its speakers open on a muted start",
          "" if stays else f"state={v2.get('state')!r} audio_open={v2.get('audio_open')!r} menu: {menu_says(v2)}")
    if not stays:
        log = out / "state/prim/session/voice.log"
        if log.exists():
            print("       voice.log: " + " | ".join(l for l in log.read_text().splitlines() if l.strip())[-400:])
    check(source_of_capture(penv) == [], "muted start: no capture stream is open (no microphone indicator)",
          ", ".join(source_of_capture(penv)))
    playing = streams(penv, "sink-inputs")
    check(bool(playing), "the sound server sees the voice process's playback stream", f"{len(playing)} sink-input(s)")

    # 2. Microphone on: voice restarts with the input device too (the private null source).
    wav = out / "talk.wav"
    write_tone_wav(wav)
    feeder = start_feeder(rig, env, wav, SOURCE)
    sh([prim, "ctl", "--socket", sock, "session", "mic", "on"], senv)
    v2 = wait_for(lambda: (lambda x: x if x.get("mic") and (x.get("audio_open") or x.get("state") == "failed") else None)(
        voice_now()), 25) or voice_now()
    mic_ok = bool(v2.get("running")) and v2.get("state") == "running" and v2.get("mic") and bool(v2.get("audio_open"))
    check(mic_ok, "voice process stays up and reports both devices open with the microphone on",
          "" if mic_ok else f"state={v2.get('state')!r} menu: {menu_says(v2)}")
    srcs = source_of_capture(penv)
    check(SOURCE in srcs and not any(n.endswith(".monitor") for n in srcs), "the capture stream reads the null source, not a monitor", ", ".join(srcs) or "no capture stream")
    peak = mic_peak(sock.parent / "voice.levels")
    check(peak > 0.05, "the tone fed into the null source shows in the voice process's microphone level", f"peak {peak:.3f}")
    pid = v2.get("pid")

    # 2b. A real click on the real menu, against the real session: the capture stream follows the
    # microphone toggle (absent while muted, on the null source while live) and the menu shows
    # what the session says, which is what voice itself reported.
    click = Click(rig, godot, client, senv, out) if godot else None
    if click is None:
        print("  skip click checks (no --godot)")
    else:
        snap = click.do("snapshot", wait=40)
        check(bool(snap) and snap["voice"].get("mic") and snap["mic_pressed"], "the menu connects to the session and shows the microphone on",
              "" if snap else "no answer from the Godot driver")

        def menu_matches(r: dict) -> bool:
            st = voice_now()
            return bool(r) and r["mic_pressed"] == bool(st.get("mic")) and r["deaf_pressed"] == bool(st.get("deaf")) \
                and r["voice"].get("mic") == st.get("mic") and r["voice"].get("deaf") == st.get("deaf")

        r = click.do("mic", False)
        gone = bool(wait_for(lambda: source_of_capture(penv) == [], 5))
        check(gone and not r.get("blocked") and not voice_now().get("mic") and menu_matches(r),
              "click mute: the capture stream closes, voice and the menu say muted",
              f"capture={source_of_capture(penv)} blocked={r.get('blocked')} menu mic={r.get('mic_pressed')} status mic={voice_now().get('mic')}")
        r = click.do("mic", True)
        back = bool(wait_for(lambda: SOURCE in source_of_capture(penv), 5))
        check(back and not r.get("blocked") and bool(voice_now().get("mic")) and menu_matches(r),
              "click unmute: the capture stream opens on the null source, voice and the menu say live",
              f"capture={source_of_capture(penv)} menu mic={r.get('mic_pressed')} status mic={voice_now().get('mic')}")
        r = click.do("deaf", True)
        check(not r.get("blocked") and bool(voice_now().get("deaf")) and r.get("deaf_pressed") is True and menu_matches(r),
              "click deafen: voice and the menu say deaf", f"menu deaf={r.get('deaf_pressed')} status deaf={voice_now().get('deaf')}")
        r = click.do("deaf", False)
        check(not r.get("blocked") and not voice_now().get("deaf") and r.get("deaf_pressed") is False and menu_matches(r),
              "click undeafen: voice and the menu say hearing", f"menu deaf={r.get('deaf_pressed')} status deaf={voice_now().get('deaf')}")
        # Two quick clicks, unmute then mute, with no wait between: the last click wins.
        click.do("mic", False)
        r = click.do("mic_rapid")
        time.sleep(1.5)
        st = voice_now()
        check(not r.get("blocked") and not st.get("mic") and r.get("mic_pressed") is False and source_of_capture(penv) == [],
              "a quick unmute then mute ends muted, with no capture stream", f"status mic={st.get('mic')} menu mic={r.get('mic_pressed')} capture={source_of_capture(penv)}")
        r = click.do("deaf_rapid")
        time.sleep(1.0)
        st = voice_now()
        check(not st.get("deaf") and r.get("deaf_pressed") is False, "a quick deafen then undeafen ends hearing", f"status deaf={st.get('deaf')} menu deaf={r.get('deaf_pressed')}")
        click.do("mic", True)
        wait_for(lambda: SOURCE in source_of_capture(penv), 5)
        # Both off: speakers still open and ready (the readiness rule), no capture stream.
        click.do("mic", False)
        r = click.do("deaf", True)
        v_both = voice_now()
        check(bool(v_both.get("audio_open")) and not v_both.get("mic") and bool(v_both.get("deaf")) and source_of_capture(penv) == [],
              "muted and deafened: no capture stream, speakers open and ready", f"audio_open={v_both.get('audio_open')} menu: {menu_says(v_both)}")
        click.do("deaf", False)
        click.do("mic", True)
        wait_for(lambda: SOURCE in source_of_capture(penv), 5)

    # 3. The sound server goes away mid-session (restarted, crashed) and comes back: the same voice
    # process says audio is closed, with a reason, then open again. (Removing just the sink would
    # not do: PipeWire moves the streams to a fallback device and audio keeps flowing.)
    server = next(p for p in rig.procs if getattr(p, "pname", "") == "pipewire-pulse")
    server.terminate()
    server.wait(timeout=10)
    v3 = wait_for(lambda: (lambda x: x if not x.get("audio_open") else None)(voice_now()), 15) or voice_now()
    lost_ok = v3.get("running") and v3.get("pid") == pid and not v3.get("audio_open") and bool(v3.get("audio_error"))
    check(bool(lost_ok), "server gone: the same voice process reports audio closed, with a reason",
          f"pid {pid}->{v3.get('pid')} audio_open={v3.get('audio_open')!r} menu: {menu_says(v3)}")
    time.sleep(2)  # it keeps retrying; the reason must still stand
    v3b = voice_now()
    check(bool(v3b.get("running")) and v3b.get("pid") == pid and not v3b.get("audio_open") and bool(v3b.get("audio_error")),
          "server still gone: still closed, still the same process", menu_says(v3b))
    if click is not None:
        # No device, microphone live: muting must still work (the toggle stays enabled), and the
        # unmute must not be offered while nothing can open.
        snap = click.do("snapshot")
        check(bool(snap) and not snap["mic_disabled"] and snap["deaf_disabled"] and snap["label_visible"],
              "no device, microphone on: the mute toggle stays enabled, deafen is off, the reason is shown",
              f"mic_disabled={snap.get('mic_disabled')} deaf_disabled={snap.get('deaf_disabled')} label={snap.get('label')!r}")
        r = click.do("mic", False)
        st = voice_now()
        check(not r.get("blocked") and not st.get("mic") and r.get("mic_pressed") is False and st.get("running") and st.get("pid") == pid,
              "no device: a click mutes, voice reports muted, same process", f"status mic={st.get('mic')} menu mic={r.get('mic_pressed')}")
        r = click.do("mic", True)
        check(bool(r.get("blocked")) and not voice_now().get("mic"), "no device: unmuting is not offered (toggle disabled), nothing opens",
              f"blocked={r.get('blocked')}")
    rig.spawn("pipewire-pulse-again", ["pipewire-pulse"], env)
    v4 = wait_for(lambda: (lambda x: x if x.get("audio_open") else None)(voice_now()), 25) or voice_now()
    back_ok = v4.get("running") and v4.get("pid") == pid and bool(v4.get("audio_open")) and not v4.get("audio_error")
    check(bool(back_ok), "server back: the same voice process reports audio open again, reason cleared",
          f"pid {pid}->{v4.get('pid')} audio_open={v4.get('audio_open')!r} menu: {menu_says(v4)}")
    if not back_ok:
        diag(penv)
    if click is not None:
        # The menu follows the session's status (polled twice a second): wait until it offers the toggle.
        wait_for(lambda: not click.do("snapshot").get("mic_disabled", True), 8, 0.1)
        r = click.do("mic", True)
        up = bool(wait_for(lambda: SOURCE in source_of_capture(penv), 8))
        check(up and not r.get("blocked") and bool(voice_now().get("mic")) and r.get("mic_pressed") is True,
              "device back: a click unmutes, the capture stream opens on the null source", f"capture={source_of_capture(penv)} blocked={r.get('blocked')}")

    # 4. A 24-bit microphone: Pulse reports s24, prim asks for f32 and lets the server convert.
    spec = [l for l in sh(["pactl", "list", "short", "sources"], penv).stdout.splitlines() if f"\t{SOURCE24}\t" in l]
    is24 = bool(spec) and "s24" in spec[0]
    check(is24, "the second null source is 24-bit as the sound server reports it", spec[0].split("\t", 3)[-1] if spec else "missing")
    listing = sh([prim, "voice", "devices"], penv)
    try:
        devs = json.loads(listing.stdout)
        mic24 = next(d for d in devs["inputs"] if d["name"].endswith(SOURCE24) or SOURCE24 in d["id"] or SOURCE24 in d["name"])
    except (ValueError, StopIteration, KeyError):
        mic24 = None
    if check(mic24 is not None, "`prim voice devices` lists the 24-bit microphone", "" if mic24 else listing.stdout[-200:]):
        # The microphone choice is read when voice starts: restart voice (off, on) around the change.
        sh([prim, "ctl", "--socket", sock, "session", "voice", "off"], senv)
        (out / "audio.json").write_text(json.dumps({"v": 1, "input": mic24, "output": None}))
        sh([prim, "ctl", "--socket", sock, "session", "voice", "on"], senv)
        wait_for(lambda: voice_now().get("running") and voice_now().get("audio_open"), 25)
        sh([prim, "ctl", "--socket", sock, "session", "mic", "on"], senv)
        v5 = wait_for(lambda: (lambda x: x if x.get("mic") and (x.get("audio_open") or x.get("state") == "failed") else None)(
            voice_now()), 25) or voice_now()
        ok24 = bool(v5.get("running")) and bool(v5.get("audio_open")) and v5.get("state") == "running"
        check(ok24, "unmuting a 24-bit microphone keeps voice up with both devices open",
              "" if ok24 else f"state={v5.get('state')!r} menu: {menu_says(v5)}")
        check(source_of_capture(penv) == [SOURCE24], "the capture stream reads the 24-bit source", ", ".join(source_of_capture(penv)))
    if click is not None:
        click.do("quit", wait=1)
    sh([prim, "ctl", "--socket", sock, "session", "quit"], senv, 30)


def run_tone_check(rig: ht.Rig, prim: Path, env: dict, out: Path) -> None:
    """A 440 Hz tone sent through `prim voice test` to the device sink reaches the sink's monitor."""
    rt = Path(env["XDG_RUNTIME_DIR"])
    penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native", "PRIM_AUDIO_SETTINGS": str(out / "audio.json")}
    penv.pop("PRIM_SESSION_VOICE_TEST", None)
    raw = out / "monitor.f32"  # raw samples from parec's stdout
    # parec writes raw samples to its stdout: hand it the file itself, no shell, no quoting.
    with open(raw, "wb") as rawf:
        rec = subprocess.Popen(["parec", f"--device={SINK}.monitor", "--raw", "--format=float32le", "--rate=48000",
                                "--channels=1"], env=rig.env(penv), stdout=rawf, stderr=subprocess.DEVNULL,
                               stdin=subprocess.DEVNULL, start_new_session=True)
    rec.pname = "parec"
    rig.procs.append(rec)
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
    ap.add_argument("--godot", default=None, help="a Godot binary: also click the real room menu (needs the native extension staged in --client)")
    ap.add_argument("--client", default=str(ROOT / "client"), help="the Godot project directory (default: the repo's client/)")
    a = ap.parse_args()
    prim = Path(a.prim).resolve()
    if not prim.exists():
        print(f"no such binary: {prim}", file=sys.stderr)
        return 2
    for tool in ("pipewire", "wireplumber", "pipewire-pulse", "pw-cat", "pw-link", "pactl", "parec"):
        if not shutil.which(tool):
            print(f"{tool} is not on PATH; this check needs PipeWire installed (it runs a private one)", file=sys.stderr)
            return 2
    # Always a directory this run creates: an existing --out is a parent, never cleared.
    if a.out:
        parent = Path(a.out)
        parent.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(prefix="vda-", dir=parent))
    else:
        out = Path(tempfile.mkdtemp(prefix="prim-vda-out-"))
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
            run_session_checks(rig, prim, env, out, a.godot, Path(a.client).resolve())
    finally:
        try:
            rig.teardown(prim=prim)
            check(True, "teardown left no process or directory behind")
        except SystemExit as e:
            check(False, "teardown left no process or directory behind", str(e))
    ok = bool(results) and all(r[0] for r in results)
    print(f"RESULT {'PASS' if ok else 'FAIL'}")
    if not a.keep and not a.out and ok:
        shutil.rmtree(out, ignore_errors=True)  # the temp dir this run made
    else:
        print(f"logs: {out}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
