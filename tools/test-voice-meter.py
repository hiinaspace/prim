#!/usr/bin/env python3
"""Microphone level meter and loopback test, against a private PipeWire (a headless desktop).

  tools/test-voice-meter.py [--prim PATH] [--out DIR] [--keep] [--leak]

What it proves, with a virtual microphone fed a known tone (523 Hz, amplitude 12000/32768, so
RMS -11.7 dBFS and peak -8.7 dBFS) and a virtual speaker sink whose monitor is captured:

  level    `prim ctl voice level` reads within 1 dB of the tone, the floor on silence, absent (not
           zero) when no stream is open, and about 20 readings a second; it moves while muted and
           nothing reaches the room (the daemon's `sent` counter does not move).
  test     `prim ctl voice test` records, plays the recording back on the sink at the same
           frequency and level, sends nothing to the room (live or muted), leaves the mute state as
           it was, can be cancelled, refuses a second request with a reason, and with no device
           reports failed with a reason.

`--leak` sets PRIM_VOICE_TEST_LEAK_LOOPBACK for the voice process: the loopback no longer closes the
send gate, so the "nothing reaches the room" check must FAIL (a deliberate fault, to see the test red).

Everything runs on the private PipeWire graph of tools/test-voice-desktop-audio.py (its own runtime
dir, no real device visible, refuses to go on if one is). Prints one line per check and `RESULT PASS`
or `RESULT FAIL`.
"""
from __future__ import annotations

import argparse
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
import importlib.util
import json
import math
import os
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import harness_teardown as ht  # noqa: E402

_spec = importlib.util.spec_from_file_location("vda", HERE / "test-voice-desktop-audio.py")
vda = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vda)

check, wait_for, sh = vda.check, vda.wait_for, vda.sh
SOURCE, SINK = vda.SOURCE, vda.SINK
TONE_HZ = 523.0
TONE_RMS_DB = 20 * math.log10(12000 / 32768 / math.sqrt(2))
TONE_PEAK_DB = 20 * math.log10(12000 / 32768)


class Rigged:
    def __init__(self, rig, prim: Path, env: dict, out: Path, leak: bool):
        self.rig, self.prim, self.out = rig, prim, out
        rt = Path(env["XDG_RUNTIME_DIR"])
        self.penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native"}
        self.sock = rt / "prim/room.sock"
        self.sock.parent.mkdir(parents=True)
        self.senv = env | {"PRIM_BIN": str(prim), "PRIM_SOCKET": str(self.sock), "PRIM_AUDIO_SETTINGS": str(out / "audio.json")}
        self.senv.pop("PRIM_SESSION_VOICE_TEST", None)
        self.senv.pop("PRIM_UI_VOICE_TEST", None)
        if leak:
            self.senv["PRIM_VOICE_TEST_LEAK_LOOPBACK"] = "1"

    # -- the system under test ------------------------------------------------------------
    def ctl(self, *a, timeout=30, env=None) -> subprocess.CompletedProcess:
        return sh([self.prim, "ctl", "--socket", self.sock, *a], env or self.senv, timeout)

    def popen_ctl(self, *a) -> subprocess.Popen:
        return subprocess.Popen([str(self.prim), "ctl", "--socket", str(self.sock), *a], env=self.rig.env(self.senv),
                                text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)

    def voice(self) -> dict:
        return vda.voice_of(vda.session_status(self.prim, self.senv))

    def sent(self) -> int:
        p = self.ctl("status", "--json")
        try:
            return int(json.loads(p.stdout)["rt"]["sent"])
        except (ValueError, KeyError, TypeError):
            return -1

    def level_once(self) -> tuple[int, dict]:
        p = self.ctl("voice", "level", "--once", "--json", timeout=20)
        try:
            return p.returncode, json.loads(p.stdout.strip().splitlines()[-1])
        except (ValueError, IndexError):
            return p.returncode, {}

    def captures(self) -> list[str]:
        return vda.source_of_capture(self.penv)


def analyse(xs: list[float], rate: int = 48000) -> tuple[float, float, float, float]:
    """(rms dBFS, peak dBFS, tone energy, off-tone energy) of the loudest 0.5 s window of xs."""
    win = rate // 2
    best, seg = -1.0, []
    for i in range(0, max(len(xs) - win, 0) + 1, rate // 20):
        w = xs[i:i + win]
        e = sum(x * x for x in w)
        if e > best:
            best, seg = e, w
    if not seg:
        return -100.0, -100.0, 0.0, 1.0
    rms = math.sqrt(sum(x * x for x in seg) / len(seg))
    peak = max(abs(x) for x in seg)
    db = lambda v: 20 * math.log10(max(v, 1e-5))  # noqa: E731
    on = vda.goertzel(seg, rate, TONE_HZ)
    off = max(vda.goertzel(seg, rate, f) for f in (300.0, 800.0, 1200.0, 2000.0))
    return db(rms), db(peak), on, off


def run(rig, prim: Path, env: dict, out: Path, leak: bool, godot: str | None = None, client: Path | None = None) -> None:
    r = Rigged(rig, prim, env, out, leak)
    rig.spawn("session", [prim, "session", "--socket", r.sock], r.senv)
    if not wait_for(lambda: (r.sock.parent / "session.sock").exists(), 10):
        check(False, "prim session starts")
        return
    port = vda.free_port()
    p = r.ctl("session", "create", "voice-meter", "--relay=none", f"--bind=127.0.0.1:{port}", f"--state-dir={out}/room-state", timeout=60)
    if not check(p.returncode == 0, "a one-person room is created", (p.stdout + p.stderr).strip()[:200] if p.returncode else ""):
        return
    up = wait_for(lambda: (lambda v: v if v.get("running") and v.get("audio_open") else None)(r.voice()), 30)
    if not check(bool(up), "voice runs with its speakers open on a muted start"):
        return

    # --- absent, not zero, when no stream is open ------------------------------------------
    time.sleep(1.5)
    v = r.voice()
    check(not v.get("mic") and r.captures() == [], "muted and no monitor: no capture stream is open", ", ".join(r.captures()))
    check(v.get("mic_level") is None, "no stream: the session reports no mic_level (absent, not zero)", repr(v.get("mic_level")))
    check(v.get("loopback", {}).get("state") == "idle", "the loopback reports idle", repr(v.get("loopback")))

    # --- silence floor, while muted ---------------------------------------------------------
    code, lv = r.level_once()
    check(code == 0 and lv.get("present") is True and lv.get("rms_db", 0) <= -80, "silence while muted: the meter reads the floor",
          f"exit {code} {lv}")
    sent0 = r.sent()
    check(sent0 >= 0, "the daemon's sent counter is readable", str(sent0))

    # --- tone while muted: within 1 dB, nothing sent ------------------------------------------
    wav = out / "talk.wav"
    vda.write_tone_wav(wav, secs=120, freq=TONE_HZ)
    feeder = vda.start_feeder(rig, env, wav, SOURCE)
    # The feeder is a separate process: wait until its tone is in the source, then settle.
    wait_for(lambda: r.level_once()[1].get("rms_db", -100) > -30, 15, 0.3)
    time.sleep(1.0)
    rms, peak = [], []
    for _ in range(5):
        code, lv = r.level_once()
        if lv.get("present"):
            rms.append(lv["rms_db"])
            peak.append(lv["peak_db"])
    mr = sorted(rms)[len(rms) // 2] if rms else None
    mp = sorted(peak)[len(peak) // 2] if peak else None
    check(mr is not None and abs(mr - TONE_RMS_DB) <= 1.0, f"tone while muted: RMS within 1 dB of {TONE_RMS_DB:.1f} dBFS", f"read {mr} of {rms}")
    check(mp is not None and abs(mp - TONE_PEAK_DB) <= 1.0, f"tone while muted: peak within 1 dB of {TONE_PEAK_DB:.1f} dBFS", f"read {mp} of {peak}")
    v = r.voice()
    check(not v.get("mic") and r.sent() == sent0, "the meter moved while muted and nothing was sent to the room",
          f"mic={v.get('mic')} sent {sent0} -> {r.sent()}")

    # --- about 20 readings a second; Ctrl-C ends it cleanly and releases the microphone ---------
    pr = r.popen_ctl("voice", "level", "--json")
    t0 = time.time()
    time.sleep(3.0)
    pr.send_signal(signal.SIGINT)
    try:
        so, _ = pr.communicate(timeout=10)
    except subprocess.TimeoutExpired:
        pr.kill()
        so, _ = pr.communicate()
    dt = time.time() - t0
    lines = [json.loads(l) for l in so.splitlines() if l.startswith("{")]
    rate = len(lines) / max(dt - 0.2, 0.1)
    rr = sorted(l["rms_db"] for l in lines if l.get("present"))
    if rr:
        print(f"       live readings: rms min {rr[0]:.1f} median {rr[len(rr) // 2]:.1f} max {rr[-1]:.1f}; "
              f"first 30 rms: {[round(l.get('rms_db', -999), 1) for l in lines[:30]]}")
    check(15 <= rate <= 25, "the live meter prints about 20 readings a second", f"{len(lines)} lines in {dt:.1f} s = {rate:.1f}/s")
    check(pr.returncode == 0, "Ctrl-C ends the live meter with exit 0", f"exit {pr.returncode}")
    closed = bool(wait_for(lambda: r.captures() == [], 6))
    check(closed, "after the meter stops the capture stream closes again (muted)", ", ".join(r.captures()))
    check(bool(wait_for(lambda: r.voice().get("mic_level") is None, 3)), "after that the session reports no mic_level again")

    # --- the loopback while muted -------------------------------------------------------------
    raw = out / "monitor.f32"
    with open(raw, "wb") as f:
        rec = subprocess.Popen(["parec", f"--device={SINK}.monitor", "--raw", "--format=float32le", "--rate=48000", "--channels=1"],
                               env=rig.env(r.penv), stdout=f, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, start_new_session=True)
    rec.pname = "parec"
    rig.procs.append(rec)
    time.sleep(0.5)
    sent_a = r.sent()
    t0 = time.time()
    p = r.ctl("voice", "test", "--seconds", "2", timeout=40)
    took = time.time() - t0
    time.sleep(0.5)
    rec.terminate()
    rec.wait(timeout=5)
    check(p.returncode == 0 and "recording" in p.stdout and "playing" in p.stdout and "done" in p.stdout,
          "`voice test` records, plays back and says done", f"exit {p.returncode} in {took:.1f} s; {p.stdout.strip()!r} {p.stderr.strip()[:120]!r}")
    data = raw.read_bytes()
    n = len(data) // 4
    xs = list(struct.unpack(f"<{n}f", data[:n * 4])) if n else []
    mrms, mpeak, on, off = analyse(xs)
    check(on > 20 * off and abs(mrms - TONE_RMS_DB) <= 3.0,
          "the playback on the sink is the recorded tone: same frequency and level (within 3 dB)",
          f"rms {mrms:.1f} peak {mpeak:.1f} dBFS, {TONE_HZ:.0f} Hz energy {on:.2e} vs {off:.2e} elsewhere")
    v = r.voice()
    check(not v.get("mic") and r.sent() == sent_a, "muted test: mute state unchanged, nothing sent to the room", f"mic={v.get('mic')} sent {sent_a} -> {r.sent()}")
    check(bool(wait_for(lambda: r.captures() == [], 6)), "muted test: the capture stream is closed afterwards", ", ".join(r.captures()))
    check(v.get("loopback", {}).get("state") == "done", "the loopback says done afterwards (played to its end)", repr(v.get("loopback")))

    # --- the loopback while live: peers still receive nothing ---------------------------------
    r.ctl("session", "mic", "on")
    wait_for(lambda: r.voice().get("mic") and r.voice().get("audio_open") and r.captures() != [], 20)
    time.sleep(1.0)
    s1 = r.sent()
    time.sleep(1.0)
    s2 = r.sent()
    check(s2 > s1, "control: with the microphone live and a tone in, the room is sent audio", f"sent {s1} -> {s2}")
    pt = r.popen_ctl("voice", "test", "--seconds", "3")
    samples = []
    end = time.time() + 20
    while pt.poll() is None and time.time() < end:
        st = r.voice().get("loopback", {}).get("state")
        samples.append((st, r.sent(), time.time()))
        time.sleep(0.15)
    so, se = pt.communicate(timeout=5)
    active = [s for s in samples if s[0] in ("recording", "playing")]
    # The state reaches us through the session's 0.5 s poll of voice (a report is up to 1.5 s old),
    # so trim the edges: the gate takes a few frames to fade at the start, and the last samples
    # that still say "playing" may be after the real end.
    steady = [s for s in active if active[0][2] + 0.8 < s[2] < active[-1][2] - 1.2] if active else []
    vals = {s[1] for s in steady}
    check(pt.returncode == 0 and len(steady) >= 6 and len(vals) == 1,
          "live test: nothing is sent to the room while it records and plays back",
          f"exit {pt.returncode}; {len(steady)} samples, sent values {sorted(vals)}; {se.strip()[:120]!r}; "
          + " ".join(f"{s[0][:3]}:{s[1]}" for s in samples))
    time.sleep(1.5)
    s3 = r.sent()
    time.sleep(1.0)
    s4 = r.sent()
    v = r.voice()
    check(bool(v.get("mic")) and s4 > s3, "live test: the microphone is live again afterwards and the room is sent audio again",
          f"mic={v.get('mic')} sent {s3} -> {s4}")

    # --- cancel and a double request ---------------------------------------------------------
    pc = r.popen_ctl("voice", "test", "--seconds", "8")
    got = wait_for(lambda: r.voice().get("loopback", {}).get("state") == "recording", 8)
    check(bool(got), "a long test is recording")
    p2 = r.ctl("voice", "test", "--seconds", "2", timeout=20)
    check(p2.returncode != 0 and "already" in (p2.stderr + p2.stdout), "a second request is refused, with a reason",
          f"exit {p2.returncode} {p2.stderr.strip()[:140]!r}")
    check(r.voice().get("loopback", {}).get("state") == "recording", "the first test is not disturbed by the refused one")
    t0 = time.time()
    p3 = r.ctl("voice", "test", "--cancel", timeout=20)
    idle = wait_for(lambda: r.voice().get("loopback", {}).get("state") == "idle", 3)
    check(p3.returncode == 0 and bool(idle), "cancel stops the test and the state is idle", f"exit {p3.returncode} after {time.time() - t0:.1f} s")
    try:
        _, pce = pc.communicate(timeout=10)
    except subprocess.TimeoutExpired:
        pc.kill()
        _, pce = pc.communicate()
    check(pc.returncode != 0 and "cancel" in pce, "the cancelled test's own command does not claim success",
          f"exit {pc.returncode} {pce.strip()[:120]!r}")
    v = r.voice()
    check(bool(v.get("mic")), "after cancel the microphone is live as it was", f"mic={v.get('mic')}")
    s5 = r.sent()
    time.sleep(1.0)
    check(r.sent() > s5, "after cancel the room is sent audio again")

    # --- the requester dies mid-recording: a closed microphone is not left open ----------------
    r.ctl("session", "mic", "off")
    wait_for(lambda: r.captures() == [] and not r.voice().get("mic"), 8)
    pk = r.popen_ctl("voice", "test", "--seconds", "10")
    wait_for(lambda: r.voice().get("loopback", {}).get("state") == "recording" and r.captures() != [], 8)
    was_open = r.captures() != []
    pk.kill()
    pk.communicate()
    t0 = time.time()
    closed = wait_for(lambda: r.captures() == [], 7)
    check(was_open and bool(closed) and time.time() - t0 < 6.5,
          "the requester is killed mid-recording: the muted microphone closes within the lease",
          f"was open {was_open}, closed after {time.time() - t0:.1f} s")
    check(bool(wait_for(lambda: r.voice().get("loopback", {}).get("state") == "idle", 3)), "and the abandoned test is idle, not stuck",
          repr(r.voice().get("loopback")))
    check(not r.voice().get("mic"), "the mute state is as it was (muted)")

    # --- one lease per requester: a meter and a test do not end or prolong each other ----------
    # (microphone muted here). Each of these was wrong while both shared one monitor lease.
    pm = r.popen_ctl("voice", "level", "--json")  # a meter that goes on renewing its own lease
    time.sleep(0.5)
    pk = r.popen_ctl("voice", "test", "--seconds", "10")
    wait_for(lambda: r.voice().get("loopback", {}).get("state") == "recording", 8)
    pk.kill()
    pk.communicate()
    t0 = time.time()
    idle = wait_for(lambda: r.voice().get("loopback", {}).get("state") == "idle", 7)
    check(bool(idle) and time.time() - t0 < 6.5,
          "the test's requester is killed while a meter still renews: the recording is abandoned all the same",
          f"state {r.voice().get('loopback')} after {time.time() - t0:.1f} s")
    pm.send_signal(signal.SIGINT)
    pm.communicate(timeout=10)
    wait_for(lambda: r.captures() == [], 6)

    pt = r.popen_ctl("voice", "test", "--seconds", "6")
    wait_for(lambda: r.voice().get("loopback", {}).get("state") == "recording", 8)
    time.sleep(0.5)
    code, _lv = r.level_once()  # a meter comes and goes during the recording
    time.sleep(1.5)
    still = r.voice().get("loopback", {}).get("state")
    try:
        so, se = pt.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        pt.kill()
        so, se = pt.communicate()
    check(still == "recording" and pt.returncode == 0 and "done" in so,
          "a meter that comes and goes during a test does not cancel it: it records, plays and says done",
          f"state after the meter left {still!r}; exit {pt.returncode} {se.strip()[:120]!r}")
    wait_for(lambda: r.captures() == [], 6)

    pt = r.popen_ctl("voice", "test", "--seconds", "4")
    wait_for(lambda: r.voice().get("loopback", {}).get("state") == "playing", 12)
    time.sleep(1.2)  # the session's report lags; the recording ended, the microphone need with it
    during = r.captures()
    state = r.voice().get("loopback", {}).get("state")
    try:
        pt.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        pt.kill()
        pt.communicate()
    check(state == "playing" and during == [],
          "muted test: the microphone is closed while the recording plays back, not held through playback and after",
          f"state {state!r}, capture streams {during}")

    # --- the real voice panel (headless Godot) on this session ------------------------------------
    # The meter shows the tone while muted, holds the microphone only while it is on screen, the test
    # goes recording -> playing -> done, and muting during a test sends nothing to the room.
    if godot is None:
        print("  skip panel checks (no --godot)")
    else:
        click = vda.Click(rig, godot, client, r.senv, out)

        def line(snap: dict, node: str) -> list[str]:
            return next((l.split("|") for l in snap.get("dump", []) if l.startswith(node + "|")), [])

        def note(snap: dict) -> str:
            f = line(snap, "voice.test.note")
            return f[4] if len(f) > 4 else ""

        click.do("show", True, wait=60)  # the popup is open: that is what holds the meter
        snap = click.do("snapshot", wait=60)
        check(bool(snap) and snap["dump"][0].split("|")[2] == "own", "the panel opens on its first tab, connected to the session", snap["dump"][0] if snap else "no answer")
        r.ctl("session", "mic", "off")
        wait_for(lambda: not r.voice().get("mic"), 5)
        sent_p = r.sent()

        def meter_value():
            f = line(click.do("snapshot"), "voice.meter")
            try:
                return float(f[3])
            except (IndexError, ValueError):
                return None

        got = wait_for(lambda: (lambda x: x if x is not None and abs(x - TONE_RMS_DB) <= 3.0 else None)(meter_value()), 15, 0.3)
        check(got is not None, f"the panel's meter tracks the injected tone while muted (within 3 dB of {TONE_RMS_DB:.1f})", f"reads {meter_value()}")
        check(not r.voice().get("mic") and r.sent() == sent_p, "the meter moved while muted and nothing was sent to the room",
              f"mic={r.voice().get('mic')} sent {sent_p} -> {r.sent()}")
        check(r.captures() != [], "while the meter is on screen the microphone stream is held open (muted)", ", ".join(r.captures()))
        click.do("press", node="tab.volumes")
        # The tab's own meter lease is let go (test-room-menu.gd checks that against the session), but
        # while muted the mute hint holds the stream by its own requester id, so it stays open.
        time.sleep(4.5)  # past the 3 s lease
        check(r.captures() != [], "the volumes tab shows no meter, but the mute hint still holds the muted microphone open (its own lease)", ", ".join(r.captures()))
        click.do("press", node="tab.own")
        check(bool(wait_for(lambda: r.captures() != [], 6)), "back on the first tab the meter holds it again")

        # --- the mute hint, with the menu closed: muted + speech shows it, silence fades it, unmuted shows nothing
        def hint():
            f = line(click.do("snapshot"), "hud")
            return (f[2] == "1", f[4]) if len(f) > 4 else (False, "")

        click.do("show", False)  # the menu is closed: only the hint is on screen
        sent_h = r.sent()
        shown = wait_for(lambda: hint() == (True, "speaking_muted") or None, 8, 0.2)
        check(bool(shown), "muted, menu closed, speech-level input: the hint is visible (You are muted)", f"hint {hint()}")
        check(r.captures() != [] and not r.voice().get("mic"), "the hint holds the capture stream open while muted (the answer to: is the device already open)", ", ".join(r.captures()))
        check(r.sent() == sent_h, "nothing reached the room while the hint showed", f"sent {sent_h} -> {r.sent()}")
        feeder.kill()
        t_stop = time.time()
        gone = wait_for(lambda: (not hint()[0]) or None, 6, 0.1)
        took = time.time() - t_stop
        check(bool(gone) and took <= 3.0, "the speech stops: the hint is gone within 3 s (hold 0.8 s + fade 0.6 s + level and frame latency)", f"after {took:.1f} s, hint {hint()}")
        time.sleep(1.5)
        check(r.captures() != [], "with no speech and still muted the stream stays open for the hint (this is what the owner is asked about)", ", ".join(r.captures()))
        check(r.sent() == sent_h, "and still nothing was sent", f"sent {sent_h} -> {r.sent()}")
        feeder = vda.start_feeder(rig, env, wav, SOURCE)
        click.do("mic", True)  # unmute with the tone in
        # A change of mute shows the hint on purpose ("Mic on", 1.5 s): assert that pulse, then that
        # speech-level input while unmuted never shows "You are muted".
        pulse = wait_for(lambda: hint() == (True, "unmuted") or None, 3, 0.1)
        check(bool(pulse), "unmuting shows the one-off change pulse (Mic on), as intended", f"hint {hint()}")
        gone_p = wait_for(lambda: (not hint()[0]) or None, 5, 0.1)
        check(bool(gone_p), "the pulse ends by itself while the speech goes on", f"hint {hint()}")
        seen = set()
        end = time.time() + 2.0
        while time.time() < end:
            seen.add(hint())
            time.sleep(0.1)
        check(seen == {(False, "")}, "unmuted with speech-level input: no hint after the pulse", f"saw {sorted(seen)}")
        click.do("mic", False)
        wait_for(lambda: not r.voice().get("mic"), 10)
        click.do("show", True, wait=60)

        # live, then a test, then mute during it
        click.do("mic", True)
        wait_for(lambda: r.voice().get("mic") and r.captures() != [], 15)
        s1 = r.sent()
        time.sleep(1.0)
        check(r.sent() > s1, "control: live with a tone in, the room is sent audio", f"sent {s1} -> {r.sent()}")
        click.do("press", node="voice.test")
        seq: list[str] = []
        sent_during: list[tuple[str, int]] = []
        muted_at = None
        end = time.time() + 25
        while time.time() < end:
            sn = click.do("snapshot")
            n = note(sn)
            kind = "recording" if n.startswith("Recording") else "playing" if n.startswith("Playing") else "done" if n.startswith("Done") else ""
            if kind and (not seq or seq[-1] != kind):
                seq.append(kind)
            if kind in ("recording", "playing"):
                sent_during.append((kind, r.sent()))
            if kind == "recording" and muted_at is None:
                rm = click.do("mic", False)  # mute while the test runs
                muted_at = len(sent_during)
            if kind == "done":
                break
            time.sleep(0.1)
        check(seq == ["recording", "playing", "done"], "the test button goes recording, playing, done", " -> ".join(seq))
        steady = [v for _, v in sent_during[(muted_at or 0) + 3:]]
        check(len(steady) >= 4 and len(set(steady)) == 1, "muting during the test: nothing is sent to the room while it records and plays back",
              f"{len(steady)} samples, sent values {sorted(set(steady))}")
        v = r.voice()
        check(not v.get("mic"), "after the test the microphone is muted, as the person left it", f"mic={v.get('mic')}")
        sn = click.do("snapshot")
        check(line(sn, "voice.test")[3:5] == ["", "Test mic"], "the test button is back to Test mic", repr(line(sn, "voice.test")))
        # Two clients of the same kind: a second panel (another process) holds the meter too; the
        # first one closing must not take the second's lease with it (they ask under different names).
        click2 = vda.Click(rig, godot, client, r.senv, out, name="click2")
        click2.do("show", True, wait=60)
        click2.do("snapshot", wait=60)
        time.sleep(1.5)  # its first lease is in
        click.do("free")
        gaps = 0
        for _ in range(25):
            if r.captures() == []:
                gaps += 1
            time.sleep(0.1)
        check(gaps == 0, "one client closing its menu does not take the other's meter lease with it", f"{gaps} samples with no capture stream")
        # leaving: the panel process ends, its meter lease is RELEASED (not left to lapse: the lease
        # lasts 3 s, so a stream that is closed in well under that was let go on the way out)
        t0 = time.time()
        click2.do("quit", wait=1)  # (no answer comes: the process ends; this waits its full second)
        closed = wait_for(lambda: r.captures() == [], 8, 0.05)
        took = time.time() - t0
        check(bool(closed) and took < 2.0, "the panel exits: its meter lease is released at once, not left to expire in 3 s",
              f"after {took:.1f} s: {', '.join(r.captures())}")

    # --- no device ---------------------------------------------------------------------------
    server = next(p for p in rig.procs if getattr(p, "pname", "") == "pipewire-pulse")
    server.terminate()
    server.wait(timeout=10)
    wait_for(lambda: not r.voice().get("audio_open"), 15)
    pf = r.ctl("voice", "test", "--seconds", "2", timeout=40)
    reason = pf.stderr.strip()
    check(pf.returncode != 0 and len(reason) > len("prim ctl: loopback test failed: ") + 3,
          "no device: the test fails with a reason", f"exit {pf.returncode} {reason[:160]!r}")
    code, lv = r.level_once()
    check(code != 0 and lv.get("present") is False, "no device: the meter reports absent, not zero", f"exit {code} {lv}")
    check(r.voice().get("mic_level") is None, "no device: the session reports no mic_level")
    r.ctl("session", "quit", timeout=30)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--prim", default=str(vda.ROOT / "target/debug/prim"))
    ap.add_argument("--out", default=None)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--godot", default=None, help="a Godot binary: also drive the real voice panel (needs the native extension staged in --client)")
    ap.add_argument("--client", default=str(vda.ROOT / "client"), help="the Godot project directory (default: the repo's client/)")
    ap.add_argument("--leak", action="store_true", help="deliberate fault: the loopback leaks the microphone to the room")
    a = ap.parse_args()
    prim = Path(a.prim).resolve()
    if not prim.exists():
        print(f"no such binary: {prim}", file=sys.stderr)
        return 2
    for tool in ("pipewire", "wireplumber", "pipewire-pulse", "pw-cat", "pw-link", "pactl", "parec"):
        if not shutil.which(tool):
            print(f"{tool} is not on PATH; this check needs PipeWire installed (it runs a private one)", file=sys.stderr)
            return 2
    if a.out:
        parent = Path(a.out)
        parent.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(prefix="vm-", dir=parent))
    else:
        out = Path(tempfile.mkdtemp(prefix="prim-vm-out-"))
    rig = ht.Rig("vm", out_dir=out)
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
    print(f"voice meter and loopback test{' (LEAK FAULT ON)' if a.leak else ''}: {prim}")
    try:
        if vda.start_servers(rig, env):
            run(rig, prim, env, out, a.leak, a.godot, Path(a.client))
    finally:
        try:
            rig.teardown(prim=prim)
            check(True, "teardown left no process or directory behind")
        except SystemExit as e:
            check(False, "teardown left no process or directory behind", str(e))
    ok = bool(vda.results) and all(x[0] for x in vda.results)
    print(f"RESULT {'PASS' if ok else 'FAIL'}")
    if not a.keep and not a.out and ok:
        shutil.rmtree(out, ignore_errors=True)
    else:
        print(f"logs: {out}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
