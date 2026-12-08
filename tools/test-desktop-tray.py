#!/usr/bin/env python3
"""Desktop tray rig: Prim, started the product way, inside a real headless Wayland desktop with a real tray host.

Owner-judged property: close hides the window while the tray icon stays; tray Show brings the same window
back; tray Quit leaves nothing of ours running. Agents run this instead of asking S to click through it.

Each scenario starts its own desktop (private D-Bus session bus, headless labwc or sway, waybar as the real
StatusNotifierWatcher and host, software Vulkan), launches `prim open --wait --client <engine>` exactly as
`prim-try` does (tools/prim-try `session_open_cmd`), and prints one PASS or FAIL line per property:

  hide_show_quit (labwc)  close_hides, tray_show_restores, tray_quit_leaves_nothing
  waybar_dies    (labwc)  killing the tray host while hidden brings the window back (the session's lost-tray path)
  no_minimize    (sway)   a compositor that ignores minimize: close quits cleanly and says why

Nothing is read from a screenshot to pass. On a FAIL one grim screenshot, the toplevel list and every log are
saved under the output directory, whose path is printed. Needs the tools in tools/desktop-rig/flake.nix:

    tools/desktop-rig/run                      # all scenarios, using the newest tried bundle
    tools/desktop-rig/run --scenario hide_show_quit --break no-waybar     # a deliberately broken run (should FAIL)

--break (rig-side breakages, to see an assertion go red): no-waybar (no tray host), show-noop (Show is not
sent), quit-noop (the Mute entry is clicked instead of Quit), no-minimize-labwc-as-sway (the sway scenario's
assertions on labwc).
"""
from __future__ import annotations

import argparse
import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE / "desktop-rig"))
sys.path.insert(0, str(HERE))
import harness_teardown as ht  # noqa: E402
import rig as rigmod  # noqa: E402
from rig import alive, starttime, wait_for  # noqa: E402

BUILDS = Path.home() / ".cache/prim-try/builds"


def load_prim_try():
    loader = importlib.machinery.SourceFileLoader("prim_try", str(ROOT / "tools/prim-try"))
    spec = importlib.util.spec_from_loader("prim_try", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def pick_build(arg):
    if arg:
        p = Path(arg)
        if not p.is_dir():
            p = BUILDS / arg
            cands = sorted(BUILDS.glob(arg + "*")) if not p.is_dir() else [p]
            p = cands[0] if cands else p
        return p
    cands = sorted((b for b in BUILDS.glob("*") if (b / "target/debug/prim").exists()), key=lambda b: b.stat().st_mtime, reverse=True)
    if not cands:
        sys.exit(f"no tried bundle under {BUILDS}: run `prim-try <sha> --check` first (or pass --build)")
    return cands[0]


class Results:
    def __init__(self):
        self.lines: list[tuple[str, bool, str]] = []

    def add(self, name, ok, detail=""):
        self.lines.append((name, bool(ok), detail))
        print(f"{'PASS' if ok else 'FAIL'} {name}" + (f"  {detail}" if detail else ""), flush=True)
        return ok


class Product:
    """Prim started through `prim open --wait`, in the rig's environment."""

    def __init__(self, d: rigmod.Desktop, build: Path, res: Results):
        self.d, self.build, self.res = d, build, res
        self.pt = load_prim_try()
        m = self.pt.manifest(build)
        godot = os.environ.get("PRIM_GODOT") or str(Path(m["engine"]) / "bin/godot")
        self.prim = str(build / "target/debug/prim")
        self.sock = d.rt / "prim.sock"
        self.env = d.env({
            "PRIM_GODOT": godot, "PRIM_BIN": self.prim, "PRIM_SOCKET": str(self.sock),
            "PRIM_LOCAL_DEV_SHELL": "1",
            # Voice never opens a device: the session's test mode uses its private tone source and a null sink.
            # The tray still runs for real, on the private bus.
            "PRIM_SESSION_VOICE_TEST": "1", "PRIM_SESSION_TRAY_PRIVATE_BUS": "1",
            "PRIM_DAEMON_ARGS": f"--relay none --bind 127.0.0.1:0 --state-dir {d.rt}/room-state",
            "PRIM_NAME": "rig",
        })
        self.launcher: subprocess.Popen | None = None
        self.mine: dict[str, tuple[int, str]] = {}  # label -> (pid, start time)

    def launch(self):
        self.pt.stage(self.build, self.env)  # native library in place, import once
        cmd = self.pt.session_open_cmd(self.build, self.env, ["--name", "rig"])
        assert cmd, "this bundle has no `prim open`"
        self.d.refuse_if_real()
        lf = open(self.d.out / "launcher.log", "wb")
        self.launcher = subprocess.Popen(cmd, cwd=self.build, env=self.env, stdout=lf, stderr=subprocess.STDOUT,
                                         stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=rigmod.die_with_parent)
        self.d.rig.procs.append(self.launcher)
        self.remember("launcher", self.launcher.pid)

    def remember(self, label, pid):
        if isinstance(pid, int) and pid and starttime(pid):
            self.mine.setdefault(label, (pid, starttime(pid)))

    def mine_alive(self, label):
        pid, st = self.mine[label]
        return starttime(pid) == st and alive(pid)

    def ctl(self, *a, timeout=15):
        try:
            r = subprocess.run([self.prim, "ctl", "--socket", str(self.sock), *a], env=self.env, capture_output=True, text=True, timeout=timeout)
            return json.loads(r.stdout)
        except Exception as e:
            return {"_error": str(e)}

    def status(self):
        return self.ctl("session", "status")

    def learn(self):
        """Every process of the product, recorded with its start time (by pid, never by name)."""
        st = self.status()
        if "_error" in st:
            return st
        self.remember("session", st.get("pid"))
        self.remember("voice", (st.get("voice") or {}).get("pid"))
        self.remember("room", st.get("room_pid"))
        self.remember("engine", (st.get("window") or {}).get("client_pid"))
        return st

    def product_pids_by_token(self):
        """Processes carrying the harness token that are not rig infrastructure: nothing of ours may remain."""
        infra = {p for p, _ in self.d.pids.values()}
        # descendants of infrastructure (waybar helpers, ...)
        changed = True
        while changed:
            changed = False
            for pid_dir in Path("/proc").iterdir():
                if not pid_dir.name.isdigit():
                    continue
                try:
                    ppid = int(Path(f"/proc/{pid_dir.name}/stat").read_text().rsplit(")", 1)[1].split()[1])
                except (OSError, IndexError, ValueError):
                    continue
                if ppid in infra and int(pid_dir.name) not in infra:
                    infra.add(int(pid_dir.name))
                    changed = True
        return [p for p, _ in ht._carriers(self.d.rig.token) if p not in infra and ht._alive(p) and p != os.getpid()]


def fail_artifacts(d: rigmod.Desktop, prod: Product | None, why: str):
    shot = d.screenshot("failure.png")
    try:
        (d.out / "toplevels.json").write_text(json.dumps(d.toplevels(), indent=1))
    except Exception as e:
        (d.out / "toplevels.json").write_text(str(e))
    if prod:
        try:
            (d.out / "session-status.json").write_text(json.dumps(prod.status(), indent=1))
        except Exception:
            pass
    (d.out / "why.txt").write_text(why + "\n")
    return shot


def toplevel_state(d: rigmod.Desktop):
    """(count, first toplevel dict or None, minimized, activated)"""
    try:
        tl = d.toplevels()
    except (OSError, ConnectionError, TimeoutError):
        return 0, None, False, False
    if not tl:
        return 0, None, False, False
    return len(tl), tl[0], tl[0]["minimized"], tl[0]["activated"]


def common_start(args, compositor, out: Path, res: Results, waybar=True):
    d = rigmod.Desktop(out, compositor=compositor, waybar=waybar)
    d.start()
    prod = Product(d, pick_build(args.build), res)
    prod.launch()
    return d, prod


def wait_up(d, prod, need_tray=True, secs=90):
    """The window is mapped, the session is up, and (with a host) the item is registered."""
    ok_win = wait_for(lambda: toplevel_state(d)[0] >= 1, secs)
    st = prod.learn()
    if need_tray:
        wait_for(lambda: d.items(), 30)
    return bool(ok_win), st


def scenario_hide_show_quit(args, out: Path, res: Results):
    d, prod = common_start(args, "labwc", out, res, waybar=args.break_ != "no-waybar")
    names = ("close_hides", "tray_show_restores", "tray_quit_leaves_nothing")
    try:
        ok_win, st = wait_up(d, prod, need_tray=args.break_ != "no-waybar")
        items = d.items()
        host = d.host_registered()
        pre = ok_win and (args.break_ == "no-waybar" or (bool(items) and host))
        if not pre:
            for n in names:
                res.add(n, False, f"setup: window={ok_win} host={host} items={items}")
            fail_artifacts(d, prod, "setup failed")
            return
        n0, top0, mini0, act0 = toplevel_state(d)
        item = items[0] if items else None
        item_pid_ok = bool(item) and d.item_pid(item) == prod.mine["session"][0]
        procs = [k for k in ("session", "engine") if k in prod.mine]
        # --- close, as the window manager's X would: the compositor asks the toplevel to close
        d.close_toplevel()
        hidden = wait_for(lambda: (lambda s: s[0] == 1 and s[2])(toplevel_state(d)), 25)
        n1, top1, mini1, _ = toplevel_state(d)
        time.sleep(2)  # a window that merely lags in quitting would be gone by now
        still = all(prod.mine_alive(k) for k in prod.mine if k != "launcher") and prod.mine_alive("launcher")
        n2, top2, mini2, _ = toplevel_state(d)
        item_stays = bool(d.items()) and d.host_registered()
        ok = bool(hidden) and mini2 and n2 == 1 and still and item_stays
        res.add(names[0], ok, json.dumps({"tray_item_is_session": item_pid_ok, "toplevels": n2, "minimized": mini2,
                                          "processes_alive": still, "item_registered": item_stays,
                                          "procs": sorted(prod.mine)}))
        if not ok:
            fail_artifacts(d, prod, "close did not hide")
        # --- tray Show
        if args.break_ != "show-noop":
            clicked = item and d.click(item, "Show")
        else:
            clicked = False
        if args.assist_unminimize and clicked:
            # A taskbar click would do this: the compositor-side restore, to see the assertion pass when the
            # window really is back. Not what the product does by itself; the line says so.
            time.sleep(2)
            d._tl.unminimize(top0["handle"])
        shown = wait_for(lambda: (lambda s: s[0] == 1 and not s[2] and s[3])(toplevel_state(d)), 12)
        n3, top3, mini3, act3 = toplevel_state(d)
        same = bool(top0) and bool(top3) and top0["handle"] == top3["handle"] and prod.mine_alive("engine")
        ok2 = bool(clicked) and bool(shown) and same
        detail = {"clicked": bool(clicked), "minimized": mini3, "activated": act3, "same_window": same,
                  "session_says_visible": bool((prod.status().get("window") or {}).get("visible"))}
        if args.assist_unminimize:
            detail["ASSISTED"] = "compositor-side unminimize after Show"
        if not ok2:
            fail_artifacts(d, prod, "show did not restore")
            if top3 and mini3:  # diagnosis: can the compositor restore it at all (it is not a rig fault)?
                d._tl.unminimize(top3["handle"])
                detail["compositor_unminimize_restores"] = bool(wait_for(lambda: (lambda s: s[0] == 1 and not s[2])(toplevel_state(d)), 5))
        res.add(names[1], ok2, json.dumps(detail))
        # --- tray Quit
        if args.break_ == "quit-noop":
            qclick = item and d.click(item, "Mute")
        else:
            qclick = item and d.click(item, "Quit")
        gone = wait_for(lambda: not any(prod.mine_alive(k) for k in prod.mine) and not prod.product_pids_by_token(), 25)
        left = [k for k in prod.mine if prod.mine_alive(k)] + [f"pid{p}" for p in prod.product_pids_by_token()]
        item_gone = wait_for(lambda: not d.items(), 5)
        top_gone = wait_for(lambda: toplevel_state(d)[0] == 0, 5)
        ok3 = bool(qclick) and bool(gone) and bool(item_gone) and bool(top_gone)
        res.add(names[2], ok3, json.dumps({"clicked": bool(qclick), "left": left, "item_left_watcher": bool(item_gone), "window_gone": bool(top_gone)}))
        if not ok3:
            fail_artifacts(d, prod, "quit left something")
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def scenario_waybar_dies(args, out: Path, res: Results):
    name = "tray_host_lost_shows_window"
    d, prod = common_start(args, "labwc", out, res)
    try:
        ok_win, st = wait_up(d, prod)
        if not (ok_win and d.items() and d.host_registered()):
            res.add(name, False, "setup failed")
            fail_artifacts(d, prod, "setup failed")
            return
        d.close_toplevel()
        hidden = wait_for(lambda: (lambda s: s[0] == 1 and s[2])(toplevel_state(d)), 25)
        if not hidden:
            res.add(name, False, "the window did not hide first")
            fail_artifacts(d, prod, "never hidden")
            return
        pid, stt = d.pids["waybar"]
        if starttime(pid) == stt:
            os.kill(pid, signal.SIGKILL)
        if args.assist_unminimize:
            time.sleep(6)  # the session has asked for the window by now (its lost-tray path)
            d._tl.unminimize(d.toplevels()[0]["handle"])
        back = wait_for(lambda: (lambda s: s[0] == 1 and not s[2])(toplevel_state(d)), 15)
        n, top, mini, act = toplevel_state(d)
        alive_all = all(prod.mine_alive(k) for k in prod.mine)
        ok = bool(back) and alive_all
        det = {"toplevels": n, "minimized": mini, "activated": act, "processes_alive": alive_all,
               "session_says_visible": bool((prod.status().get("window") or {}).get("visible"))}
        if args.assist_unminimize:
            det["ASSISTED"] = "compositor-side unminimize after the host died"
        res.add(name, ok, json.dumps(det))
        if not ok:
            fail_artifacts(d, prod, "window did not come back after the tray host died")
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def scenario_no_minimize(args, out: Path, res: Results):
    name = "no_minimize_close_quits"
    d, prod = common_start(args, "sway" if args.break_ != "labwc-as-sway" else "labwc", out, res)
    try:
        ok_win, st = wait_up(d, prod)
        if not (ok_win and d.items() and d.host_registered()):
            res.add(name, False, f"setup failed items={d.items()}")
            fail_artifacts(d, prod, "setup failed")
            return
        d.close_toplevel()
        gone = wait_for(lambda: not any(prod.mine_alive(k) for k in prod.mine) and not prod.product_pids_by_token(), 25)
        left = [k for k in prod.mine if prod.mine_alive(k)] + [f"pid{p}" for p in prod.product_pids_by_token()]
        top_gone = wait_for(lambda: toplevel_state(d)[0] == 0, 5)
        item_gone = wait_for(lambda: not d.items(), 5)
        collect_logs(d, prod)
        ok = bool(gone) and bool(top_gone) and bool(item_gone)
        res.add(name, ok, json.dumps({"left": left, "window_gone": bool(top_gone), "item_left_watcher": bool(item_gone)}))
        # "logs why": the engine's and the session's logs say the compositor ignored minimize
        logs = {f.name: f.read_text(errors="replace") for f in d.out.glob("*.log") if f.name.startswith(("state-", "launcher"))}
        needle = "compositor ignored minimize"
        hit = {k: [ln for ln in v.splitlines() if needle in ln][:1] for k, v in logs.items() if needle in v}
        res.add("no_minimize_logs_why", bool(hit), json.dumps(hit or {"searched": sorted(logs)}))
        if not ok:
            fail_artifacts(d, prod, "close under a compositor that ignores minimize did not quit")
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def collect_logs(d, prod):
    for f in (d.rt / "state").rglob("*.log"):
        try:
            shutil.copy2(f, d.out / f"state-{f.name}")
        except OSError:
            pass


SCENARIOS = {"hide_show_quit": scenario_hide_show_quit, "waybar_dies": scenario_waybar_dies, "no_minimize": scenario_no_minimize}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--scenario", choices=[*SCENARIOS, "all"], default="all")
    ap.add_argument("--build", help="a tried bundle (path, or sha prefix under ~/.cache/prim-try/builds); default: newest")
    ap.add_argument("--out", help="output directory (default /tmp/prim-desktop-tray-<pid>); removed on a full pass unless --keep")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--assist-unminimize", action="store_true",
                    help="after the tray's Show, ask the compositor to unminimize (as a taskbar click would): shows the Show assertion passing")
    ap.add_argument("--break", dest="break_", choices=["no-waybar", "show-noop", "quit-noop", "labwc-as-sway"],
                    help="a deliberate rig-side breakage: the named scenario must FAIL")
    args = ap.parse_args()
    out = Path(args.out or f"/tmp/prim-desktop-tray-{os.getpid()}")
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    res = Results()
    t0 = time.time()
    names = list(SCENARIOS) if args.scenario == "all" else [args.scenario]
    for n in names:
        sub = out / n
        sub.mkdir()
        t1 = time.time()
        try:
            SCENARIOS[n](args, sub, res)
        except SystemExit as e:
            if e.code not in (0, None):
                res.add(n, False, f"stopped: exit {e.code}")
        except Exception as e:  # a rig problem is a FAIL, with its reason
            import traceback
            (sub / "exception.txt").write_text(traceback.format_exc())
            res.add(n, False, f"rig error: {type(e).__name__}: {e}")
        print(f"  ({n}: {time.time() - t1:.0f} s)", flush=True)
    ok = all(r[1] for r in res.lines)
    print(f"{'ALL PASS' if ok else 'FAILED'}  {len(res.lines)} checks, {time.time() - t0:.0f} s")
    if ok and not args.keep:
        shutil.rmtree(out, ignore_errors=True)
    else:
        print(f"output: {out}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
