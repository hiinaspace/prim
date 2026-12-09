#!/usr/bin/env python3
"""Static check of client/openxr_action_map.tres against the actions the client reads.

Every action name read through an XRController3D anywhere in client/**/*.gd (get_float,
get_vector2, is_button_pressed, trigger_haptic_pulse) must exist in the map with the type its
reader needs, and be bound in the Valve Index, Oculus Touch and generic controller profiles.
Run: python3 tools/test-action-map.py [path/to/map.tres]   (exit 1 on any failure)
"""
import re, sys, pathlib

root = pathlib.Path(__file__).resolve().parent.parent
mapfile = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else root / "client/openxr_action_map.tres"
text = mapfile.read_text()

TYPES = {"0": "bool", "1": "float", "2": "vec2", "3": "pose", "4": "haptic"}
actions = {}  # id -> (name, type)
for m in re.finditer(r'\[sub_resource type="OpenXRAction" id="(\w+)"\]\n(.*?)\n\n', text, re.S):
    name = re.search(r'resource_name = "(\w+)"', m[2])[1]
    t = re.search(r"action_type = (\d)", m[2])
    actions[m[1]] = (name, TYPES[t[1]] if t else "float")  # Godot omits the default (float)
bindings = {m[1]: (actions[m[2]][0], m[3]) for m in re.finditer(
    r'\[sub_resource type="OpenXRIPBinding" id="(\w+)"\]\naction = SubResource\("(\w+)"\)\nbinding_path = "([^"]+)"', text)}
profiles = {}
for m in re.finditer(r'\[sub_resource type="OpenXRInteractionProfile" id="\w+"\]\ninteraction_profile_path = "([^"]+)"\nbindings = \[(.*?)\]', text):
    profiles[m[1]] = [bindings[b] for b in re.findall(r'OpenXRIPBinding_\w+', m[2]) if b in bindings]

READERS = [  # (regex, type the reader needs)
    (r'get_float\(\s*"(\w+)"', "float"),
    (r'get_vector2\(\s*"(\w+)"', "vec2"),
    (r'is_button_pressed\(\s*"(\w+)"', "bool"),
    (r'trigger_haptic_pulse\(\s*"(\w+)"', "haptic"),
]
read = {}  # name -> (type, where)
for f in sorted((root / "client").rglob("*.gd")):
    src = f.read_text()
    for rx, t in READERS:
        for m in re.finditer(rx, src):
            read.setdefault((m[1], t), f"{f.relative_to(root)}")
# the controller nodes' own pose action (XRController3D.pose defaults to "default")
read[("default_pose", "pose")] = "XRController3D default pose"
read[("aim_pose", "pose")] = "the laser's aim pose"
read[("grip_pose", "pose")] = "the body's hand pose"

REQUIRED = ["/interaction_profiles/valve/index_controller", "/interaction_profiles/oculus/touch_controller",
            "/interaction_profiles/khr/generic_controller"]
by_name = {n: t for n, t in actions.values()}
bad = 0
def check(ok, what):
    global bad
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        bad += 1

for (name, typ), where in sorted(read.items()):
    check(name in by_name, f"{name} ({where}) is declared in the map")
    if name not in by_name:
        continue
    check(by_name[name] == typ, f"{name} has type {by_name[name]}, read as {typ}")
    for p in REQUIRED:
        if name.endswith("_touch") and p.endswith("generic_controller"):
            continue  # the generic profile has no touch sensors; the thumb pose just stays relaxed there
        paths = [path for n, path in profiles.get(p, []) if n == name]
        check(bool(paths), f"{name} is bound in {p.split('/')[-1]}" + (f" ({', '.join(sorted(set(paths)))[:80]})" if paths else ""))
        if typ in ("bool", "float", "vec2", "pose") and name not in ("default_pose", "aim_pose", "grip_pose"):
            sides = {path.split("/")[3] for path in paths}
            check(sides >= {"left", "right"}, f"{name} is bound on both hands in {p.split('/')[-1]}")
for p in REQUIRED:
    check(p in profiles, f"the map has the {p.split('/')[-1]} profile")
# Index: A and B exist on both hands; the left B/Y menu button and left A/X mute are b and a clicks
idx = dict()
for n, path in profiles.get("/interaction_profiles/valve/index_controller", []):
    idx.setdefault(n, set()).add(path)
check("/user/hand/left/input/b/click" in idx.get("by_button", ()), "Index: left B (by_button) is /input/b/click")
check("/user/hand/left/input/a/click" in idx.get("ax_button", ()), "Index: left A (ax_button) is /input/a/click")
check("/user/hand/left/input/thumbstick" in idx.get("primary", ()) and "/user/hand/right/input/thumbstick" in idx.get("primary", ()), "Index: both thumbsticks drive primary")
print("test-action-map: " + ("FAILED (%d)" % bad if bad else "all passed"))
sys.exit(1 if bad else 0)
