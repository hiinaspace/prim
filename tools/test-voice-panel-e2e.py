#!/usr/bin/env python3
"""The REAL voice panel (Godot, headless) driving a REAL session, measured on real audio.

  tools/test-voice-panel-e2e.py --godot GODOT --client CLIENT_DIR [--prim PATH] [--out DIR] [--keep]

CLIENT_DIR is the Godot project with the bundle's libprim_native.so staged at bin/linux/.

Same private PipeWire and two-session room as tools/test-voice-devices.py (A: the person under test,
B: a talker of 440 Hz that records what it hears), but every action is a control pressed by node id
in the panel (tools/test-voice-click.gd), the way a click does it, and what the panel shows is read
back from its Controls:

  panel   the device selects and sliders are enabled and offer what voice published
  output  choosing the second speakers in the panel moves the tone to that sink, within a second
  input   choosing the second microphone in the panel moves the capture stream and what B hears
  volume  the voice slider and one person's slider change the measured level by the expected dB; the
          panel's sliders then show those values; a separate stream on the sink does not move
  saved   audio.json holds the choices
  hint    the mute hint row: off releases the hint's lease so capture closes while muted, on reopens it
  default (info lines only, not a check) what a stream open on "System default" does when the system
          default sink / source changes: the measured values are printed

Exit 0 only when every check passed. Against a build whose controls are disabled (the menu round,
d2f8453) the panel check fails: that is the red run.
"""
from __future__ import annotations

import argparse
import os as _os; _os.environ.setdefault("PRIM_DEV_ENSURE_SESSION", "1")  # dev harness: the engine may start the session it attaches to
import importlib.util
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import harness_teardown as ht  # noqa: E402

_spec = importlib.util.spec_from_file_location("vdev", HERE / "test-voice-devices.py")
vdev = importlib.util.module_from_spec(_spec)
sys.modules["vdev"] = vdev
_spec.loader.exec_module(vdev)
vda = vdev.vda
check = vda.check
SINK, SINK2, SRC, SRC2, BADSINK = vdev.SINK, vdev.SINK2, vdev.SRC, vdev.SRC2, vdev.BADSINK
TALK, F_A, F_B, F_C = vdev.TALK, vdev.F_A, vdev.F_B, vdev.F_C
amp, db, caps, wav_tail = vdev.amp, vdev.db, vdev.caps, vdev.wav_tail


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--prim", default=str(vda.ROOT / "target/debug/prim"))
    ap.add_argument("--godot", required=True)
    ap.add_argument("--client", required=True)
    ap.add_argument("--out", default=None)
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    prim = Path(a.prim).resolve()
    for tool in ("pipewire", "wireplumber", "pipewire-pulse", "pw-cat", "pw-link", "pactl", "parec"):
        if not shutil.which(tool):
            print(f"{tool} is not on PATH", file=sys.stderr)
            return 2
    if a.out:
        Path(a.out).mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(prefix="vpe-", dir=a.out))
    else:
        out = Path(tempfile.mkdtemp(prefix="prim-vpe-out-"))
    rig = ht.Rig("vpe", out_dir=out)
    env = rig.env()
    rt = rig.rt
    env.update({"XDG_RUNTIME_DIR": str(rt), "XDG_CONFIG_HOME": str(rt / "cfg"), "XDG_STATE_HOME": str(out / "state"),
                "XDG_CACHE_HOME": str(rt / "cache"), "DBUS_SESSION_BUS_ADDRESS": f"unix:path={rt}/no-bus"})
    for k in ("PULSE_SERVER", "PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "PULSE_RUNTIME_PATH", "ALSA_CONFIG_PATH", "ALSA_PLUGIN_DIR"):
        env.pop(k, None)
    print(f"voice panel end to end: {prim}")
    try:
        if vda.start_servers(rig, env):
            run(rig, prim, env, out, a.godot, Path(a.client).resolve())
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
    print(f"RESULT {'PASS' if ok else 'FAIL'}" + (" (failed: " + "; ".join(r[1] for r in bad) + ")" if bad else ""))
    if not a.keep and not a.out and ok:
        shutil.rmtree(out, ignore_errors=True)
    else:
        print(f"logs: {out}")
    return 0 if ok else 1


def run(rig, prim: Path, env: dict, out: Path, godot: str, client: Path) -> None:
    rt = Path(env["XDG_RUNTIME_DIR"])
    penv = env | {"PULSE_SERVER": f"unix:{rt}/pulse/native"}
    real = str(prim)
    wrap = rt / "prim-wrap"
    wrap.write_text(f"""#!/bin/sh
if [ "$1" = voice ]; then
  exec {real} "$@" --capture tone:{int(TALK)} --output wav:{out}/b.wav
fi
exec {real} "$@"
""")
    wrap.chmod(0o755)
    envs: dict[str, dict] = {}

    def make(n: str, binp: str):
        d = rt / n
        d.mkdir()
        e = {k: v for k, v in env.items() if k not in ("PRIM_SOCKET", "PRIM_EVENT_LOG", "PRIM_SESSION_VOICE_TEST", "PRIM_UI_VOICE_TEST")}
        e.update(PRIM_SOCKET=str(d / "room.sock"), PRIM_BIN=binp, XDG_STATE_HOME=str(rt / f"{n}-state"),
                 XDG_DATA_HOME=str(rt / f"{n}-data"), PRIM_AUDIO_SETTINGS=str(d / "audio.json"), PRIM_NAME=f"vpe-{n}")
        envs[n] = e
        rig.add_session(d / "room.sock", e)

    make("a", real)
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

    f1, f2, media = out / "mic1.wav", out / "mic2.wav", out / "media.wav"
    vda.write_tone_wav(f1, 120, F_A)
    vda.write_tone_wav(f2, 120, F_B)
    vda.write_tone_wav(media, 120, F_C)
    vdev.feed(rig, env, f1, "feed-mic1", vda.SOURCE)
    vdev.feed(rig, env, f2, "feed-mic2", vdev.N_SRC2)
    z = out / "zero.wav"
    vdev.silence_wav(z)
    for n in (vda.SINK, vdev.N_SINK2):
        rig.spawn(f"keep-{n}", ["pw-cat", "--playback", "--target", n, z], env)
    recs = {SINK: vdev.Rec(rig, penv, vda.SINK), SINK2: vdev.Rec(rig, penv, vdev.N_SINK2)}

    for n in ("a", "b"):
        ctl_json(n, "session", "ensure")
        ctl_json(n, "session", "voice", "on")
    off = ["--relay=none", "--bind=127.0.0.1:0"]
    ctl_json("a", "session", "create", "panel", *off)
    log = rt / "a-state/prim/session/room.log"
    peer = []
    end = time.time() + 20
    while time.time() < end and not peer:
        txt = log.read_text(errors="replace") if log.exists() else ""
        k, l = re.search(r"^member (\w+)$", txt, re.M), re.search(r"^listen (127\.\S+)$", txt, re.M)
        if k and l:
            peer = [f"--peer-addr={k.group(1)}={l.group(1)}"]
        time.sleep(0.2)
    wait_open("a")
    tok = ctl("a", "invite").stdout.strip()
    ctl_json("b", "session", "join", tok, *off, *peer)
    wait_open("b")
    ctl("b", "voice", "unmute")
    wait = vda.wait_for
    bw = out / "b.wav"
    base = wait(lambda: recs[SINK].level(TALK, 1.0) > 0.03 and recs[SINK].level(TALK, 1.0), 25) or 0.0
    check(base > 0.03, "B's voice plays on the default speakers before anything is touched", f"{base:.3f}")

    # --- the real panel --------------------------------------------------------------------------
    P = vda.Click(rig, godot, client, envs["a"], out, name="panel")
    snap = P.do("snapshot", wait=60)
    if not snap:
        check(False, "the panel starts and answers")
        return
    P.do("show", on=True)
    P.do("press", node="tab.own")
    s = P.do("snapshot")
    c = s.get("controls", {})
    (out / "panel-own.json").write_text(json.dumps(s, indent=1))
    outs = c.get("voice.output", {})
    ins = c.get("voice.input", {})
    check(bool(outs.get("enabled")) and bool(ins.get("enabled")) and SINK2 in outs.get("options", []) and SRC2 in ins.get("options", []),
          "panel: the device selects are enabled and offer both sinks and both sources",
          f"output {outs}, input {ins}")

    # output ---------------------------------------------------------------------------------------
    t0 = time.time()
    r = P.do("choose", node="voice.output", option=SINK2)
    moved = wait(lambda: recs[SINK2].level(TALK, 0.3) > 0.4 * base, 3.0, 0.1)
    took = time.time() - t0
    time.sleep(0.8)
    old, new = recs[SINK].level(TALK, 0.5), recs[SINK2].level(TALK, 0.5)
    s = P.do("snapshot")
    sel = s.get("controls", {}).get("voice.output", {}).get("selected")
    check(bool(moved) and new > 0.6 * base and old < 0.05 * base,
          "output: choosing the second speakers in the panel moves the tone there and stops it on the old ones",
          f"took {took:.2f}s (incl. the panel's 1.2 s settle), new {new:.3f}, old {old:.4f}, blocked={r.get('blocked')}")
    check(sel == SINK2, "output: the panel's select shows the new speakers", str(sel))

    # input ----------------------------------------------------------------------------------------
    P.do("press", node="voice.mic")  # unmute: the first press unmutes
    first = wait(lambda: caps(penv), 15)
    heard1 = wait(lambda: amp(wav_tail(bw), F_A) > 0.03, 15)
    check(first == [SRC] and bool(heard1), "input: unmuted in the panel the default microphone is captured and sent", f"capture {first}")
    P.do("choose", node="voice.input", option=SRC2)
    heard2 = wait(lambda: amp(wav_tail(bw, 0.4), F_B) > 0.03 and amp(wav_tail(bw, 0.4), F_A) < 0.01, 5.0, 0.1)
    s = P.do("snapshot")
    check(caps(penv) == [SRC2] and bool(heard2) and s.get("controls", {}).get("voice.input", {}).get("selected") == SRC2,
          "input: choosing the second microphone in the panel moves the capture and what B hears (880 Hz)",
          f"capture {caps(penv)}, B hears {amp(wav_tail(bw, 0.4), F_A):.3f} @523, {amp(wav_tail(bw, 0.4), F_B):.3f} @880")

    # volumes --------------------------------------------------------------------------------------
    P.do("press", node="tab.volumes")
    s = P.do("snapshot")
    c = s.get("controls", {})
    people = [k for k in c if re.fullmatch(r"person\..+\.volume", k)]
    check("volume.voice" in c and c["volume.voice"].get("enabled") and len(people) == 1 and c[people[0]].get("enabled"),
          "panel: the voice slider and B's slider are enabled", f"{sorted(c)}")
    vb = c.get("volume.voice", {})
    check(vb.get("min") == 0 and vb.get("max") == 200 and vb.get("marks") == 1, "panel: the voice slider draws 0 to 200 with its notch", str(vb))
    rig.spawn("media", ["pw-cat", "--playback", "--target", vdev.N_SINK2, media], env)
    time.sleep(1.5)

    def settle(freq):
        time.sleep(0.9)
        return recs[SINK2].level(freq, 0.6)

    ref_v, ref_m = settle(TALK), recs[SINK2].level(F_C, 0.6)
    rows = []

    def step(name, node, value, want, tol=1.0):
        P.do("slider", node=node, value=value)
        v, m = settle(TALK), recs[SINK2].level(F_C, 0.6)
        got, mm = db(v, ref_v), db(m, ref_m)
        rows.append(f"{name}: {got:+.2f} dB (want {want:+.1f}), media {mm:+.2f}")
        return abs(got - want) <= tol and abs(mm) <= 0.7

    ok = step("voice slider 50", "volume.voice", 50, -6.02)
    ok &= step("voice slider 200", "volume.voice", 200, +6.0)
    ok &= step("voice slider 100", "volume.voice", 100, 0.0, 0.7)
    check(ok, "volume: the voice slider in the panel changes what is heard by the expected dB, media unchanged", "; ".join(rows))
    rows.clear()
    ok = step("person slider 25", people[0], 25, -12.04)
    ok &= step("person slider 100", people[0], 100, 0.0, 0.7)
    check(ok, "volume: the person's slider in the panel changes how loud they are by the expected dB", "; ".join(rows))
    # Prim's own media gain: the panel handed the host only voice and person changes, and its saved media
    # setting is still 100 (the external player above could not show an accidental change to it).
    sn = P.do("snapshot")
    kinds = sorted({x[0] for x in sn.get("volume_signals", [])})
    check("media" not in kinds and "voice" in kinds and "person" in kinds and sn.get("settings", {}).get("media") == 100.0,
          "volume: Prim's own media gain is unchanged (no media change reached the host, the saved media setting is 100)",
          f"signals {kinds}, settings {sn.get('settings')}")
    P.do("slider", node="volume.voice", value=70)
    P.do("slider", node=people[0], value=25)
    time.sleep(1.5)
    s = P.do("snapshot")
    c = s.get("controls", {})
    check(abs(c["volume.voice"]["value"] - 70) < 1 and abs(c[people[0]]["value"] - 25) < 1,
          "panel: the sliders show the values that were set (voice reports them back)", f"{c['volume.voice']['value']}, {c[people[0]]['value']}")

    # saved ----------------------------------------------------------------------------------------
    sv = json.loads(audio_json.read_text()) if audio_json.exists() else {}
    check((sv.get("output") or {}).get("id") == SINK2 and (sv.get("input") or {}).get("id") == SRC2
          and sv.get("voice_cdb") == -310 and len(sv.get("people", {})) == 1 and list(sv["people"].values())[0] == -1204,
          "saved: audio.json holds both devices, the voice volume and the person's volume", json.dumps(sv)[:300])

    # the mute hint --------------------------------------------------------------------------------
    P.do("press", node="tab.own")  # the microphone button lives on this tab
    P.do("press", node="voice.mic")  # mute again
    wait(lambda: not json.loads(ctl("a", "voice", "status", "--json").stdout).get("mic"), 8, 0.3)
    P.do("press", node="tab.volumes")  # the hint's row lives on this one
    P.do("show", on=False)  # the popup closed: the meter's lease ends, only the hint's can hold the capture
    held = wait(lambda: caps(penv) == [SRC2], 10)
    P.do("show", on=True)
    hs = P.do("snapshot").get("controls", {}).get("volume.hint", {})
    check(bool(held) and hs.get("on") is True,
          "hint: muted with the hint on, the capture stream stays open (the hint's lease), nothing is sent",
          f"capture {caps(penv)}, hint {hs}, B hears {max(amp(wav_tail(bw, 0.5), F_A), amp(wav_tail(bw, 0.5), F_B)):.4f}")
    quiet = max(amp(wav_tail(bw, 0.5), F_A), amp(wav_tail(bw, 0.5), F_B))
    P.do("press", node="volume.hint")
    sn = P.do("snapshot")
    hs = sn.get("controls", {}).get("volume.hint", {})
    P.do("show", on=False)
    closed = wait(lambda: caps(penv) == [], 12)
    sn2 = P.do("snapshot")
    check(bool(closed) and hs.get("on") is False and quiet < 0.01,
          "hint: turned off in the panel the lease is released and the capture closes while muted", f"capture {caps(penv)}, hint {hs}, tree monitor {sn.get('monitor')}/{sn.get('hud_monitor')} then {sn2.get('monitor')}/{sn2.get('hud_monitor')}")
    P.do("show", on=True)
    P.do("press", node="volume.hint")
    P.do("show", on=False)
    reopened = wait(lambda: caps(penv) == [SRC2], 12)
    time.sleep(1.0)
    sent = max(amp(wav_tail(bw, 0.6), F_A), amp(wav_tail(bw, 0.6), F_B))
    check(bool(reopened) and sent < 0.01, "hint: turned on again the capture reopens and still sends nothing (B hears it)",
          f"capture {caps(penv)}, B hears {sent:.4f}")

    # default-follow (measurement) -----------------------------------------------------------------
    default_follow(P, penv, recs, ctl, bw, base)
    P.do("quit", wait=2)
    ctl("a", "session", "quit", timeout=30)


def default_follow(P, penv, recs, ctl, bw, base) -> None:
    """What a stream open on 'System default' does when the system default moves. Printed, not judged."""
    wait = vda.wait_for
    P.do("press", node="tab.own")
    P.do("choose", node="voice.output", option="")
    P.do("choose", node="voice.input", option="")
    P.do("press", node="voice.mic")  # unmute so a capture stream exists
    time.sleep(2.0)
    cur = vda.sh(["pactl", "get-default-sink"], penv).stdout.strip()
    cur_src = vda.sh(["pactl", "get-default-source"], penv).stdout.strip()
    t = recs[vdev.SINK if cur.endswith("sink") else SINK2].level(TALK, 0.5)
    print(f"  info default sink is {cur}, tone there {t:.3f}; default source is {cur_src}; capture on {caps(penv)}")
    vda.sh(["pactl", "set-default-sink", vdev.N_SINK2 if cur.endswith("sink") else vda.SINK], penv)
    vda.sh(["pactl", "set-default-source", vdev.N_SRC2 if cur_src.endswith("source") else vda.SOURCE], penv)
    t0 = time.time()
    moved = wait(lambda: recs[SINK2 if cur.endswith("sink") else SINK].level(TALK, 0.3) > 0.4 * max(t, 0.05), 6.0, 0.2)
    dt = time.time() - t0
    new_default = vda.sh(["pactl", "get-default-sink"], penv).stdout.strip()
    old_level = recs[SINK if cur.endswith("sink") else SINK2].level(TALK, 0.5)
    print(f"  info MEASURE output: default sink moved {cur} -> {new_default}; tone followed to the new default: {bool(moved)}"
          f" ({dt:.1f}s); level still on the old sink {old_level:.3f}")
    cap_after = caps(penv)
    print(f"  info MEASURE input: default source moved {cur_src} -> {vda.sh(['pactl', 'get-default-source'], penv).stdout.strip()}; capture now on {cap_after} (was open on the old default)")
    print(f"  info B hears @523 {amp(wav_tail(bw, 0.5), vdev.F_A):.3f} @880 {amp(wav_tail(bw, 0.5), vdev.F_B):.3f}")


if __name__ == "__main__":
    sys.exit(main())
