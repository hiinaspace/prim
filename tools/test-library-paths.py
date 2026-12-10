#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""The default library paths oracle: runs client/ui/paths_test.gd under `godot --headless`.

  tools/test-library-paths.py [--godot BIN] [--bundle DIR] [--fault NAME] [--out DIR]

The child's HOME and every XDG directory are a scratch tree (fit_runner.scratch_env), and PRIM_DATA_GUARD names its data
directory: the client refuses to create a library folder anywhere else. From outside, this runner also checks that the REAL
data directory (the caller's, read before the scratch tree is made) is exactly as it was after the run: nothing was created
there. Faults (native debug builds only): `library-ignore-xdg` (the XDG variables are not read) must make it red, with the
real directory still untouched. The Godot child dies with this runner. Exit 0 only when every check passes.
"""
import argparse, json, os, shutil, subprocess, sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with, scratch_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--fault", default="")
ap.add_argument("--out", default=None)
a = ap.parse_args()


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


def real_data_snapshot():
    """What is under the caller's real prim data and cache directories: names, sizes and mtimes (empty when absent)."""
    base = os.environ
    home = Path(base.get("HOME", "/nonexistent"))
    out = {}
    for root in (Path(base.get("XDG_DATA_HOME") or home / ".local/share") / "prim", Path(base.get("XDG_CACHE_HOME") or home / ".cache") / "prim"):
        if root.exists():
            for p in [root, *root.rglob("*")]:
                s = p.lstat()
                out[str(p)] = (s.st_size, s.st_mtime_ns)
    return out


out = fresh_out(a.out, "prim-library-paths-")
d = out / (a.fault or "control")
d.mkdir()
env = scratch_env(os.environ, d)
env["PRIM_DATA_GUARD"] = f"{d / 'data'}:{d / 'cache'}"
env["PRIM_FAULT"] = a.fault
report = d / "report.json"
fixture = ROOT / "crates/prim-sys/tests/fixtures/library_paths.json"
before = real_data_snapshot()
cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
       "-s", "res://ui/paths_test.gd", "--", "--fixture", str(fixture), "--scratch", str(d), "--out", str(report)]
p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=300, stdin=subprocess.DEVNULL, preexec_fn=die_with(os.getpid()))
(d / "godot.log").write_text(p.stdout + p.stderr)
bad = []
if not report.exists():
    print(p.stdout[-3000:], p.stderr[-3000:])
    sys.exit(f"no report (rc={p.returncode})")
r = json.loads(report.read_text())
for c in r["checks"]:
    print(("PASS " if c["pass"] else "FAIL ") + c["name"] + ("" if c["pass"] else "  " + json.dumps(c["detail"])[:300]))
    if not c["pass"]:
        bad.append(c["name"])
after = real_data_snapshot()
untouched = before == after
print(("PASS " if untouched else "FAIL ") + "the real data and cache directories are exactly as they were before the run")
if not untouched:
    bad.append("real directory touched")
n = len(r["checks"]) + 1
print(f"[{a.fault or 'control'}] {n} checks, {len(bad)} failed; scratch kept at {d}")
sys.exit(1 if bad else 0)
