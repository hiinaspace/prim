#!/usr/bin/env python3
"""Desktop tray rig: Prim, started the product way, inside a real headless Wayland desktop with a real tray host.

Owner-judged property (S, 2026-12-08: hide = end the engine): close removes the window and ends the engine
process while the tray icon, the session, the room daemon and voice stay; tray Show starts a new engine that is
back in the same room; tray Quit leaves nothing of ours running. Agents run this instead of asking S to click.

Each scenario starts its own desktop (private D-Bus session bus, headless labwc or sway, waybar as the real
StatusNotifierWatcher and host, software Vulkan), launches `prim open --wait --client <engine>` exactly as
`prim-try` does (tools/prim-try `session_open_cmd`), makes a one-person room with voice on through the session
socket, and prints one PASS or FAIL line per property:

  hide_show_quit (labwc)  close_ends_engine (no engine process, session/room/voice the same and running, icon
                          registered, nothing restarts it), tray_show_starts_engine (a double Show starts one new
                          engine, same session and room), tray_quit_leaves_nothing
  waybar_dies    (labwc)  killing the tray host while the window is closed starts a window again (lost-tray path)
  no_surface_quits (labwc) closed to the tray, the tray host dies, the recovery window is killed: the session quits
                          and nothing of ours is left running
  no_minimize    (sway)   the same three checks on a compositor that ignores minimize (it is now the same path)

Nothing is read from a screenshot to pass. The window after Show is saved as a screenshot for a person to look
at (kept with --keep). On a FAIL one grim screenshot, the toplevel list and every log are saved under the output
directory, whose path is printed. Needs the tools in tools/desktop-rig/flake.nix:

    tools/desktop-rig/run                      # all scenarios, using the newest tried bundle
    tools/desktop-rig/run --scenario hide_show_quit --break no-waybar     # a deliberately broken run (should FAIL)

--break (rig-side breakages, to see an assertion go red): no-waybar (no tray host), show-noop (Show is not
sent), quit-noop (the Mute entry is clicked instead of Quit), engine-lingers (the close is never sent, so the
engine is still there when it should have ended).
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
        self.break_ = None
        self.mine: dict[str, tuple[int, str]] = {}  # label -> (pid, start time)

    def launch(self):
        self.pt.stage(self.build, self.env)  # native library in place, import once
        cmd = self.pt.session_open_cmd(self.build, self.env, ["--name", "rig"])
        assert cmd, "this bundle has no `prim open`"
        self.d.refuse_if_real()
        lf = open(self.d.out / "launcher.log", "wb")
        self.launcher = subprocess.Popen(cmd, cwd=self.build, env=self.env, stdout=lf, stderr=subprocess.STDOUT,
                                         stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=rigmod.die_with(os.getpid()))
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
    prod = None
    try:
        d.start()
        prod = Product(d, pick_build(args.build), res)
        prod.launch()
    except BaseException:
        # A setup failure must not leave the bus, the compositor or the tray host running into the
        # next scenario: the caller's try/finally only begins after this returns.
        try:
            d.stop(prim=prod.prim if prod else None)
        finally:
            raise
    return d, prod


def wait_up(d, prod, need_tray=True, secs=90):
    """The window is mapped, the session is up, and (with a host) the item is registered."""
    ok_win = wait_for(lambda: toplevel_state(d)[0] >= 1, secs)
    st = prod.learn()
    if need_tray:
        wait_for(lambda: d.items(), 30)
    return bool(ok_win), st


def make_room(prod: Product) -> bool:
    """A one-person room with voice on (the session's private tone and null sink), made through the
    session's own control socket: the part of the call that must survive the window."""
    prod.ctl("session", "create", "rig", "--relay=none", "--bind=127.0.0.1:0", f"--state-dir={prod.d.rt}/room-state", timeout=45)
    prod.ctl("session", "voice", "on")

    def up():
        s = prod.status()
        v = s.get("voice") or {}
        return s if s.get("room") == "up" and v.get("running") and v.get("audio_open") else None

    st = wait_for(up, 45)
    if st:
        prod.learn()
    return bool(st)


def new_engine(prod: Product, label: str):
    """The session's current window process, recorded under `label` (with its start time)."""
    pid = (prod.status().get("window") or {}).get("client_pid")
    prod.remember(label, pid)
    return pid


def engine_phases(prod: Product) -> list[str]:
    """The phases the newest engine's window went through, from its own log (the session appends one section
    per engine, each starting with a `--- time ---` line; see `_refresh` in client/net/room_session.gd)."""
    for f in (prod.d.rt / "state").rglob("client.log"):
        try:
            last = f.read_text(errors="replace").split("\n--- ")[-1]
        except OSError:
            continue
        return [ln.split()[3] for ln in last.splitlines() if ln.startswith("prim: window phase ")]
    return []


def engine_phase_logged(prod: Product, phase: str) -> bool:
    return phase in engine_phases(prod)


def stray_pids(prod: Product):
    """Processes of the product that are not the session, its voice, its room daemon or the launcher."""
    known = {prod.mine[k][0] for k in ("session", "voice", "room", "launcher") if k in prod.mine}
    return [p for p in prod.product_pids_by_token() if p not in known]


def close_ends_engine(d, prod, res, name, quiet_s=3):
    """The window's X, as the compositor sends it: the engine goes, the call and the tray icon stay."""
    before = prod.status()
    kept = {k: prod.mine[k] for k in ("session", "voice", "room") if k in prod.mine}
    if prod.break_ != "engine-lingers":  # rig-side breakage: the close is never sent, so the engine stays
        d.close_toplevel()
    ended = wait_for(lambda: not prod.mine_alive("engine") and toplevel_state(d)[0] == 0, 25)
    time.sleep(quiet_s)  # an engine that was merely slow to quit, or that is started again by itself, shows now
    st = prod.status()
    v = st.get("voice") or {}
    same = all(prod.mine_alive(k) for k in kept) and (st.get("pid"), st.get("room_pid"), v.get("pid")) == (
        before.get("pid"), before.get("room_pid"), (before.get("voice") or {}).get("pid"))
    voice_ok = bool(v.get("running") and v.get("audio_open")) and v.get("starts") == (before.get("voice") or {}).get("starts")
    no_engine = (st.get("window") or {}).get("client_pid") is None and not stray_pids(prod) and toplevel_state(d)[0] == 0
    item_stays = bool(d.items()) and d.host_registered()
    ok = bool(ended) and same and voice_ok and no_engine and item_stays and st.get("room") == "up"
    res.add(name, ok, json.dumps({"engine_ended": bool(ended), "session_room_voice_same": same, "voice_running": voice_ok,
                                  "no_engine_process": no_engine, "stray": stray_pids(prod), "item_registered": item_stays,
                                  "room": st.get("room")}))
    return ok


def show_starts_engine(d, prod, res, name, item, first_pid, double=False, secs=45):
    """The tray's Show with no window running: a new engine, the same session, and the room is up in it."""
    before = prod.status()
    clicked = bool(item and d.click(item, "Show"))
    if double and clicked:
        d.click(item, "Show")  # a double click: still one engine
    shown = wait_for(lambda: toplevel_state(d)[0] >= 1, secs)
    # Back in the room, with no join prompt: the new engine's own log says its menu went straight to in_room.
    in_room = wait_for(lambda: engine_phase_logged(prod, "in_room"), 90)
    time.sleep(1)
    no_prompt = "choose" not in engine_phases(prod)  # the host/join screen never showed
    st = prod.status()
    pid = new_engine(prod, name)
    n, top, mini, act = toplevel_state(d)
    one = n == 1 and len(stray_pids(prod)) == 1  # exactly one toplevel, one engine process
    same = (st.get("pid"), st.get("room_pid")) == (before.get("pid"), before.get("room_pid")) and st.get("room") == "up"
    fresh = bool(pid) and pid != first_pid and prod.mine_alive(name)
    ok = clicked and bool(shown) and bool(in_room) and no_prompt and one and same and fresh and not mini
    d.screenshot(f"{name}.png")  # kept in the output directory: the window is in the same room (looked at by a person)
    res.add(name, ok, json.dumps({"clicked": clicked, "toplevels": n, "minimized": mini, "engines": len(stray_pids(prod)),
                                  "new_engine": fresh, "same_session_and_room": same, "engine_in_room": bool(in_room), "no_join_prompt": no_prompt, "phases": engine_phases(prod)}))
    if not ok:
        fail_artifacts(d, prod, "show did not start one new engine in the same session")
    return ok


def quit_leaves_nothing(d, prod, res, name, item):
    qclick = (d.click(item, "Mute") if prod.break_ == "quit-noop" else d.click(item, "Quit")) if item else False
    gone = wait_for(lambda: not any(prod.mine_alive(k) for k in prod.mine) and not prod.product_pids_by_token(), 25)
    left = [k for k in prod.mine if prod.mine_alive(k)] + [f"pid{p}" for p in prod.product_pids_by_token()]
    item_gone = wait_for(lambda: not d.items(), 5)
    top_gone = wait_for(lambda: toplevel_state(d)[0] == 0, 5)
    ok = bool(qclick) and bool(gone) and bool(item_gone) and bool(top_gone)
    res.add(name, ok, json.dumps({"clicked": bool(qclick), "left": left, "item_left_watcher": bool(item_gone), "window_gone": bool(top_gone)}))
    if not ok:
        fail_artifacts(d, prod, "quit left something")
    return ok


def setup_with_room(args, d, prod, res, names):
    ok_win, st = wait_up(d, prod, need_tray=args.break_ != "no-waybar")
    items = d.items()
    host = d.host_registered()
    pre = ok_win and (args.break_ == "no-waybar" or (bool(items) and host))
    room = pre and make_room(prod)
    if not (pre and room):
        for n in names:
            res.add(n, False, f"setup: window={ok_win} host={host} items={items} room={room}")
        fail_artifacts(d, prod, "setup failed")
        return None
    prod.remember("engine", (prod.status().get("window") or {}).get("client_pid"))
    return items[0] if items else None


def scenario_hide_show_quit(args, out: Path, res: Results):
    d, prod = common_start(args, "labwc", out, res, waybar=args.break_ != "no-waybar")
    prod.break_ = args.break_
    names = ("close_ends_engine", "tray_show_starts_engine", "tray_quit_leaves_nothing")
    try:
        item = setup_with_room(args, d, prod, res, names)
        if item is None and args.break_ != "no-waybar":
            return
        first = prod.mine["engine"][0]
        # S, 2026-12-08: close ends the engine; the session, room, voice and the tray icon stay.
        if not close_ends_engine(d, prod, res, names[0]) and args.break_ != "no-waybar":
            fail_artifacts(d, prod, "close did not end the engine and keep the rest")
        if args.break_ != "show-noop":
            show_starts_engine(d, prod, res, names[1], item, first, double=True)
        else:
            res.add(names[1], False, "show-noop: Show was not sent")
        quit_leaves_nothing(d, prod, res, names[2], item)
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def scenario_waybar_dies(args, out: Path, res: Results):
    name = "tray_host_lost_shows_window"
    d, prod = common_start(args, "labwc", out, res)
    prod.break_ = args.break_
    try:
        if setup_with_room(args, d, prod, res, (name,)) is None:
            return
        first = prod.mine["engine"][0]
        d.close_toplevel()
        hidden = wait_for(lambda: not prod.mine_alive("engine") and toplevel_state(d)[0] == 0, 25)
        if not hidden:
            res.add(name, False, "the engine did not end first")
            fail_artifacts(d, prod, "never hidden")
            return
        pid, stt = d.pids["waybar"]
        if starttime(pid) == stt:
            os.kill(pid, signal.SIGKILL)
        # The session's lost-tray path: with no icon left to click it starts a window again (it shows, it does not quit).
        back = wait_for(lambda: toplevel_state(d)[0] >= 1, 45)
        in_room = wait_for(lambda: engine_phase_logged(prod, "in_room"), 90)
        time.sleep(1)
        st = prod.status()
        new = new_engine(prod, "engine_back")
        n, top, mini, act = toplevel_state(d)
        session_alive = all(prod.mine_alive(k) for k in ("session", "voice", "room"))
        ok = bool(back) and bool(in_room) and n == 1 and not mini and bool(new) and new != first and prod.mine_alive("engine_back") and session_alive \
            and st.get("room") == "up" and not st.get("tray_live", True)
        res.add(name, ok, json.dumps({"toplevels": n, "minimized": mini, "new_engine": bool(new) and new != first,
                                      "session_voice_room_alive": session_alive, "tray_live": st.get("tray_live"), "room": st.get("room")}))
        if not ok:
            fail_artifacts(d, prod, "window did not come back after the tray host died")
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def scenario_no_surface_quits(args, out: Path, res: Results):
    """The session never stays up with nothing to control it: closed to the tray, the tray host dies (the
    session starts one window again, once), and that window is killed too. No window and no icon: the session
    leaves the room and quits, and nothing of ours is left running."""
    name = "no_control_surface_quits"
    d, prod = common_start(args, "labwc", out, res)
    prod.break_ = args.break_
    try:
        if setup_with_room(args, d, prod, res, (name,)) is None:
            return
        d.close_toplevel()
        if not wait_for(lambda: not prod.mine_alive("engine") and toplevel_state(d)[0] == 0, 25):
            res.add(name, False, "the engine did not end first")
            fail_artifacts(d, prod, "never hidden")
            return
        pid, stt = d.pids["waybar"]
        if starttime(pid) == stt:
            os.kill(pid, signal.SIGKILL)
        back = wait_for(lambda: toplevel_state(d)[0] >= 1 and (prod.status().get("window") or {}).get("client_pid"), 45)
        rec = new_engine(prod, "recovery")
        if not (back and rec and prod.mine_alive("recovery")):
            res.add(name, False, f"no recovery window came back: {back} {rec}")
            fail_artifacts(d, prod, "no recovery window")
            return
        os.kill(rec, signal.SIGKILL)  # our own recovery window, by pid and start time recorded above
        gone = wait_for(lambda: not any(prod.mine_alive(k) for k in prod.mine) and not prod.product_pids_by_token(), 30)
        left = [k for k in prod.mine if prod.mine_alive(k)] + [f"pid{p}" for p in prod.product_pids_by_token()]
        res.add(name, bool(gone), json.dumps({"recovery_window_started": True, "left_running": left}))
        if not gone:
            fail_artifacts(d, prod, "the session stayed up with no window and no tray")
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def scenario_no_minimize(args, out: Path, res: Results):
    """sway ignores minimize. It no longer matters: closing ends the engine there too, the same path."""
    names = ("no_minimize_close_ends_engine", "no_minimize_show_starts_engine", "no_minimize_quit_leaves_nothing")
    d, prod = common_start(args, "sway", out, res)
    prod.break_ = args.break_
    try:
        item = setup_with_room(args, d, prod, res, names)
        if item is None:
            return
        first = prod.mine["engine"][0]
        close_ends_engine(d, prod, res, names[0])
        show_starts_engine(d, prod, res, names[1], item, first)
        quit_leaves_nothing(d, prod, res, names[2], item)
    finally:
        collect_logs(d, prod)
        d.stop(prim=prod.prim if prod else None)


def collect_logs(d, prod):
    for f in (d.rt / "state").rglob("*.log"):
        try:
            shutil.copy2(f, d.out / f"state-{f.name}")
        except OSError:
            pass


SCENARIOS = {"hide_show_quit": scenario_hide_show_quit, "waybar_dies": scenario_waybar_dies,
             "no_surface_quits": scenario_no_surface_quits, "no_minimize": scenario_no_minimize}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--scenario", choices=[*SCENARIOS, "all"], default="all")
    ap.add_argument("--build", help="a tried bundle (path, or sha prefix under ~/.cache/prim-try/builds); default: newest")
    ap.add_argument("--out", help="output directory (default /tmp/prim-desktop-tray-<pid>); removed on a full pass unless --keep")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--break", dest="break_", choices=["no-waybar", "show-noop", "quit-noop", "engine-lingers"],
                    help="a deliberate rig-side breakage: the named scenario must FAIL")
    args = ap.parse_args()
    out = Path(args.out or f"/tmp/prim-desktop-tray-{os.getpid()}")
    marker = ".made-by-test-desktop-tray"
    if out.exists() and any(out.iterdir()) and not (out / marker).exists():
        # Only a directory this script created may be emptied.
        print(f"refusing: --out {out} is not empty and was not created by this script", file=sys.stderr)
        return 2
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    (out / marker).write_text("")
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
