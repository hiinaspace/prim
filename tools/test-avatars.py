#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Avatars page oracle: no window, no headset, no daemon, no audio, no session bus.

  tools/test-avatars.py [--fault NAME] [--godot BIN] [--bundle DIR] [--out DIR]

Generates fixtures (copies of the bundled sample avatar under other names, a broken file, an oversize one, a link; see
avatar_fixtures.py) in a scratch folder and runs client/avatar/avatars_test.gd under `godot --headless` on the real LocalBody
and AvatarPicker: the list, the preview, wearing, 20 swaps, the remembered choice, refusals, frame budgets and the headset's
quad. This script reads the report again from outside (the list restated here, the counts and the frame times).

With no --fault it runs the control (must pass) and then each fault (each must fail the check named here): red before green.
Without --out the work goes in a fresh mkdtemp; --out must be absent or an empty directory of yours. Nothing is deleted.
Every helper process dies with this script (PDEATHSIG plus a parent re-check); HOME, XDG_* and the runtime directory are
scratch, and PRIM_AVATAR is removed. Heavy-ish: run it through `local-job --cpus 4 -- tools/test-avatars.py`.
"""
import argparse, json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with, scratch_env  # noqa: E402
import avatar_fixtures  # noqa: E402

FAULTS = {  # fault -> a substring of a check that must go red
    "avatar-list-loads": "listing loads nothing",
    "avatar-preview-keep": "closing the page frees the preview",
    "avatar-swap-leak": "counts are flat after 20 swaps",
    "avatar-double-load": "the file was not loaded again",
    "avatar-fail-drops": "the current avatar stays on",
    "avatar-forget-choice": "the choice is remembered as a path under the folder",
    "avatar-wrong-height": "at the right eye height",
    "avatar-off-centre": "the meshes' own boxes are centred",
    "avatar-main-load": "no loading frame is longer than",
    "avatar-arms-out": "both arms hang down from the shoulders",
    "avatar-name-invisible": "invisible characters are dropped from names",
    "avatar-enumerate-first": "a remembered choice starts without listing the folder",
    "avatar-size-ignored": "a remembered avatar of another size is not worn",
    "avatar-fixed-tmp": "the temporary file name is not shared between writers",
    "avatar-frame-origin": "an avatar off the origin is framed",
    "avatar-id-only": "starts no second load of A",
    "vrm-unguarded": "the output and the report carry no marker",  # the importer's guard on file-supplied material names is taken out
    "avatar-log-names": "the output and the report carry no marker",  # a check this runner makes itself (below)
}
MARKER = avatar_fixtures.MARKER
IMPORTER_LINE = "VRM: a material uses an unknown shader"  # the importer's fixed message: proof the marked avatar reached it
IMPORTER_LINE2 = "VRM: a shape binds a material that no mesh uses"  # the unused-material path of the expression binds
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=sorted(FAULTS))
ap.add_argument("--control", action="store_true", help="run only the control")
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
OUT = fresh_out(a.out, "prim-avatars-")
die_with_parent = die_with(os.getpid())


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = Path(a.bundle) / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    c = shutil.which("godot")
    if c:
        return c
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


def run(fault):
    label = fault or "control"
    d = OUT / label
    d.mkdir()
    fx = avatar_fixtures.make(a.bundle, d / "avatars")
    marked = avatar_fixtures.make_marker(a.bundle, d / "marked")
    rpt = d / "avatars.report.json"
    env = scratch_env(os.environ, d)
    for k in [k for k in env if k.startswith("PRIM_")]:  # no settings-path (PRIM_AUDIO_SETTINGS) or avatar override of the caller's
        del env[k]
    env["PRIM_FAULT"] = fault or ""
    scratch = str(d / "config")
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--fixed-fps", "60", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/avatars_test.gd", "--", "--avatars-dir", str(fx), "--marker-dir", str(marked), "--scratch", scratch, "--report", str(rpt)]
    timed_out = False
    try:
        p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=int(os.environ.get("AVATARS_TEST_TIMEOUT", "900")),
                           stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)
        text, rc = p.stdout + p.stderr, p.returncode
    except subprocess.TimeoutExpired as e:  # keep what it printed: a hang is read from the log
        timed_out, rc = True, None
        text = "".join(x.decode(errors="replace") if isinstance(x, bytes) else (x or "") for x in (e.stdout, e.stderr))
    (d / "godot.log").write_text(text)
    if not rpt.exists():
        print(f"[{label}] FAIL " + ("timed out without a report" if timed_out else f"no report (rc={rc})") + f"; see {d}/godot.log")
        return None, ["timed out" if timed_out else "no report"], {}
    r = json.loads(rpt.read_text())
    failed = [c for c in r["checks"] if not c["pass"]]
    bad = [f"{c['name']}  {json.dumps(c['detail'])[:160]}" for c in failed]
    names_failed = {c["name"] for c in failed}
    # privacy, from outside: everything the process printed and the report; the marked avatar must have reached the importer
    out = text + rpt.read_text()
    if timed_out:  # the report is out but the engine hung on the way out: that is a failure, with the log kept
        bad.append("the engine did not exit after writing its report (timed out); see godot.log")
        names_failed.add("the engine exits after its report")
    if MARKER in out:
        bad.append("the output and the report carry no marker: FOUND " + MARKER)
        names_failed.add("the output and the report carry no marker")
    for line in (IMPORTER_LINE, IMPORTER_LINE2):
        if line not in text:
            bad.append(f"the marked avatar did not reach the importer (its fixed message is absent: {line})")
    if not fault:  # restated from outside
        names = r.get("names", [])
        want = ["Sample avatar (default)", "Alicia One", "big", "broken", "gnpgpj", "kari kari", "Mine", "sidecar pal", "separated"]
        if names[:1] != want[:1]:
            bad.append(f"list order: {names}")
        for n in want:
            if n not in names:
                bad.append(f"list lacks {n}")
        if any(len(n) > 40 for n in names) or "linked" in names:
            bad.append("list has a long name or the link")
        sc = r.get("swap_counts", {})
        if sc.get("swapped") != 20 or sc["after_20"]["nodes"] != sc["after_4"]["nodes"]:
            bad.append(f"swap counts {sc}")
        fm = r.get("frames_ms", {})
        if not fm or fm["load_worst"] > 16.7 or fm["swap_worst"] > 16.7 or fm["install_worst"] > 33.0:
            bad.append(f"frame times {fm}")
    print(f"[{label}] {len(r['checks'])} godot checks, {len(bad)} failed; frames {json.dumps(r.get('frames_ms', {}))}")
    for b in bad[:12]:
        print("   FAIL " + b)
    return r, bad, names_failed


GUARD_ON = 'if not material_name_to_mesh_and_surface_idx.has(matbind["materialName"]):'


def run_fault(f):
    """vrm-unguarded needs the importer without its guard: the file is changed for the run and put back after, even on an error."""
    if f != "vrm-unguarded":
        return run(f)
    g = Path(a.bundle) / "client/addons/vrm/vrm_extension.gd"
    orig = g.read_text()
    assert GUARD_ON in orig, "the guard is not where the fault expects it"
    g.write_text(orig.replace(GUARD_ON, "if false:"))
    try:
        return run(f)
    finally:
        g.write_text(orig)


rc = 0
if a.fault:
    r, bad, names = run_fault(a.fault)
    sys.exit(2 if r is None else (1 if bad else 0))
r, bad, _ = run("")
ok = r is not None and not bad
print(("OK   " if ok else "WRONG ") + "control: expected pass")
rc |= 0 if ok else 1
if not ok or a.control:
    sys.exit(rc)  # red-before-green means nothing while the control is red
for f, needle in FAULTS.items():
    r, bad, names = run_fault(f)
    hit = [n for n in names if needle in n]
    ok = r is not None and bool(hit)
    print(("OK   " if ok else "WRONG ") + f"{f}: expected '{needle}' to fail" + ("" if ok else f" (failed: {sorted(names)})"))
    rc |= 0 if ok else 1
sys.exit(rc)
