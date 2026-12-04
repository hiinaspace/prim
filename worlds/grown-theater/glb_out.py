"""Minimal glTF 2.0 writer for the grown-theater worlds: the greybox room's shell, screen, speakers and spawn
(same PRIM_world markup and numbers as tools/make-greybox-world.py) plus one rib mesh. Flat grey, no textures."""
import json, struct
import numpy as np

X0, X1, Z0, Z1, H = -4.0, 4.0, -6.0, 6.0, 3.6
SCREEN_W, SCREEN_H, SCREEN_Y = 4.0, 2.25, 1.8
SCREEN_Z = Z0 + 0.05


def lin(s):
    return s ** 2.2 if s > 0.04 else s / 12.92


class Glb:
    def __init__(self, generator):
        self.buf = bytearray(); self.views = []; self.acc = []; self.meshes = []; self.mats = []; self.nodes = []
        self.generator = generator

    def _view(self, data, target=None):
        while len(self.buf) % 4:
            self.buf.append(0)
        v = {"buffer": 0, "byteOffset": len(self.buf), "byteLength": len(data)}
        if target:
            v["target"] = target
        self.buf.extend(data); self.views.append(v)
        return len(self.views) - 1

    def _acc(self, arr, ctype, atype, target, minmax=False):
        a = {"bufferView": self._view(arr.tobytes(), target), "componentType": ctype, "count": len(arr), "type": atype}
        if minmax:
            a["min"], a["max"] = arr.min(0).tolist(), arr.max(0).tolist()
        self.acc.append(a)
        return len(self.acc) - 1

    def mesh(self, name, pos, nrm, idx, mat):
        pos, nrm = np.asarray(pos, np.float32), np.asarray(nrm, np.float32)
        attrs = {"POSITION": self._acc(pos, 5126, "VEC3", 34962, True), "NORMAL": self._acc(nrm, 5126, "VEC3", 34962)}
        idx = np.asarray(idx, np.uint32 if len(pos) > 65535 else np.uint16).reshape(-1)
        ia = self._acc(idx, 5125 if idx.dtype == np.uint32 else 5123, "SCALAR", 34963)
        self.meshes.append({"name": name, "primitives": [{"attributes": attrs, "indices": ia, "material": mat}]})
        return len(self.meshes) - 1

    def material(self, name, grey, unlit=False, double=False):
        g = lin(grey)
        m = {"name": name, "pbrMetallicRoughness": {"baseColorFactor": [g, g, g, 1.0], "metallicFactor": 0.0, "roughnessFactor": 1.0}}
        if double:
            m["doubleSided"] = True
        if unlit:
            m["extensions"] = {"KHR_materials_unlit": {}}
        self.mats.append(m)
        return len(self.mats) - 1

    def node(self, name, **kw):
        self.nodes.append({"name": name, **kw})
        return len(self.nodes) - 1

    def quad(self, name, corners, mat):
        a, b, c, d = (np.array(p, float) for p in corners)
        n = np.cross(b - a, c - a); n /= np.linalg.norm(n)
        return self.mesh(name, [a, b, c, d], [n] * 4, [0, 1, 2, 0, 2, 3], mat)

    def box(self, name, size, mat):
        sx, sy, sz = (s / 2 for s in size)
        P, N, I = [], [], []
        faces = [((0, 0, 1), (-1, -1, 1), (1, -1, 1), (1, 1, 1), (-1, 1, 1)), ((0, 0, -1), (1, -1, -1), (-1, -1, -1), (-1, 1, -1), (1, 1, -1)),
                 ((1, 0, 0), (1, -1, 1), (1, -1, -1), (1, 1, -1), (1, 1, 1)), ((-1, 0, 0), (-1, -1, -1), (-1, -1, 1), (-1, 1, 1), (-1, 1, -1)),
                 ((0, 1, 0), (-1, 1, 1), (1, 1, 1), (1, 1, -1), (-1, 1, -1)), ((0, -1, 0), (-1, -1, -1), (1, -1, -1), (1, -1, 1), (-1, -1, 1))]
        for n, *cs in faces:
            i = len(P)
            for cx, cy, cz in cs:
                P.append((cx * sx, cy * sy, cz * sz)); N.append(n)
            I += [i, i + 1, i + 2, i, i + 2, i + 3]
        return self.mesh(name, P, N, I, mat)

    def build_room(self, rib_mesh, rib_extras=None):
        floor, wall, ceil = self.material("Floor", 0.50), self.material("Wall", 0.58), self.material("Ceiling", 0.62)
        screen, dark, ribmat = self.material("Screen", 0.10, unlit=True), self.material("Dark", 0.17), self.material("Rib", 0.55)
        W, D = X1 - X0, Z1 - Z0
        ch = []
        ch.append(self.node("Floor", mesh=self.quad("Floor", [(X0, 0, Z1), (X1, 0, Z1), (X1, 0, Z0), (X0, 0, Z0)], floor)))
        ch.append(self.node("Ceiling", mesh=self.quad("Ceiling", [(X0, H, Z0), (X1, H, Z0), (X1, H, Z1), (X0, H, Z1)], ceil)))
        ch.append(self.node("WallScreen", mesh=self.quad("WallScreen", [(X0, 0, Z0), (X1, 0, Z0), (X1, H, Z0), (X0, H, Z0)], wall)))
        ch.append(self.node("WallBack", mesh=self.quad("WallBack", [(X1, 0, Z1), (X0, 0, Z1), (X0, H, Z1), (X1, H, Z1)], wall)))
        ch.append(self.node("WallLeft", mesh=self.quad("WallLeft", [(X0, 0, Z1), (X0, 0, Z0), (X0, H, Z0), (X0, H, Z1)], wall)))
        ch.append(self.node("WallRight", mesh=self.quad("WallRight", [(X1, 0, Z0), (X1, 0, Z1), (X1, H, Z1), (X1, H, Z0)], wall)))
        ch.append(self.node("Screen", mesh=self.quad("Screen", [(-SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, SCREEN_H / 2, 0), (-SCREEN_W / 2, SCREEN_H / 2, 0)], screen),
                            translation=[0, SCREEN_Y, SCREEN_Z], extensions={"PRIM_world": {"role": "screen", "width": SCREEN_W, "height": SCREEN_H}}))
        ch.append(self.node("ScreenFrame", mesh=self.box("ScreenFrame", (SCREEN_W + 0.16, SCREEN_H + 0.16, 0.04), dark), translation=[0, SCREEN_Y, SCREEN_Z - 0.021]))
        for nm, c, x in (("LeftSpeaker", "left", -3.0), ("RightSpeaker", "right", 3.0)):
            ch.append(self.node(nm, mesh=self.box(nm, (0.34, 0.6, 0.3), dark), translation=[x, SCREEN_Y, Z0 + 0.15], extensions={"PRIM_world": {"role": "speaker", "channel": c}}))
        ch.append(self.node("Spawn", translation=[0, 0, 0], extensions={"PRIM_world": {"role": "spawn"}}))
        ch.append(self.node("Ribs", mesh=rib_mesh if isinstance(rib_mesh, int) else None, **({"extras": rib_extras} if rib_extras else {})))
        # one soft directional light, no shadows (as the greybox); angled slightly forward
        d = np.array([0.05, -1.0, -0.30]); d /= np.linalg.norm(d)
        f = np.array([0.0, 0.0, -1.0]); ax = np.cross(f, d); s = np.linalg.norm(ax); half = np.arctan2(s, float(f @ d)) / 2
        q = [*(ax / s * np.sin(half)), float(np.cos(half))]
        ch.append(self.node("Sun", rotation=[float(v) for v in q], extensions={"KHR_lights_punctual": {"light": 0}}))
        self.root = ch


    def build_chamber(self, parts, extras=None):
        """The PRIM_world room for a grown chamber: `parts` is a list of (name, (pos, nrm, idx), grey, double_sided) meshes (shell floor,
        rock, ribs, leaves ...), plus the same screen, frame, speakers, spawn and light as build_room."""
        screen, dark = self.material("Screen", 0.10, unlit=True), self.material("Dark", 0.17)
        ch = []
        for name, (pos, nrm, idx), grey, dbl in parts:
            if len(idx) == 0:
                continue
            m = self.material(name, grey, double=dbl)
            ch.append(self.node(name, mesh=self.mesh(name, pos, nrm, idx, m)))
        ch.append(self.node("Screen", mesh=self.quad("Screen", [(-SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, SCREEN_H / 2, 0), (-SCREEN_W / 2, SCREEN_H / 2, 0)], screen),
                            translation=[0, SCREEN_Y, SCREEN_Z], extensions={"PRIM_world": {"role": "screen", "width": SCREEN_W, "height": SCREEN_H}}))
        ch.append(self.node("ScreenFrame", mesh=self.box("ScreenFrame", (SCREEN_W + 0.16, SCREEN_H + 0.16, 0.04), dark), translation=[0, SCREEN_Y, SCREEN_Z - 0.021]))
        for nm, c, x in (("LeftSpeaker", "left", -3.0), ("RightSpeaker", "right", 3.0)):
            ch.append(self.node(nm, mesh=self.box(nm, (0.34, 0.6, 0.3), dark), translation=[x, SCREEN_Y, Z0 + 0.15], extensions={"PRIM_world": {"role": "speaker", "channel": c}}))
        ch.append(self.node("Spawn", translation=[0, 0, 0], extensions={"PRIM_world": {"role": "spawn"}}))
        d = np.array([0.05, -1.0, -0.30]); d /= np.linalg.norm(d)
        f = np.array([0.0, 0.0, -1.0]); ax = np.cross(f, d); s = np.linalg.norm(ax); half = np.arctan2(s, float(f @ d)) / 2
        q = [*(ax / s * np.sin(half)), float(np.cos(half))]
        ch.append(self.node("Sun", rotation=[float(v) for v in q], extensions={"KHR_lights_punctual": {"light": 0}}))
        if extras:
            self.nodes[ch[0]]["extras"] = extras
        self.root = ch

    def write(self, path, scene_name):
        gltf = {"asset": {"version": "2.0", "generator": self.generator},
                "extensionsUsed": ["PRIM_world", "KHR_lights_punctual", "KHR_materials_unlit"],
                "extensions": {"KHR_lights_punctual": {"lights": [{"type": "directional", "color": [1, 1, 1], "intensity": 0.3, "name": "Sun"}]},
                               "PRIM_world": {"version": 1, "environment": {"sky_horizon": [0.5, 0.5, 0.5], "ground_horizon": [0.5, 0.5, 0.5], "ambient": [0.5, 0.5, 0.5],
                                                                              "ambient_energy": 1.0, "tonemap": "linear", "glow": False, "shadows": False},
                                              **({} if getattr(self, "no_marks", False) else {"scale_marks": {"x": [-3, 3], "z": [-5, 5], "heights": [1, 2, 3], "wall_x": X0 + 0.02}})}},
                "scene": 0, "scenes": [{"name": scene_name, "nodes": self.root}],
                "nodes": [{k: v for k, v in n.items() if v is not None} for n in self.nodes], "meshes": self.meshes, "materials": self.mats,
                "accessors": self.acc, "bufferViews": self.views, "buffers": [{"byteLength": len(self.buf)}]}
        js = json.dumps(gltf, separators=(",", ":")).encode(); js += b" " * (-len(js) % 4)
        while len(self.buf) % 4:
            self.buf.append(0)
        total = 12 + 8 + len(js) + 8 + len(self.buf)
        with open(path, "wb") as f:
            f.write(struct.pack("<III", 0x46546C67, 2, total) + struct.pack("<II", len(js), 0x4E4F534A) + js + struct.pack("<II", len(self.buf), 0x004E4942) + bytes(self.buf))
        return total
