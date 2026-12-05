#!/usr/bin/env python3
"""Device choice and volumes in the voice menu, against real audio on a private PipeWire.

  tools/test-voice-devices.py [--prim PATH] [--out DIR] [--keep] [--fault NAME]

Two `prim session`s (A: the person under test, on real devices of a PRIVATE PipeWire; B: a talker
that sends a 440 Hz tone and records what it hears to a wav) are in one loopback room. The private
graph holds two sinks and two sources (plus one of each that never opens, for the failure case); a
523 Hz and an 880 Hz tone are fed into the two sources like two people talking into two microphones.
No real device is visible to the graph and nothing outside the private runtime dir is touched.

Checks (the property S judges by, one check each):
  devices      lists carry stable ids, names and the system default
  output       switching the speakers moves the 440 Hz tone from one sink's monitor to the other
               within a second, and it stops on the old one
  input        switching the microphone moves the capture stream and what B hears (523 -> 880 Hz)
  volume       the voice volume and one person's volume change the measured level by the expected dB,
               a separate stream on the same sink (the media stand-in) does not move
  failed       a device that will not open leaves the old one working, selected, and says why
  muted        switching the microphone while muted opens no capture stream and sends nothing
  persistence  after the session is quit and started again the choices are still there and used

`--fault NAME` runs the same flow with one of voice's deliberate faults (PRIM_VOICE_TEST_FAULT:
ignore-switch, no-persist, no-gain, open-on-switch, no-rollback); the check that guards it must then
FAIL (that is the red run; the unfaulted run is the green one). Exit 0 only when every check passed.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import math
import os
import re
import shutil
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
sys.modules["vda"] = vda
_spec.loader.exec_module(vda)

N_SINK2, N_SRC2, N_BADSINK, N_BADSRC = "prim-test-sink2", "prim-test-source2", "prim-test-sinkbad", "prim-test-sourcebad"
vda.NODES[N_SINK2] = ("Audio/Sink", 2000, None)
vda.NODES[N_SRC2] = ("Audio/Source/Virtual", 2000, None)
vda.NODES[N_BADSINK] = ("Audio/Sink", 1000, None)
vda.NODES[N_BADSRC] = ("Audio/Source/Virtual", 1000, None)
# voice's stable ids are the backend's: "pulseaudio:" and the node name.
ID = "pulseaudio:"
SINK, SINK2, BADSINK = ID + vda.SINK, ID + N_SINK2, ID + N_BADSINK
SRC, SRC2, BADSRC = ID + vda.SOURCE, ID + N_SRC2, ID + N_BADSRC
# Keep the 24-bit source out of the way of "the default": it is not used here.
F_A, F_B, F_C = 523.0, 880.0, 330.0  # microphone 1, microphone 2, the media stand-in
TALK = 440.0  # what B says
RATE = 48000
check = vda.check


def amp(xs, freq: float) -> float:
    """Amplitude of `freq` in `xs`."""
    return 2.0 * math.sqrt(max(vda.goertzel(xs, RATE, freq), 0.0)) if xs else 0.0


def db(a: float, b: float) -> float:
    return 20.0 * math.log10(max(a, 1e-9) / max(b, 1e-9))


class Rec:
    """A continuous mono recording of one sink's monitor (raw f32)."""

    def __init__(self, rig, penv, src):
        self.path = Path(rig.rt) / f"rec-{src}.f32"
        f = open(self.path, "wb")
        p = subprocess.Popen(["parec", f"--device={src}.monitor", "--raw", "--format=float32le", f"--rate={RATE}",
                              "--channels=1", "--latency-msec=20"], env=rig.env(penv), stdout=f, stderr=subprocess.DEVNULL,
                             stdin=subprocess.DEVNULL, start_new_session=True)
        p.pname = "parec"
        rig.procs.append(p)

    def tail(self, secs: float = 0.5):
        try:
            b = self.path.read_bytes()
        except OSError:
            return []
        n = len(b) // 4
        k = min(n, int(secs * RATE))
        return list(struct.unpack(f"<{k}f", b[(n - k) * 4: n * 4])) if k else []

    def level(self, freq: float, secs: float = 0.5) -> float:
        return amp(self.tail(secs), freq)


def wav_tail(path: Path, secs: float = 0.6):
    """Left channel of the last `secs` of a stereo f32 wav that is still being written."""
    try:
        raw = path.read_bytes()
    except OSError:
        return []
    i = raw.find(b"data")
    if i < 0:
        return []
    body = raw[i + 8:]
    n = len(body) // 8
    k = min(n, int(secs * RATE))
    if not k:
        return []
    fr = struct.unpack(f"<{2 * k}f", body[(n - k) * 8: n * 8])
    return list(fr[0::2])


def silence_wav(path: Path, secs: int = 300) -> None:
    """Zeros: a stream that keeps a null sink running, so its monitor always carries fresh samples."""
    import wave
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(b"\0\0" * RATE * secs)


def feed(rig, env, wav: Path, name: str, target: str):
    """Play `wav` into the null source `target`, as a node of its own name (two feeders must not share port names)."""
    rig.spawn(name, ["pw-cat", "--playback", "-P", "{ node.autoconnect = false node.name = %s }" % name, wav], env)
    if not vda.wait_for(lambda: f"{name}:output_MONO" in vda.sh(["pw-link", "-o"], env).stdout, 10):
        return False
    for ch in ("FL", "FR"):
        vda.sh(["pw-link", f"{name}:output_MONO", f"{target}:input_{ch}"], env)
    return True


def caps(penv) -> list[str]:
    """Sources the voice process captures from, as voice's ids (the test's own recorders read monitors: not counted)."""
    return [ID + n for n in vda.source_of_capture(penv) if not n.endswith(".monitor")]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--prim", default=str(vda.ROOT / "target/debug/prim"))
    ap.add_argument("--out", default=None)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--fault", default="", help="run with a deliberate voice fault (the guarding check must FAIL)")
    a = ap.parse_args()
    prim = Path(a.prim).resolve()
    if not prim.exists():
        print(f"no such binary: {prim}", file=sys.stderr)
        return 2
    for tool in ("pipewire", "wireplumber", "pipewire-pulse", "pw-cat", "pw-link", "pactl", "parec"):
        if not shutil.which(tool):
            print(f"{tool} is not on PATH", file=sys.stderr)
            return 2
    if a.out:
        Path(a.out).mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(prefix="vdev-", dir=a.out))
    else:
        out = Path(tempfile.mkdtemp(prefix="prim-vdev-out-"))
    rig = ht.Rig("vdev", out_dir=out)
    env = rig.env()
    rt = rig.rt
    env.update({
        "XDG_RUNTIME_DIR": str(rt), "XDG_CONFIG_HOME": str(rt / "cfg"), "XDG_STATE_HOME": str(out / "state"),
        "XDG_CACHE_HOME": str(rt / "cache"), "DBUS_SESSION_BUS_ADDRESS": f"unix:path={rt}/no-bus",
    })
    for k in ("PULSE_SERVER", "PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "PULSE_RUNTIME_PATH", "ALSA_CONFIG_PATH", "ALSA_PLUGIN_DIR"):
        env.pop(k, None)
    print(f"voice devices and volumes: {prim}" + (f"  [fault: {a.fault}]" if a.fault else ""))
    try:
        if vda.start_servers(rig, env):
            run(rig, prim, env, out, a.fault)
    finally:
        try:
            rep = rig.teardown(prim=prim)
            left = ht.verify_clean(rig.token, [rig.rt])
            check(not left and not rep.get("survivors") and not rep.get("leftover_dirs"),
                  "teardown left no process or directory behind", f"{left} {rep}")
        except SystemExit as e:
            check(False, "teardown left no process or directory behind", str(e))
    bad = [r for r in vda.results if not r[0]]
    ok = bool(vda.results) and not bad
    print(f"RESULT {'PASS' if ok else 'FAIL'}" + (f" (fault {a.fault}: failed " + "; ".join(r[1] for r in bad) + ")" if a.fault and bad else ""))
    if not a.keep and not a.out and ok:
        shutil.rmtree(out, ignore_errors=True)
    else:
        print(f"logs: {out}")
    return 0 if ok else 1


def run(rig, prim: Path, env: dict, out: Path, fault: str) -> None:
    rt = Path(env["XDG_RUNTIME_DIR"])
    penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native"}
    real = str(prim)
    wrap = rt / "prim-wrap"
    wrap.write_text(f"""#!/bin/sh
# B: the sessions start voices through PRIM_BIN; B talks a tone and writes what it hears
if [ "$1" = voice ]; then
  exec {real} "$@" --capture tone:{int(TALK)} --output wav:{out}/b.wav
fi
exec {real} "$@"
""")
    wrap.chmod(0o755)
    envs: dict[str, dict] = {}

    def make(n: str, binp: str, extra: dict | None = None):
        d = rt / n
        d.mkdir()
        e = {k: v for k, v in env.items() if k not in ("PRIM_SOCKET", "PRIM_EVENT_LOG", "PRIM_SESSION_VOICE_TEST", "PRIM_UI_VOICE_TEST")}
        e.update(PRIM_SOCKET=str(d / "room.sock"), PRIM_BIN=binp, XDG_STATE_HOME=str(rt / f"{n}-state"),
                 XDG_DATA_HOME=str(rt / f"{n}-data"), PRIM_AUDIO_SETTINGS=str(d / "audio.json"), PRIM_NAME=f"vdev-{n}")
        e.update(extra or {})
        envs[n] = e
        rig.add_session(d / "room.sock", e)

    a_extra = {"PRIM_VOICE_TEST_FAIL_OPEN": f"{BADSINK},{BADSRC}"}
    if fault:
        a_extra["PRIM_VOICE_TEST_FAULT"] = fault
    make("a", real, a_extra)
    make("b", str(wrap))
    asock = Path(envs["a"]["PRIM_SOCKET"])
    audio_json = Path(envs["a"]["PRIM_AUDIO_SETTINGS"])

    def ctl(n, *args, timeout=40):
        return subprocess.run([prim, "ctl", "--socket", envs[n]["PRIM_SOCKET"], *args], env=envs[n], text=True,
                              capture_output=True, timeout=timeout)

    def ctl_json(n, *args):
        r = ctl(n, *args)
        try:
            return json.loads(r.stdout)
        except ValueError:
            sys.exit(f"ctl {n} {args}: rc={r.returncode} {r.stdout!r} {r.stderr!r}")

    def devs() -> dict:
        r = ctl("a", "voice", "devices", "--json")
        try:
            return json.loads(r.stdout)
        except ValueError:
            return {}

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

    # Two microphones talking: a tone into each null source.
    f1, f2 = out / "mic1.wav", out / "mic2.wav"
    vda.write_tone_wav(f1, 120, F_A)
    vda.write_tone_wav(f2, 120, F_B)
    # The feeders use the same pw-cat port names: link one at a time.
    feed(rig, env, f1, "feed-mic1", vda.SOURCE)
    feed(rig, env, f2, "feed-mic2", N_SRC2)
    z = out / "zero.wav"
    silence_wav(z)
    for n in (vda.SINK, N_SINK2):  # keep both sinks running (a suspended null sink's monitor goes stale)
        rig.spawn(f"keep-{n}", ["pw-cat", "--playback", "--target", n, z], env)
    recs = {SINK: Rec(rig, penv, vda.SINK), SINK2: Rec(rig, penv, N_SINK2)}

    # --- the room ----------------------------------------------------------------------------
    for n in ("a", "b"):
        ctl_json(n, "session", "ensure")
        ctl_json(n, "session", "voice", "on")
    off = ["--relay=none", "--bind=127.0.0.1:0"]

    def peer_addr_of(n):
        log = rt / f"{n}-state/prim/session/room.log"
        end = time.time() + 20
        while time.time() < end:
            txt = log.read_text(errors="replace") if log.exists() else ""
            k, l = re.search(r"^member (\w+)$", txt, re.M), re.search(r"^listen (127\.\S+)$", txt, re.M)
            if k and l:
                return [f"--peer-addr={k.group(1)}={l.group(1)}"]
            time.sleep(0.2)
        sys.exit(f"{n}: no member/listen line")

    ctl_json("a", "session", "create", "devices", *off)
    peer = peer_addr_of("a")
    sta = wait_open("a")
    tok = ctl("a", "invite").stdout.strip()
    ctl_json("b", "session", "join", tok, *off, *peer)
    stb = wait_open("b")
    ctl("b", "voice", "unmute")
    (out / "status-a.json").write_text(json.dumps(sta, indent=1))
    (out / "status-b.json").write_text(json.dumps(stb, indent=1))

    def me_of(st):
        """This session's own member key, from a status (`self`/`me` as a key, or a member flagged self)."""
        for f in ("self", "me"):
            if isinstance(st.get(f), str):
                return st[f]
            if isinstance(st.get(f), dict) and st[f].get("key"):
                return st[f]["key"]
        return next((m["key"] for m in st["members"] if m.get("self")), None)

    key_a, key_b = me_of(sta), me_of(stb)
    if not key_b or key_b == key_a:
        key_b = next((m["key"] for m in sta["members"] if m["key"] != key_a), None)
    def a_members():
        try:
            return json.loads(ctl("a", "status", "--json").stdout)["members"]
        except (ValueError, KeyError):
            return []

    wait_ = vda.wait_for(lambda: any(m["key"] == key_b for m in a_members()), 20)
    check(bool(key_b) and key_b != key_a and bool(wait_),
          "room: A sees B as another member", f"A {key_a}, B {key_b}")
    wait = vda.wait_for

    # 1. devices -----------------------------------------------------------------------------
    st = wait(lambda: (lambda d: d if d.get("outputs") else None)(devs()), 20) or {}
    (out / "devices.json").write_text(json.dumps(st, indent=1))
    outs = {d["id"]: d for d in st.get("outputs", [])}
    ins = {d["id"]: d for d in st.get("inputs", [])}
    check(SINK in outs and SINK2 in outs and SRC in ins and SRC2 in ins,
          "devices: both sinks and both sources are listed with their stable ids",
          f"outputs {list(outs)}, inputs {list(ins)}")
    check(bool(outs.get(SINK, {}).get("default")) and not outs.get(SINK2, {}).get("default") and st.get("output", {}).get("selected") is None,
          "devices: the system default is marked and nothing is selected yet (follows the default)")
    check(all(d.get("name") for d in list(outs.values()) + list(ins.values())), "devices: every device has a name a person can read")

    # B's tone plays on the default speakers.
    heard = wait(lambda: recs[SINK].level(TALK) > 0.03, 20)
    check(bool(heard), "B's voice plays on the default speakers", f"{recs[SINK].level(TALK):.3f} at {TALK:.0f} Hz")
    base = recs[SINK].level(TALK, 1.0)

    # 2. output switch ------------------------------------------------------------------------
    t0 = time.time()
    r = ctl("a", "voice", "output", SINK2)
    took = time.time() - t0
    moved = wait(lambda: recs[SINK2].level(TALK, 0.3) > 0.4 * base, 1.0, 0.1)
    time.sleep(0.9)
    old = recs[SINK].level(TALK, 0.5)
    new = recs[SINK2].level(TALK, 0.5)
    check(r.returncode == 0 and bool(moved) and new > 0.6 * base,
          "output: the tone appears on the new speakers within a second of the switch",
          f"rc={r.returncode} took {took:.2f}s, new {new:.3f} (before {base:.3f}) {r.stderr.strip()[:100]}")
    check(old < 0.05 * base, "output: the tone stops on the old speakers", f"old {old:.4f}")
    check(devs().get("output", {}).get("selected") == SINK2, "output: the session reports the new selection")

    # 3. input switch (microphone on) ---------------------------------------------------------
    bw = out / "b.wav"
    ctl("a", "voice", "unmute")
    wait(lambda: caps(penv), 15)
    first = caps(penv)
    heard1 = wait(lambda: amp(wav_tail(bw), F_A) > 0.03, 15)
    check(first == [SRC] and bool(heard1), "input: the default microphone is metered and sent (B hears 523 Hz)",
          f"capture on {first}, B hears {amp(wav_tail(bw), F_A):.3f} @523, {amp(wav_tail(bw), F_B):.3f} @880")
    r = ctl("a", "voice", "input", SRC2)
    heard2 = wait(lambda: amp(wav_tail(bw, 0.4), F_B) > 0.03 and amp(wav_tail(bw, 0.4), F_A) < 0.01, 4.0, 0.1)
    now = caps(penv)
    check(r.returncode == 0 and now == [SRC2] and bool(heard2),
          "input: after the switch the new microphone is the one captured and sent",
          f"rc={r.returncode} capture on {now}, B hears {amp(wav_tail(bw, 0.4), F_A):.3f} @523, {amp(wav_tail(bw, 0.4), F_B):.3f} @880")
    lv = vda.mic_peak(asock.parent / "voice.levels", 1.0)
    check(lv > 0.02, "input: the microphone meter follows the new microphone", f"peak {lv:.3f}")

    # 4. volumes ------------------------------------------------------------------------------
    media = out / "media.wav"
    vda.write_tone_wav(media, 120, F_C)
    rig.spawn("media", ["pw-cat", "--playback", "--target", N_SINK2, media], env)
    time.sleep(1.5)

    def settle_level(freq, secs=0.6):
        time.sleep(0.9)
        return recs[SINK2].level(freq, secs)

    ref_v = settle_level(TALK)
    ref_m = recs[SINK2].level(F_C, 0.6)
    check(ref_v > 0.05 and ref_m > 0.02, "volume: the voice and the media stand-in are both audible to measure",
          f"voice {ref_v:.3f}, media {ref_m:.3f}")
    rows = []

    def step(name, args, want_db, tol=1.0):
        ctl("a", "voice", *args)
        v = settle_level(TALK)
        m = recs[SINK2].level(F_C, 0.6)
        got = db(v, ref_v)
        mm = db(m, ref_m)
        ok = abs(got - want_db) <= tol and abs(mm) <= 0.7
        rows.append(f"{name}: {got:+.2f} dB (want {want_db:+.1f}), media {mm:+.2f} dB")
        return ok

    ok = step("voice 50", ["volume", "50"], -6.02)
    ok &= step("voice 200", ["volume", "200"], +6.0)
    ok &= step("voice 25", ["volume", "25"], -12.04)
    ok &= step("voice 0", ["volume", "0"], -60.0, tol=60.0)  # silence is checked below
    silent = recs[SINK2].level(TALK, 0.6)
    ok &= step("voice 100", ["volume", "100"], 0.0, 0.7)
    check(ok, "volume: the voice volume changes what is heard by the expected dB and leaves media alone", "; ".join(rows))
    check(silent < 0.02 * ref_v, "volume: 0 is silent", f"{silent:.4f} vs {ref_v:.3f}")
    rows.clear()
    ok = step("person 25", ["person-volume", key_b, "25"], -12.04)
    ok &= step("person 200", ["person-volume", key_b, "200"], +6.0)
    ok &= step("person 100", ["person-volume", key_b, "100"], 0.0, 0.7)
    check(ok, "volume: one person's volume changes how loud they are by the expected dB, media unchanged", "; ".join(rows))
    # What persistence will check at the end.
    ctl("a", "voice", "volume", "70")
    ctl("a", "voice", "person-volume", key_b, "25")

    # 5. a failed switch leaves the old device working ---------------------------------------------
    time.sleep(1.0)
    before = recs[SINK2].level(TALK, 0.6)
    r = ctl("a", "voice", "output", BADSINK)
    time.sleep(1.0)
    d = devs()
    still = recs[SINK2].level(TALK, 0.6)
    check(r.returncode != 0 and d.get("output", {}).get("selected") == SINK2 and still > 0.5 * before,
          "failed: a speaker that will not open is refused, the old speakers keep playing and stay selected",
          f"rc={r.returncode} {r.stderr.strip()[:120]!r} selected {d.get('output', {}).get('selected')}, level {still:.3f} (was {before:.3f})")
    check(bool(d.get("notice")) and "did not open" in d.get("notice", ""), "failed: the reason is in the notice", d.get("notice", ""))
    saved = json.loads(audio_json.read_text()) if audio_json.exists() else {}
    check((saved.get("output") or {}).get("id") == SINK2, "failed: the saved choice is still the old speakers", str(saved.get("output")))
    r = ctl("a", "voice", "input", BADSRC)
    time.sleep(0.8)
    d = devs()
    check(r.returncode != 0 and d.get("input", {}).get("selected") == SRC2 and caps(penv) == [SRC2]
          and amp(wav_tail(bw, 0.4), F_B) > 0.03,
          "failed: a microphone that will not open leaves the old one captured and sent",
          f"rc={r.returncode} selected {d.get('input', {}).get('selected')} capture {caps(penv)}")

    # 6. muted: switching the microphone sends nothing and opens nothing -----------------------
    ctl("a", "voice", "mute")
    wait(lambda: caps(penv) == [], 8)
    time.sleep(1.0)
    quiet0 = max(amp(wav_tail(bw, 0.5), F_A), amp(wav_tail(bw, 0.5), F_B))
    seen: list[list[str]] = []
    r = ctl("a", "voice", "input", SRC)
    for _ in range(12):
        seen.append(caps(penv))
        time.sleep(0.15)
    quiet1 = max(amp(wav_tail(bw, 0.5), F_A), amp(wav_tail(bw, 0.5), F_B))
    check(r.returncode == 0 and all(s == [] for s in seen) and devs().get("input", {}).get("selected") == SRC,
          "muted: switching the microphone is accepted but opens no capture stream",
          f"rc={r.returncode} streams seen {sorted({tuple(s) for s in seen})}")
    check(quiet0 < 0.01 and quiet1 < 0.01, "muted: nothing is sent to the room during the switch", f"B hears {quiet0:.4f} before, {quiet1:.4f} after")

    # 6b. a microphone chosen while nothing is open, that will not open later, must not wedge voice ----
    r = ctl("a", "voice", "input", BADSRC)
    accepted = r.returncode == 0 and devs().get("input", {}).get("selected") == BADSRC and caps(penv) == []
    ctl("a", "voice", "unmute")
    came = wait(lambda: caps(penv) == [SRC], 12)
    heard_a = wait(lambda: amp(wav_tail(bw, 0.4), F_A) > 0.03, 8)
    d = devs()
    st = json.loads(ctl("a", "voice", "status", "--json").stdout or "{}")
    check(accepted and bool(came) and bool(heard_a) and d.get("input", {}).get("selected") is None and st.get("audio_open") is True,
          "wedge: a microphone that fails at its first open falls back to the system default, capture and voice work",
          f"accepted={accepted} capture {caps(penv)} selected {d.get('input', {}).get('selected')} audio_open {st.get('audio_open')} "
          f"B hears {amp(wav_tail(bw, 0.4), F_A):.3f} @523")
    check("could not use the microphone" in d.get("notice", "") and "system default" in d.get("notice", ""),
          "wedge: the failure is shown as a notice", d.get("notice", ""))
    ctl("a", "voice", "input", SRC)
    ctl("a", "voice", "mute")
    wait(lambda: caps(penv) == [], 8)

    # 6c. a choice that cannot be written down is said so, and the switch still worked --------------
    keep = audio_json.with_name("audio.json.keep")
    audio_json.rename(keep)
    audio_json.mkdir()
    r = ctl("a", "voice", "output", SINK)
    time.sleep(1.0)
    d = devs()
    check(r.returncode == 0 and d.get("output", {}).get("selected") == SINK and "could not save" in d.get("notice", ""),
          "save: when the choice cannot be written the switch still works and the notice says it could not be saved",
          f"rc={r.returncode} selected {d.get('output', {}).get('selected')} notice {d.get('notice')!r}")
    audio_json.rmdir()
    keep.rename(audio_json)
    ctl("a", "voice", "output", SINK2)
    time.sleep(1.0)

    # 7. persistence across a session restart -------------------------------------------------
    saved = json.loads(audio_json.read_text()) if audio_json.exists() else {}
    ctl("a", "session", "quit", timeout=30)
    wait(lambda: not (asock.parent / "session.sock").exists(), 10)
    time.sleep(1.0)
    rig.add_session(asock, envs["a"])
    rig.spawn("session-a2", [prim, "session", "--socket", asock], envs["a"])
    if not wait(lambda: (asock.parent / "session.sock").exists(), 10):
        check(False, "persistence: the session starts again")
        return
    ctl_json("a", "session", "create", "devices-again", *off)
    wait_open("a")
    d = wait(lambda: (lambda x: x if x.get("outputs") and x.get("output", {}).get("active") else None)(devs()), 25) or devs()
    sinks = {}
    for line in vda.sh(["pactl", "list", "short", "sinks"], penv).stdout.splitlines():
        c = line.split("\t")
        if len(c) > 1:
            sinks[c[0]] = c[1]
    (out / "sink-inputs.txt").write_text(vda.sh(["pactl", "list", "sink-inputs"], penv).stdout)
    on_sink = []
    for blk in vda.sh(["pactl", "list", "sink-inputs"], penv).stdout.split("Sink Input #")[1:]:
        m = re.search(r"^\s*Sink:\s*(\d+)", blk, re.M)
        # Voice's own stream: any that the test's own pw-cat players did not make.
        if m and "pw-cat" not in blk:
            on_sink.append(ID + sinks.get(m.group(1), "?"))
    from_pct = lambda p: round(2000 * math.log10(p / 100))
    check(d.get("output", {}).get("selected") == SINK2 and d.get("input", {}).get("selected") == SRC
          and d.get("voice_cdb") == from_pct(70) and d.get("people", {}).get(key_b) == from_pct(25),
          "persistence: after a restart the speakers, microphone, voice volume and person volume are still chosen",
          f"output {d.get('output')}, input {d.get('input')}, voice_cdb {d.get('voice_cdb')}, people {d.get('people')}; file {saved}")
    check(SINK2 in on_sink and SINK not in on_sink, "persistence: the restarted voice plays on the saved speakers",
          f"playback streams on {on_sink}")
    ctl("a", "session", "quit", timeout=30)


if __name__ == "__main__":
    sys.exit(main())
