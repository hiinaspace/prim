#!/usr/bin/env python3
"""Record what the real session reports about voice, through the states the panel must handle.

  tools/record-voice-states.py --prim PATH --out DIR [--keep]

Runs on a Linux desktop with PipeWire, the same private-graph rig as tools/test-voice-desktop-audio.py
(its own PipeWire, no real device, nothing of the desktop session touched). Starts `prim session`,
a one-person room and its voice process, polls `prim ctl session status` four times a second, and
walks through: starting up, muted, live, deafened, the sound server going away (device error), a
microphone that does not exist (no device), the voice process being killed (restart), and the voice
process frozen for a few seconds (owner unavailable). Each stretch is written to DIR/fixtures/<name>.json
in the format crates/prim-view/tests/fixtures.rs replays:

  {"name", "title", "source", "frames": [{"t_ms", "ok", "voice": <VoiceState>|null}], "phases": [...]}

`ok` is false when the status call itself failed (no answer from the session). `phases` is left
empty: fill it from the replay test, which prints what it saw.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
import shutil
import signal
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import harness_teardown as ht  # noqa: E402

spec = importlib.util.spec_from_file_location("vda", HERE / "test-voice-desktop-audio.py")
vda = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vda)  # reuses its private-PipeWire rig and helpers; its main() does not run

SAMPLE_EVERY = 0.25
NO_DEVICE_MARKS: dict = {}
# Stretches that go on unchanged are cut short.
LIMIT_S = {"lease_busy": 9.0, "no_device": 8.0}


class Recorder(threading.Thread):
    def __init__(self, prim: Path, env: dict):
        super().__init__(daemon=True)
        self.prim, self.env = prim, env
        self.samples: list[tuple[float, bool, dict | None]] = []
        self.stop = False

    def run(self):
        while not self.stop:
            t0 = time.time()
            st = vda.session_status(self.prim, self.env)
            ok = bool(st)
            self.samples.append((t0, ok, (st.get("voice") if ok else None) or None))
            time.sleep(max(0.0, SAMPLE_EVERY - (time.time() - t0)))

    def slice(self, a: float, b: float):
        return [s for s in self.samples if a <= s[0] <= b]


def compress(rows, origin: float):
    """Keep a frame when the report changed, and at least every 1.5 s, so a fixture stays small."""
    out, last_v, last_t = [], object(), -1e9
    for i, (t, ok, v) in enumerate(rows):
        key = (ok, json.dumps(v, sort_keys=True))
        if key != last_v or t - last_t >= 1.5 or i == len(rows) - 1:
            out.append({"t_ms": int(round((t - origin) * 1000)), "ok": ok, "voice": v})
            last_v, last_t = key, t
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--prim", required=True)
    ap.add_argument("--out", required=True, help="parent directory; a new directory is made inside it")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--no-device", action="store_true",
                    help="record only the no-device state: no sound server at all, so voice finds no speakers")
    a = ap.parse_args()
    prim = Path(a.prim).resolve()
    parent = Path(a.out)
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="vsrec-", dir=parent))
    (out / "fixtures").mkdir()
    rig = ht.Rig("vsrec", out_dir=out)
    env = rig.env()
    rt = rig.rt
    env.update({
        "XDG_RUNTIME_DIR": str(rt), "XDG_CONFIG_HOME": str(rt / "cfg"), "XDG_STATE_HOME": str(out / "state"),
        "XDG_CACHE_HOME": str(rt / "cache"), "DBUS_SESSION_BUS_ADDRESS": f"unix:path={rt}/no-bus",
    })
    for k in ("PULSE_SERVER", "PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "PULSE_RUNTIME_PATH", "ALSA_CONFIG_PATH", "ALSA_PLUGIN_DIR"):
        env.pop(k, None)
    marks: dict[str, tuple[float, float]] = {}
    titles = {
        "starting": "Starting up, opening devices",
        "muted": "Muted (the start state)",
        "live": "Microphone live",
        "deafened": "Deafened",
        "device_error": "Sound server gone: device error",
        "lease_busy": "Another program holds the voice lease",
        "no_device": "No sound server or device at all",
        "voice_restart": "Voice process killed and restarted",
        "owner_unavailable": "Voice frozen: owner not answering",
    }
    rec = None
    try:
        if a.no_device:
            run_no_device(rig, prim, env, out, rec_box := [])
            rec = rec_box[0] if rec_box else None
            return finish(rec, NO_DEVICE_MARKS, titles, out, rig, prim)
        if not vda.start_servers(rig, env):
            return 1
        penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native"}
        sock = rt / "prim/room.sock"
        sock.parent.mkdir(parents=True)
        settings = out / "audio.json"
        senv = env | {"PRIM_BIN": str(prim), "PRIM_SOCKET": str(sock), "PRIM_AUDIO_SETTINGS": str(settings)}
        senv.pop("PRIM_SESSION_VOICE_TEST", None)
        senv.pop("PRIM_UI_VOICE_TEST", None)
        rig.spawn("session", [prim, "session", "--socket", sock], senv)
        if not vda.wait_for(lambda: (sock.parent / "session.sock").exists(), 10):
            print("session did not start")
            return 1
        rec = Recorder(prim, senv)
        rec.start()
        ctl = lambda *args: vda.sh([prim, "ctl", "--socket", sock, "session", *args], senv, 60)  # noqa: E731
        voice = lambda: vda.voice_of(vda.session_status(prim, senv))  # noqa: E731

        def begin(name):
            marks[name] = [time.time(), 0.0]

        def end(name):
            marks[name][1] = time.time()

        # 1. starting: from the room being created until the speakers are open (voice starts muted).
        port = vda.free_port()
        p = ctl("create", "voice-states", "--relay=none", f"--bind=127.0.0.1:{port}", f"--state-dir={out}/room-state")
        print("create:", p.returncode, (p.stdout + p.stderr).strip()[:60])
        # (the session answers status only after create returns, so the window starts there)
        begin("starting")
        t_from = marks["starting"][0]
        vda.wait_for(lambda: any(t > t_from - 0.6 and ok and (v or {}).get("audio_open") for t, ok, v in list(rec.samples)), 40)
        time.sleep(0.3)
        end("starting")
        # 2. muted
        begin("muted"); time.sleep(3); end("muted")
        # 3. live (a tone fed into the private null source stands in for a person talking)
        wav = out / "talk.wav"
        vda.write_tone_wav(wav)
        vda.start_feeder(rig, env, wav, vda.SOURCE)
        begin("live")
        ctl("mic", "on")
        vda.wait_for(lambda: voice().get("mic") and voice().get("audio_open"), 25)
        time.sleep(3); end("live")
        # 4. deafened
        begin("deafened")
        ctl("deafen", "on")
        vda.wait_for(lambda: voice().get("deaf"), 15)
        time.sleep(3); end("deafened")
        ctl("deafen", "off")
        time.sleep(1)
        # 5. the sound server goes away with the microphone live: device error, then it comes back
        server = next(pr for pr in rig.procs if getattr(pr, "pname", "") == "pipewire-pulse")
        begin("device_error")
        server.terminate(); server.wait(timeout=10)
        vda.wait_for(lambda: not voice().get("audio_open"), 20)
        time.sleep(3)
        rig.spawn("pipewire-pulse-again", ["pipewire-pulse"], env)
        vda.wait_for(lambda: voice().get("audio_open"), 25)
        time.sleep(1); end("device_error")
        # 6. voice process killed: the session restarts it (our own session's child, our own pid)
        pid = voice().get("pid")
        begin("voice_restart")
        if pid:
            os.kill(int(pid), signal.SIGKILL)
        vda.wait_for(lambda: voice().get("pid") not in (None, pid) and voice().get("audio_open"), 40)
        time.sleep(1.5); end("voice_restart")
        # 7. owner unavailable: freeze our voice process for 4 s
        pid = voice().get("pid")
        begin("owner_unavailable")
        time.sleep(1)
        if pid:
            os.kill(int(pid), signal.SIGSTOP)
            time.sleep(4.5)
            os.kill(int(pid), signal.SIGCONT)
        vda.wait_for(lambda: voice().get("audio_open"), 15)
        time.sleep(1.5); end("owner_unavailable")
        # 8. voice turned off and on again at once: the old process still holds the lease for a while
        ctl("voice", "off")
        begin("lease_busy")
        ctl("voice", "on")
        vda.wait_for(lambda: voice().get("running") and voice().get("audio_open"), 40)
        time.sleep(1); end("lease_busy")
        return finish(rec, marks, titles, out, rig, prim)
    finally:
        if rec:
            rec.stop = True
        try:
            rig.teardown(prim=prim)
        except SystemExit as e:
            print("teardown:", e)


def finish(rec, marks, titles, out, rig, prim) -> int:
    rec.stop = True
    rec.join(timeout=5)
    for name, (a0, b0) in marks.items():
        rows = rec.slice(a0 - 0.6, min(b0, a0 + LIMIT_S.get(name, 1e9)))
        doc = {
            "name": name, "title": titles[name],
            "source": "captured from a real prim session (CI bundle) on a private sound-server graph by tools/record-voice-states.py",
            "frames": compress(rows, rows[0][0] if rows else a0), "phases": [],
        }
        (out / "fixtures" / f"{name}.json").write_text(json.dumps(doc, indent=1) + "\n")
        print(f"{name}: {len(doc['frames'])} frames")
    print(f"fixtures: {out / 'fixtures'}")
    return 0


def run_no_device(rig, prim: Path, env: dict, out: Path, box: list) -> None:
    """No PipeWire, no PulseAudio: voice finds no speakers (the original bug's machine)."""
    rt = Path(env["XDG_RUNTIME_DIR"])
    sock = rt / "prim/room.sock"
    sock.parent.mkdir(parents=True)
    senv = env | {"PRIM_BIN": str(prim), "PRIM_SOCKET": str(sock), "PRIM_AUDIO_SETTINGS": str(out / "audio.json"),
                  "ALSA_CONFIG_PATH": "/nonexistent"}
    senv.pop("PRIM_SESSION_VOICE_TEST", None)
    rig.spawn("session", [prim, "session", "--socket", sock], senv)
    vda.wait_for(lambda: (sock.parent / "session.sock").exists(), 10)
    rec = Recorder(prim, senv)
    box.append(rec)
    rec.start()
    t0 = time.time()
    marks_no = {"no_device": [t0, 0.0]}
    port = vda.free_port()
    vda.sh([prim, "ctl", "--socket", sock, "session", "create", "voice-states", "--relay=none", f"--bind=127.0.0.1:{port}",
            f"--state-dir={out}/room-state"], senv, 60)
    time.sleep(12)
    marks_no["no_device"][1] = time.time()
    NO_DEVICE_MARKS.update(marks_no)


if __name__ == "__main__":
    sys.exit(main())
