#!/usr/bin/env python3
"""Evidence tool, not product: a copy of a tried bundle (symlinks) whose client asks "am I focused" from the
engine's focus-in/out notifications instead of `DisplayServer.window_is_focused()`, which stays false on Wayland
in the rig. Used to see the no-minimize scenario go green. Usage: focus-candidate-build.py BUNDLE DEST"""
import os, re, sys
from pathlib import Path
src, dst = Path(sys.argv[1]).resolve(), Path(sys.argv[2])
def farm(s, d, skip):
    d.mkdir(parents=True, exist_ok=True)
    for e in s.iterdir():
        t = d / e.name
        if t.exists() or t.is_symlink():
            continue
        if e.name in skip:
            continue
        t.symlink_to(e)
farm(src, dst, {"client"})
farm(src / "client", dst / "client", {"net"})
farm(src / "client/net", dst / "client/net", {"room_session.gd"})
g = (src / "client/net/room_session.gd").read_text()
assert "DisplayServer.window_is_focused()" in g
g = g.replace("DisplayServer.window_is_focused()", "_focus_in")
g = g.replace("func _notification(what: int) -> void:\n", "var _focus_in := false\n\nfunc _notification(what: int) -> void:\n\tif what == NOTIFICATION_APPLICATION_FOCUS_IN:\n\t\t_focus_in = true\n\telif what == NOTIFICATION_APPLICATION_FOCUS_OUT:\n\t\t_focus_in = false\n", 1)
if "compositor ignored minimize" not in g:  # the log line the fix round adds (3635ded), for bundles before it
    g = g.replace("\t\tif _focus_in:\n", "\t\tif _focus_in:\n\t\t\tprinterr(\"prim: compositor ignored minimize (the window is still focused); close quits\")\n", 1)
(dst / "client/net/room_session.gd").write_text(g)
