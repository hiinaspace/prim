"""A tiny wlr-foreign-toplevel-management client in pure stdlib: list toplevels with their state, ask one to close.

Why not lswt/wlrctl: lswt prefers ext-foreign-toplevel-list, which carries no state (minimized, activated),
and the window state is the point of the rig. This one keeps a connection open, so a toplevel keeps its
handle: "the same window" is the same handle, not a title that matches.

The Wayland wire format is small: a message is `object id (u32), size<<16 | opcode (u32), args`, little endian,
strings are length (with the NUL) plus padded bytes, arrays likewise. Only what is needed is here.
"""
from __future__ import annotations

import os
import select
import socket
import struct
import time

STATES = {0: "maximized", 1: "minimized", 2: "activated", 3: "fullscreen"}


def _pad(n):
    return (n + 3) & ~3


class Toplevels:
    def __init__(self, runtime_dir: str, display: str):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(os.path.join(runtime_dir, display))
        self.buf = b""
        self.next_id = 2
        self.registry = self._new_id()
        self.mgr = None
        self.tops: dict[int, dict] = {}
        self.closed_ids: list[int] = []
        self.globals: dict[str, tuple[int, int]] = {}
        self._send(1, 1, struct.pack("<I", self.registry))  # wl_display.get_registry
        self.roundtrip()
        if "zwlr_foreign_toplevel_manager_v1" not in self.globals:
            raise RuntimeError("the compositor has no wlr-foreign-toplevel-management")
        name, ver = self.globals["zwlr_foreign_toplevel_manager_v1"]
        self.mgr = self._new_id()
        iface = b"zwlr_foreign_toplevel_manager_v1\0"
        args = struct.pack("<I", name) + struct.pack("<I", len(iface)) + iface.ljust(_pad(len(iface)), b"\0")
        args += struct.pack("<II", min(ver, 3), self.mgr)
        self._send(self.registry, 0, args)  # wl_registry.bind
        self.roundtrip()

    def _new_id(self):
        i = self.next_id
        self.next_id += 1
        return i

    def _send(self, obj, opcode, args=b""):
        self.sock.sendall(struct.pack("<II", obj, ((8 + len(args)) << 16) | opcode) + args)

    def roundtrip(self, timeout=5.0):
        cb = self._new_id()
        self._send(1, 0, struct.pack("<I", cb))  # wl_display.sync
        self._cb_done = False
        self._cb = cb
        end = time.time() + timeout
        while not self._cb_done and time.time() < end:
            self.pump(0.1)
        if not self._cb_done:
            raise TimeoutError("compositor did not answer a sync")

    def pump(self, timeout=0.0):
        """Read and handle whatever the compositor has sent."""
        while True:
            r, _, _ = select.select([self.sock], [], [], timeout)
            if not r:
                return
            data = self.sock.recv(65536)
            if not data:
                raise ConnectionError("the compositor closed the connection")
            self.buf += data
            timeout = 0.0
            while len(self.buf) >= 8:
                obj, w = struct.unpack_from("<II", self.buf)
                size, op = w >> 16, w & 0xFFFF
                if len(self.buf) < size:
                    break
                body, self.buf = self.buf[8:size], self.buf[size:]
                self._event(obj, op, body)

    @staticmethod
    def _str(body, off):
        (n,) = struct.unpack_from("<I", body, off)
        s = body[off + 4: off + 4 + n - 1].decode(errors="replace") if n else ""
        return s, off + 4 + _pad(n)

    def _event(self, obj, op, body):
        if obj == 1 and op == 0:
            raise RuntimeError(f"wayland protocol error: {body!r}")
        if obj == getattr(self, "_cb", None) and op == 0:
            self._cb_done = True
        elif obj == self.registry and op == 0:
            (name,) = struct.unpack_from("<I", body)
            iface, off = self._str(body, 4)
            (ver,) = struct.unpack_from("<I", body, off)
            self.globals[iface] = (name, ver)
        elif obj == self.mgr and op == 0:
            (hid,) = struct.unpack_from("<I", body)
            self.tops[hid] = {"handle": hid, "title": "", "app_id": "", "state": set(), "pending": {}, "ready": False}
        elif obj in self.tops:
            t = self.tops[obj]
            if op == 0:
                t["pending"]["title"] = self._str(body, 0)[0]
            elif op == 1:
                t["pending"]["app_id"] = self._str(body, 0)[0]
            elif op == 4:
                (n,) = struct.unpack_from("<I", body)
                t["pending"]["state"] = {STATES.get(v) for v in struct.unpack_from(f"<{n // 4}I", body, 4)}
            elif op == 5:  # done
                t.update(t.pop("pending"))
                t["pending"] = {}
                t["ready"] = True
            elif op == 6:  # closed
                self.closed_ids.append(obj)
                del self.tops[obj]

    def list(self):
        self.pump(0.05)
        return [{"handle": t["handle"], "title": t["title"], "app_id": t["app_id"], "minimized": "minimized" in t["state"],
                 "activated": "activated" in t["state"], "state": sorted(s for s in t["state"] if s)}
                for t in self.tops.values() if t["ready"]]

    def close(self, handle):
        self._send(handle, 5)  # zwlr_foreign_toplevel_handle_v1.close

    def unminimize(self, handle):
        self._send(handle, 3)

    def end(self):
        try:
            self.sock.close()
        except OSError:
            pass
