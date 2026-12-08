"""A headless Wayland desktop with a real tray host, for agents (tools/desktop-rig).

What it starts, all inside one private runtime directory and tied to the calling script:
  - a private D-Bus session bus (`dbus-daemon`, our own socket),
  - a headless wlroots compositor (labwc, or sway for the "ignores minimize" mode),
  - waybar, which hosts a real StatusNotifierWatcher + host with its tray module.
It never touches the caller's compositor, session bus, sound server or XR runtime: the children get an
environment built from scratch, and `refuse_if_real()` checks every address before anything starts and
once more against the running processes.

Every process is spawned with PDEATHSIG (dies when the calling script dies, SIGKILL included), in its own
session, carrying the harness token (tools/harness_teardown.py), so a normal exit, a SIGTERM, or the next
run's `reap_stale()` finds and stops anything left, session daemons and voice included.

Needs on PATH (the flake in this directory provides them): dbus-daemon, labwc or sway, waybar, lswt, wlrctl,
grim, and python3 with dbus-python.
"""
from __future__ import annotations

import ctypes
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import harness_teardown as ht  # noqa: E402

WATCHER = "org.kde.StatusNotifierWatcher"


def die_with_parent(parent=None):
    """In the child, before exec: the kernel kills it when the calling script dies. Used as
    `preexec_fn=die_with_parent` or, with the parent's pid, as `preexec_fn=die_with(os.getpid())`:
    the parent is checked again after the signal is armed, since one that died between fork and
    prctl would never signal (the child is then re-parented and exits at once)."""
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if parent is not None and os.getppid() != parent:
        os._exit(1)


def die_with(parent):
    return lambda: die_with_parent(parent)


def starttime(pid):
    """Kernel start time of a process: with the pid, its identity (a reused pid is never ours)."""
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return None


def alive(pid):
    try:
        os.kill(pid, 0)
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, TypeError, IndexError):
        return False


def wait_for(fn, secs, step=0.2):
    end = time.time() + secs
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return None


class Refused(SystemExit):
    pass


class Desktop:
    def __init__(self, out: Path, compositor: str = "labwc", waybar: bool = True, mesa: str | None = None):
        assert compositor in ("labwc", "sway")
        self.out = Path(out)
        self.out.mkdir(parents=True, exist_ok=True)
        self.compositor_name = compositor
        self.want_waybar = waybar
        self.mesa = mesa or os.environ.get("PRIM_RIG_MESA")
        self.caller = {k: os.environ.get(k) for k in
                       ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "PULSE_SERVER", "XR_RUNTIME_JSON")}
        if os.environ.get("PRIM_RIG_PATH"):
            os.environ["PATH"] = os.environ["PRIM_RIG_PATH"] + ":" + os.environ.get("PATH", "")
        self.rig = ht.Rig("desktop-rig", out_dir=self.out, runtime_base="/tmp")
        self.rt = self.rig.rt
        self.bus_addr = f"unix:path={self.rt}/bus"
        self.wl = "wayland-rig"
        self.pids: dict[str, tuple[int, str]] = {}  # name -> (pid, start time)
        self.procs: dict[str, subprocess.Popen] = {}
        self._env = self._build_env()
        self.refuse_if_real()

    # ---- environment, from scratch -------------------------------------------------------
    def _build_env(self) -> dict:
        rt = self.rt
        for d in ("home", "cfg", "data", "state", "cache", "cfg/pulse", "cfg/waybar", "cfg/labwc", "cfg/sway"):
            (rt / d).mkdir(parents=True, exist_ok=True)
        # No sound server may autostart, and ALSA's default is a null device: nothing here reaches real audio.
        (rt / "cfg/pulse/client.conf").write_text("autospawn = no\ndefault-server = unix:/nonexistent-prim-rig\n")
        (rt / "asound.conf").write_text("pcm.!default { type null }\nctl.!default { type null }\n")
        e = {
            "PATH": ":".join(x for x in (os.environ.get("PRIM_RIG_PATH"), os.environ.get("PATH", "/usr/bin:/bin")) if x),
            "HOME": str(rt / "home"),
            "XDG_RUNTIME_DIR": str(rt),
            "XDG_CONFIG_HOME": str(rt / "cfg"),
            "XDG_DATA_HOME": str(rt / "data"),
            "XDG_STATE_HOME": str(rt / "state"),
            "XDG_CACHE_HOME": str(rt / "cache"),
            "DBUS_SESSION_BUS_ADDRESS": self.bus_addr,
            "WAYLAND_DISPLAY": self.wl,
            "XDG_SESSION_TYPE": "wayland",
            "XDG_CURRENT_DESKTOP": self.compositor_name,
            "PULSE_CLIENTCONFIG": str(rt / "cfg/pulse/client.conf"),
            "PULSE_SERVER": "unix:/nonexistent-prim-rig",
            "ALSA_CONFIG_PATH": str(rt / "asound.conf"),
            "LANG": "C.UTF-8",
        }
        # Software rendering only; the nix loader and ICD must come from the same package set as the engine.
        if self.mesa:
            e["VK_DRIVER_FILES"] = f"{self.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json"
            e["VK_LOADER_LAYERS_DISABLE"] = "~implicit~"
            e["LIBGL_ALWAYS_SOFTWARE"] = "1"
        for k in ("TERM", "TZ", "LC_ALL", "SSL_CERT_FILE", "FONTCONFIG_FILE", "FONTCONFIG_PATH", "XDG_DATA_DIRS", "GDK_PIXBUF_MODULE_FILE", "GIO_EXTRA_MODULES"):
            if k in os.environ:
                e[k] = os.environ[k]
        return e

    def env(self, extra: dict | None = None) -> dict:
        e = self.rig.env(self._env)
        for k, v in (extra or {}).items():
            if v is None:
                e.pop(k, None)
            else:
                e[k] = v
        return e

    # ---- the refusal rule ------------------------------------------------------------------
    def refuse_if_real(self):
        """Refuse before and while running if anything would reach the caller's desktop."""
        e, bad = self._env, []
        if str(self.rt) == (self.caller["XDG_RUNTIME_DIR"] or "").rstrip("/") or not str(self.rt).startswith("/tmp/"):
            bad.append(f"runtime dir {self.rt} is not our private one")
        if e["DBUS_SESSION_BUS_ADDRESS"] != self.bus_addr or self.caller["DBUS_SESSION_BUS_ADDRESS"] == self.bus_addr:
            bad.append("session bus address is not our private socket")
        if "/" in e["WAYLAND_DISPLAY"] or e["WAYLAND_DISPLAY"] == self.caller["WAYLAND_DISPLAY"]:
            bad.append("WAYLAND_DISPLAY is not our private socket name")
        for k in ("DISPLAY", "XR_RUNTIME_JSON", "PIPEWIRE_REMOTE", "WLR_BACKENDS_REAL"):
            if k in e:
                bad.append(f"{k} leaked into the rig environment")
        if self.caller["PULSE_SERVER"] and e["PULSE_SERVER"] == self.caller["PULSE_SERVER"]:
            bad.append("PULSE_SERVER is the caller's")
        # Running processes: the compositor must be headless and own our socket; the bus must be ours.
        for name, (pid, st) in self.pids.items():
            if starttime(pid) != st:
                continue
            try:
                penv = dict(kv.split(b"=", 1) for kv in Path(f"/proc/{pid}/environ").read_bytes().split(b"\0") if b"=" in kv)
            except OSError:
                continue
            if penv.get(b"DBUS_SESSION_BUS_ADDRESS", b"").decode() not in ("", self.bus_addr):
                bad.append(f"{name} (pid {pid}) is on another bus")
            wd = penv.get(b"WAYLAND_DISPLAY", b"").decode()
            if wd and (os.path.isabs(wd) or not (self.rt / wd).exists() and wd != "wayland-rig"):
                bad.append(f"{name} (pid {pid}) is on another compositor")
            if name == "compositor" and penv.get(b"WLR_BACKENDS") != b"headless":
                bad.append("the compositor is not headless")
        if bad:
            print("desktop-rig: REFUSING to run: " + "; ".join(bad), file=sys.stderr)
            raise Refused(4)

    # ---- processes -----------------------------------------------------------------------------
    def spawn(self, name: str, argv, extra_env: dict | None = None, cwd=None) -> subprocess.Popen:
        lf = open(self.out / f"{name}.log", "ab")
        p = subprocess.Popen([str(x) for x in argv], env=self.env(extra_env), stdout=lf, stderr=subprocess.STDOUT,
                             stdin=subprocess.DEVNULL, start_new_session=True, cwd=cwd, preexec_fn=die_with(os.getpid()))
        p.pname = name
        self.rig.procs.append(p)
        self.procs[name] = p
        self.pids[name] = (p.pid, starttime(p.pid))
        return p

    def start(self):
        self.refuse_if_real()
        # 1. the private bus
        # Our own bus config with no service directories: the private bus must never D-Bus-activate
        # the host's portals, keyrings or other services.
        conf = self.rt / "bus.conf"
        conf.write_text(f"<busconfig><type>session</type><keep_umask/><listen>{self.bus_addr}</listen><auth>EXTERNAL</auth>"
                        "<policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>"
                        "<allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>")
        self.spawn("dbus", extra_env={"WAYLAND_DISPLAY": None}, argv=["dbus-daemon", f"--config-file={conf}", "--nofork", "--nopidfile"])
        if not wait_for(lambda: (self.rt / "bus").exists(), 10):
            raise RuntimeError("private dbus-daemon did not come up; see dbus.log")
        # 2. the compositor, headless
        cenv = {"WAYLAND_DISPLAY": None, "WLR_BACKENDS": "headless", "WLR_RENDERER": "pixman", "WLR_LIBINPUT_NO_DEVICES": "1",
                "WLR_HEADLESS_OUTPUTS": "1", "XDG_SEAT": "rig"}
        if self.compositor_name == "labwc":
            self.spawn("compositor", ["labwc", "-C", self.rt / "cfg/labwc"], cenv)
        else:
            cfg = self.rt / "cfg/sway/config"
            cfg.write_text("output * resolution 1280x720\ndefault_border none\n")
            self.spawn("compositor", ["sway", "-c", cfg], cenv | {"WLR_NO_HARDWARE_CURSORS": "1"})
        if not wait_for(lambda: self._socket_ok(), 20):
            raise RuntimeError(f"{self.compositor_name} did not create its socket; see compositor.log")
        self.refuse_if_real()
        # A real seat has a keyboard; a headless one has none, so no window would ever be focused (and Godot
        # reads "focused" to tell a compositor that ignored minimize). wtype keeps a virtual keyboard for the
        # length of its initial sleep.
        self.spawn("keyboard", ["wtype", "-s", "3600000", "-k", "Shift_L"])
        # 3. a real tray host
        if self.want_waybar:
            (self.rt / "cfg/waybar/config.json").write_text(json.dumps({
                "layer": "top", "position": "top", "height": 28, "modules-right": ["tray"],
                "tray": {"icon-size": 18, "spacing": 6}}))
            (self.rt / "cfg/waybar/style.css").write_text("* { font-family: sans; font-size: 12px; } window#waybar { background: #202428; }\n")
            self.spawn("waybar", ["waybar", "-c", self.rt / "cfg/waybar/config.json", "-s", self.rt / "cfg/waybar/style.css"])
            if not wait_for(lambda: self.host_registered(), 20):
                raise RuntimeError("waybar never registered a StatusNotifierHost; see waybar.log")

    def _socket_ok(self):
        p = self.rt / self.wl
        return p.exists() and p.is_socket() or self._find_wayland_socket()

    def _find_wayland_socket(self):
        # wlroots compositors pick wayland-N themselves; adopt whatever they made inside our private dir.
        socks = [p for p in self.rt.glob("wayland-*") if p.is_socket()]
        if socks:
            self.wl = socks[0].name
            self._env["WAYLAND_DISPLAY"] = self.wl
            return True
        return False

    # ---- D-Bus (the private bus only) -------------------------------------------------------------
    def bus(self):
        import dbus
        if not hasattr(self, "_bus"):
            self._bus = dbus.bus.BusConnection(self.bus_addr)
        return self._bus

    def watcher_prop(self, name):
        import dbus
        try:
            o = self.bus().get_object(WATCHER, "/StatusNotifierWatcher", introspect=False)
            return dbus.Interface(o, "org.freedesktop.DBus.Properties").Get(WATCHER, name)
        except Exception:
            return None

    def host_registered(self) -> bool:
        return bool(self.watcher_prop("IsStatusNotifierHostRegistered"))

    def items(self) -> list[str]:
        v = self.watcher_prop("RegisteredStatusNotifierItems")
        return [str(x) for x in v] if v is not None else []

    def item_pid(self, item: str) -> int | None:
        import dbus
        svc = item.split("/")[0]
        try:
            return int(self.bus().get_object("org.freedesktop.DBus", "/org/freedesktop/DBus").GetConnectionUnixProcessID(
                svc, dbus_interface="org.freedesktop.DBus"))
        except Exception:
            return None

    def menu_layout(self, item: str):
        """[(id, label)] of the item's dbusmenu entries (top level), read with GetLayout."""
        import dbus
        svc, _, path = item.partition("/")
        path = "/" + path if path else "/StatusNotifierItem"
        o = self.bus().get_object(svc, path, introspect=False)
        menu = dbus.Interface(o, "org.freedesktop.DBus.Properties").Get("org.kde.StatusNotifierItem", "Menu")
        m = dbus.Interface(self.bus().get_object(svc, str(menu), introspect=False), "com.canonical.dbusmenu")
        m.AboutToShow(0)
        _rev, layout = m.GetLayout(0, -1, dbus.Array([], signature="s"))
        out = []
        for ch in layout[2]:
            props = ch[1]
            out.append((int(ch[0]), str(props.get("label", "")).replace("_", "")))
        return out, m

    def click(self, item: str, label_start: str) -> bool:
        """Send Event(id, "clicked") to the dbusmenu entry whose label starts with `label_start`."""
        import dbus
        entries, m = self.menu_layout(item)
        for i, lab in entries:
            if lab.startswith(label_start):
                m.Event(i, "clicked", dbus.String("", variant_level=1), dbus.UInt32(int(time.time())))
                return True
        return False

    # ---- windows, through wlr-foreign-toplevel ---------------------------------------------------------
    def toplevels(self) -> list[dict]:
        """Toplevels with state, from one persistent wlr-foreign-toplevel connection (a handle is a window's identity)."""
        import wlr_toplevel
        if getattr(self, "_tl", None) is None:
            self._tl = wlr_toplevel.Toplevels(str(self.rt), self.wl)
        return self._tl.list()

    def close_toplevel(self, handle: int | None = None) -> bool:
        """Ask the compositor to close a toplevel, as the window's X does (the toplevel is asked, never killed)."""
        tl = self.toplevels()
        if not tl:
            return False
        self._tl.close(handle if handle is not None else tl[0]["handle"])
        return True

    def screenshot(self, name="failure.png") -> Path | None:
        p = self.out / name
        try:
            subprocess.run(["grim", str(p)], env=self.env(), capture_output=True, timeout=30)
        except Exception:
            return None
        return p if p.exists() else None

    # ---- teardown ----------------------------------------------------------------------------------
    def stop(self, prim=None):
        return self.rig.teardown(prim=prim)
