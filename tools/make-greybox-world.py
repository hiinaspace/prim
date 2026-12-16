#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy"]
# ///
"""Writes client/room/greybox.glb: the default room, a PRIM_world glTF (docs/PRIM_WORLD.md).

  tools/make-greybox-world.py [--out client/room/greybox.glb]

No Godot and no external assets: the geometry is boxes and quads, the metre grid is a
tiling texture drawn here (1 m tile, UV = metres, so a texel row is a line at a whole metre).
Re-run it and commit the .glb when the room changes; every number below is the room.

Room (metres, +Y up, the screen wall is at -Z and faces +Z, the origin is the spawn point):
  X -4..4, Z -6..6, height 3.6.  Screen 4.0 x 2.25 (16:9), centre 1.8 m up, 5.95 m from the origin
  (a 37 degree wide picture from the spawn, 53 degrees from 4 m, 31 degrees from the back wall).
"""
import argparse, json, struct, sys, zlib
from pathlib import Path
import numpy as np

ap = argparse.ArgumentParser()
ap.add_argument("--out", default=str(Path(__file__).resolve().parents[1] / "client/room/greybox.glb"))
ap.add_argument("--panel-marker", action="store_true", help="also place a video_panel marker (the video panel test world)")
_a = ap.parse_args()
out_path = _a.out

X0, X1, Z0, Z1, H = -4.0, 4.0, -6.0, 6.0, 3.6
SCREEN_W, SCREEN_H, SCREEN_Y = 4.0, 2.25, 1.8
SCREEN_Z = Z0 + 0.05

# ---- textures (sRGB bytes) -------------------------------------------------------------
N = 1024  # texels per metre


def grid_png(base, fine, metre, fine_px, metre_px):
    """A 1 m tile: `base` grey, a 10 cm line (`fine`, fine_px wide) and a 1 m line (`metre`, metre_px wide)
    centred on the tile edge so repeating puts it on whole metres. Edges are 1 texel soft so the mip
    chain fades the lines instead of flickering them."""
    c = (np.arange(N) + 0.5) / N * 1.0  # texel centres, metres
    def line(period_m, width_px):
        d = np.abs(((c / period_m) + 0.5) % 1.0 - 0.5) * period_m * N  # texels from the nearest line centre
        return np.clip((width_px / 2.0 + 0.5) - d, 0.0, 1.0)
    f, m = line(0.1, fine_px), line(1.0, metre_px)
    u = np.maximum(f[None, :], f[:, None])
    mm = np.maximum(m[None, :], m[:, None])
    img = base + (fine - base) * u
    img = img + (metre - img) * mm
    g = np.clip(np.round(img), 0, 255).astype(np.uint8)
    return png(np.stack([g, g, g], -1))


def png(rgb):
    h, w, _ = rgb.shape
    raw = b"".join(b"\x00" + rgb[y].tobytes() for y in range(h))
    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


FLOOR_PNG = grid_png(base=128, fine=116, metre=84, fine_px=3, metre_px=11)
WALL_PNG = grid_png(base=150, fine=146, metre=128, fine_px=2, metre_px=7)

# ---- geometry ----------------------------------------------------------------------------
buf = bytearray()
views, accessors, meshes, materials, images, textures, nodes = [], [], [], [], [], [], []


def add_view(data, target=None):
    while len(buf) % 4:
        buf.append(0)
    v = {"buffer": 0, "byteOffset": len(buf), "byteLength": len(data)}
    if target:
        v["target"] = target
    buf.extend(data)
    views.append(v)
    return len(views) - 1


def add_acc(arr, ctype, atype, target, minmax=False):
    a = {"bufferView": add_view(arr.tobytes(), target), "componentType": ctype, "count": len(arr), "type": atype}
    if minmax:
        a["min"], a["max"] = arr.min(0).tolist(), arr.max(0).tolist()
    accessors.append(a)
    return len(accessors) - 1


def mesh(name, pos, nrm, uv, idx, mat):
    pos, nrm, uv = (np.asarray(x, np.float32) for x in (pos, nrm, uv))
    attrs = {"POSITION": add_acc(pos, 5126, "VEC3", 34962, True), "NORMAL": add_acc(nrm, 5126, "VEC3", 34962),
             "TEXCOORD_0": add_acc(uv, 5126, "VEC2", 34962)}
    ia = add_acc(np.asarray(idx, np.uint16).reshape(-1), 5123, "SCALAR", 34963)
    meshes.append({"name": name, "primitives": [{"attributes": attrs, "indices": ia, "material": mat}]})
    return len(meshes) - 1


def quad(name, corners, uvs, mat):
    """corners a,b,c,d counter-clockwise seen from the side the normal points to."""
    a, b, c, d = (np.array(p, float) for p in corners)
    n = np.cross(b - a, c - a)
    n /= np.linalg.norm(n)
    return mesh(name, [a, b, c, d], [n] * 4, uvs, [0, 1, 2, 0, 2, 3], mat)


def box(name, size, mat):
    sx, sy, sz = (s / 2 for s in size)
    P, N_, U, I = [], [], [], []
    faces = [((0, 0, 1), (-1, -1, 1), (1, -1, 1), (1, 1, 1), (-1, 1, 1)), ((0, 0, -1), (1, -1, -1), (-1, -1, -1), (-1, 1, -1), (1, 1, -1)),
             ((1, 0, 0), (1, -1, 1), (1, -1, -1), (1, 1, -1), (1, 1, 1)), ((-1, 0, 0), (-1, -1, -1), (-1, -1, 1), (-1, 1, 1), (-1, 1, -1)),
             ((0, 1, 0), (-1, 1, 1), (1, 1, 1), (1, 1, -1), (-1, 1, -1)), ((0, -1, 0), (-1, -1, -1), (1, -1, -1), (1, -1, 1), (-1, -1, 1))]
    for n, *cs in faces:
        i = len(P)
        for cx, cy, cz in cs:
            P.append((cx * sx, cy * sy, cz * sz)); N_.append(n)
        U += [(0, 0), (1, 0), (1, 1), (0, 1)]
        I += [i, i + 1, i + 2, i, i + 2, i + 3]
    return mesh(name, P, N_, U, I, mat)


def material(name, color, tex=None, rough=1.0, unlit=False):
    m = {"name": name, "pbrMetallicRoughness": {"baseColorFactor": list(color) + [1.0], "metallicFactor": 0.0, "roughnessFactor": rough}}
    if tex is not None:
        m["pbrMetallicRoughness"]["baseColorTexture"] = {"index": tex}
    if unlit:
        m["extensions"] = {"KHR_materials_unlit": {}}
    materials.append(m)
    return len(materials) - 1


def texture(png_bytes):
    images.append({"bufferView": add_view(png_bytes), "mimeType": "image/png"})
    textures.append({"source": len(images) - 1, "sampler": 0})
    return len(textures) - 1


def lin(s):  # sRGB 0..1 -> linear factor for baseColorFactor
    return s ** 2.2 if s > 0.04 else s / 12.92


def node(name, **kw):
    nodes.append({"name": name, **kw})
    return len(nodes) - 1


t_floor, t_wall = texture(FLOOR_PNG), texture(WALL_PNG)
m_floor = material("Floor", (1, 1, 1), t_floor)
m_wall = material("Wall", (1, 1, 1), t_wall)
g = lin(0.62)
m_ceil = material("Ceiling", (g, g, g))
g = lin(0.10)
m_screen = material("Screen", (g, g, g), unlit=True)  # replaced by the picture at run time
g = lin(0.17)
m_dark = material("Dark", (g, g, g))
g = lin(0.62)
m_mark = material("Mark", (g, g, g))
m_axx = material("AxisX", (lin(0.62), lin(0.30), lin(0.30)))
m_axz = material("AxisZ", (lin(0.30), lin(0.40), lin(0.64)))

W, D = X1 - X0, Z1 - Z0
root_children = []
root_children.append(node("Floor", mesh=quad("Floor", [(X0, 0, Z1), (X1, 0, Z1), (X1, 0, Z0), (X0, 0, Z0)], [(0, W), (W, W), (W, 0), (0, 0)], m_floor)))
root_children.append(node("Ceiling", mesh=quad("Ceiling", [(X0, H, Z0), (X1, H, Z0), (X1, H, Z1), (X0, H, Z1)], [(0, 0)] * 4, m_ceil)))
# walls: u runs left to right as seen from inside, v is height in metres
root_children.append(node("WallScreen", mesh=quad("WallScreen", [(X0, 0, Z0), (X1, 0, Z0), (X1, H, Z0), (X0, H, Z0)], [(0, 0), (W, 0), (W, H), (0, H)], m_wall)))
root_children.append(node("WallBack", mesh=quad("WallBack", [(X1, 0, Z1), (X0, 0, Z1), (X0, H, Z1), (X1, H, Z1)], [(0, 0), (W, 0), (W, H), (0, H)], m_wall)))
root_children.append(node("WallLeft", mesh=quad("WallLeft", [(X0, 0, Z1), (X0, 0, Z0), (X0, H, Z0), (X0, H, Z1)], [(0, 0), (D, 0), (D, H), (0, H)], m_wall)))
root_children.append(node("WallRight", mesh=quad("WallRight", [(X1, 0, Z0), (X1, 0, Z1), (X1, H, Z1), (X1, H, Z0)], [(0, 0), (D, 0), (D, H), (0, H)], m_wall)))

# the origin and its axes, drawn as thin boxes lying on the floor
LW, LH = 0.04, 0.006
root_children.append(node("AxisX", mesh=box("AxisX", (W, LH, LW), m_axx), translation=[0, LH / 2, 0]))
root_children.append(node("AxisZ", mesh=box("AxisZ", (LW, LH, D), m_axz), translation=[0, LH / 2, 0]))
root_children.append(node("OriginMark", mesh=box("OriginMark", (0.30, LH * 2, 0.30), m_mark), translation=[0, LH, 0]))
# forward arrow: a flat triangle pointing to -Z (toward the screen), 1 m ahead of the origin
a, b, c = np.array([-0.22, 0.0, -0.55]), np.array([0.22, 0.0, -0.55]), np.array([0.0, 0.0, -1.25])
n = np.cross(b - a, c - a); n /= np.linalg.norm(n)
idx = [0, 1, 2] if n[1] > 0 else [0, 2, 1]
root_children.append(node("ForwardArrow", mesh=mesh("ForwardArrow", [a, b, c], [(0, 1, 0)] * 3, [(0, 0), (1, 0), (0.5, 1)], idx, m_mark), translation=[0, LH * 2.2, 0]))

# the screen (unlit, replaced by the film), a dark frame behind it, two speaker boxes
sc = node("Screen", mesh=quad("Screen", [(-SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, SCREEN_H / 2, 0), (-SCREEN_W / 2, SCREEN_H / 2, 0)], [(0, 1), (1, 1), (1, 0), (0, 0)], m_screen),
          translation=[0, SCREEN_Y, SCREEN_Z], extensions={"PRIM_world": {"role": "screen", "width": SCREEN_W, "height": SCREEN_H}})
root_children.append(sc)
root_children.append(node("ScreenFrame", mesh=box("ScreenFrame", (SCREEN_W + 0.16, SCREEN_H + 0.16, 0.04), m_dark), translation=[0, SCREEN_Y, SCREEN_Z - 0.021]))
SPK_X, SPK_SIZE = 3.0, (0.34, 0.6, 0.3)
for nm, ch, x in (("LeftSpeaker", "left", -SPK_X), ("RightSpeaker", "right", SPK_X)):
    root_children.append(node(nm, mesh=box(nm, SPK_SIZE, m_dark), translation=[x, SCREEN_Y, Z0 + SPK_SIZE[2] / 2],
                              extensions={"PRIM_world": {"role": "speaker", "channel": ch}}))
root_children.append(node("Spawn", translation=[0, 0, 0], extensions={"PRIM_world": {"role": "spawn"}}))
if _a.panel_marker:
    # the video panel on the left wall, centre 1.1 m up, turned to face +X (into the room); 2 m wide, so 1.09 m tall
    root_children.append(node("VideoPanel", translation=[X0 + 0.05, 1.1, -1.0], rotation=[0, 0.70710678, 0, 0.70710678],
                              extensions={"PRIM_world": {"role": "video_panel", "width": 2.0}}))

# one directional light from above and slightly behind the viewers (travelling toward the screen); no shadows (the loader leaves them off for this world)
d = np.array([0.05, -1.0, -0.30]); d /= np.linalg.norm(d)
f = np.array([0.0, 0.0, -1.0])  # a glTF light points down its node's -Z
ax = np.cross(f, d); s = np.linalg.norm(ax); cth = float(np.dot(f, d))
ax = ax / s; half = np.arctan2(s, cth) / 2
q = [*(ax * np.sin(half)), float(np.cos(half))]
root_children.append(node("Sun", rotation=[float(v) for v in q], extensions={"KHR_lights_punctual": {"light": 0}}))

gltf = {
    "asset": {"version": "2.0", "generator": "tools/make-greybox-world.py"},
    "extensionsUsed": ["PRIM_world", "KHR_lights_punctual", "KHR_materials_unlit"],
    "extensions": {
        "KHR_lights_punctual": {"lights": [{"type": "directional", "color": [1, 1, 1], "intensity": 0.3, "name": "Sun"}]},
        "PRIM_world": {"version": 1, "environment": {
            "sky_horizon": [0.5, 0.5, 0.5], "ground_horizon": [0.5, 0.5, 0.5], "ambient": [0.5, 0.5, 0.5], "ambient_energy": 1.0,
            "tonemap": "linear", "glow": False, "shadows": False},
            "scale_marks": {"x": [-3, 3], "z": [-5, 5], "heights": [1, 2, 3], "wall_x": X0 + 0.02}}},
    "scene": 0, "scenes": [{"name": "Greybox", "nodes": root_children}],
    "nodes": nodes, "meshes": meshes, "materials": materials, "textures": textures, "images": images,
    "samplers": [{"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}],
    "accessors": accessors, "bufferViews": views, "buffers": [{"byteLength": len(buf)}],
}
js = json.dumps(gltf, separators=(",", ":")).encode()
js += b" " * (-len(js) % 4)
while len(buf) % 4:
    buf.append(0)
total = 12 + 8 + len(js) + 8 + len(buf)
Path(out_path).write_bytes(struct.pack("<III", 0x46546C67, 2, total) + struct.pack("<II", len(js), 0x4E4F534A) + js + struct.pack("<II", len(buf), 0x004E4942) + bytes(buf))
print(f"wrote {out_path}: {total} bytes, {len(nodes)} nodes, {len(meshes)} meshes", file=sys.stderr)
