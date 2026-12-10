#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Oracle for the oracles: after a harness run (pass, forced failure, SIGTERM mid-run) nothing it started is
still running and nothing it wrote is left outside its output dir.

  tools/test-harness-teardown.py [--cases pass,fail,sigterm] [--bundle DIR] [--script tools/test-voice-seats.py] [--legacy] [--out DIR]

Runs the V1 product-path harness (the script given, from the bundle's binaries) once per case, with
PRIM_TD_MARK=<case id> in its environment. Every process the run starts inherits it, daemons and
processes reparented to init included, so after the harness exits the driver scans /proc/*/environ for the
mark: any live carrier is a leak. It also diffs the names in $XDG_RUNTIME_DIR and /tmp that look like ours
(vseat-*, prim-*) before and after. Leaks are killed by the driver (only mark carriers) so the machine stays clean.

  pass     `--short`: the product path to the first screenshot (~30 s); expects exit 0
  fail     `--short --short-fail`: raises after the first screenshot; expects non-zero
  sigterm  `--short`; SIGTERM to the harness once the viewer's Godot reports ready; expects the harness to die

--legacy runs the pre-teardown harness (no --short): pass = the full run, fail = `--godot` pointing at `false`
(the harness waits for a probe that never comes), sigterm as above. This is how the oracle is shown red.
Exit 0 only if every case is clean. Output: OUT/teardown.json and OUT/<case>/.
"""
import argparse, json, os, shutil, signal, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--cases", default="pass,fail,sigterm")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--script", default=str(ROOT / "tools/test-voice-seats.py"))
ap.add_argument("--godot")
ap.add_argument("--legacy", action="store_true")
ap.add_argument("--out", default=f"/tmp/prim-harness-teardown-{os.getuid()}")
ap.add_argument("--case-timeout", type=float, default=300)
a = ap.parse_args()
OUT = Path(a.out).resolve()
shutil.rmtree(OUT, ignore_errors=True)
OUT.mkdir(parents=True)
(OUT / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
RTBASE = Path(os.environ.get("XDG_RUNTIME_DIR") or "/tmp")
WATCH = [RTBASE, Path("/tmp")]
PREFIXES = ("vseat-", "prim-")


def carriers(mark):
    out = []
    for d in os.listdir("/proc"):
        if not d.isdigit() or int(d) == os.getpid():
            continue
        try:
            env = open(f"/proc/{d}/environ", "rb").read()
            stat = open(f"/proc/{d}/stat").read().rsplit(")", 1)[1].split()[0]
            cmd = open(f"/proc/{d}/cmdline", "rb").read().replace(b"\0", b" ").decode(errors="replace")[:140]
        except OSError:
            continue
        if f"PRIM_TD_MARK={mark}".encode() in env.split(b"\0") and stat not in ("Z", "X"):
            out.append((int(d), cmd))
    return out


def names():
    s = set()
    for base in WATCH:
        try:
            s |= {str(base / n) for n in os.listdir(base) if n.startswith(PREFIXES)}
        except OSError:
            pass
    return s


def run_case(case):
    cdir = OUT / case
    cdir.mkdir()
    mark = f"td-{os.getpid()}-{case}"
    hout = cdir / "run"
    argv = ["uv", "run", "--script", a.script, "--product", "--bundle", a.bundle, "--out", hout]
    if a.godot:
        argv += ["--godot", a.godot]
    if a.legacy:
        if case == "fail":
            argv += ["--godot", shutil.which("false")]
    else:
        argv += ["--short"] + (["--short-fail"] if case == "fail" else [])
    before = names()
    env = dict(os.environ, PRIM_TD_MARK=mark)
    log = open(cdir / "harness.log", "w")
    t0 = time.time()
    p = subprocess.Popen([str(x) for x in argv], env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
    signalled = None
    midrun = []
    while p.poll() is None:
        if time.time() - t0 > a.case_timeout:
            os.killpg(p.pid, signal.SIGKILL)
            break
        if case == "sigterm" and signalled is None:
            try:
                ready = any('"ev": "ready"' in l or '"ev":"ready"' in l for l in open(hout / "probe.jsonl"))
            except OSError:
                ready = False
            if ready:
                midrun = carriers(mark)
                os.kill(p.pid, signal.SIGTERM)  # the harness only, as `timeout` or a CI cancel would
                signalled = time.time() - t0
        time.sleep(0.2)
    rc = p.wait()
    dur = time.time() - t0
    time.sleep(1.0)  # let the kernel finish exiting processes
    left = carriers(mark)
    new_names = sorted(names() - before)
    # the driver leaves the machine clean either way
    for pid, _ in left:
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass
    for n in new_names:
        shutil.rmtree(n, ignore_errors=True)
    problems = []
    if left:
        problems.append(f"{len(left)} processes still running after the harness exited")
    if new_names:
        problems.append(f"{len(new_names)} dirs left outside the output dir: {new_names}")
    if case == "pass" and rc != 0 and not a.legacy:
        problems.append(f"expected exit 0, got {rc}")
    if case == "fail" and rc == 0:
        problems.append("expected a non-zero exit, got 0")
    if case == "sigterm" and signalled is None:
        problems.append("the harness never reached ready, so SIGTERM was never sent")
    res = {"case": case, "rc": rc, "seconds": round(dur, 1), "sigterm_after_s": signalled and round(signalled, 1),
           "running_midrun": len(midrun), "survivors": [{"pid": p_, "cmd": c} for p_, c in left], "leftover_names": new_names, "problems": problems}
    print(("CLEAN " if not problems else "LEAK  ") + f"{case}: rc={rc} in {dur:.0f}s, mid-run {len(midrun)} marked procs"
          + (f", {len(left)} survivors" if left else "") + (f", leftover {new_names}" if new_names else "") + ("; " + "; ".join(problems) if problems else ""), flush=True)
    for pid, c in left[:12]:
        print(f"      survivor {pid}: {c}")
    return res


results = [run_case(c) for c in a.cases.split(",")]
(OUT / "teardown.json").write_text(json.dumps({"legacy": a.legacy, "script": a.script, "results": results}, indent=1))
bad = [r for r in results if r["problems"]]
print(f"{'LEAKS' if bad else 'CLEAN'}: {len(results) - len(bad)}/{len(results)} cases leave nothing behind" + (" (legacy harness)" if a.legacy else ""))
sys.exit(1 if bad else 0)
