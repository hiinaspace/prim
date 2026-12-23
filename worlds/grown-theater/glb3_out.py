"""glTF 2.0 writer for grown-theater iteration 3: textured PBR materials (base colour, normal, occlusion/roughness/metallic, emissive),
meshes with TEXCOORD_0 / TANGENT / COLOR_0, and the PRIM_world markup (screen with an optional area light, speakers, spawn, sun).
Standard glTF only: core PBR plus KHR_lights_punctual, KHR_materials_unlit (screen) and KHR_materials_emissive_strength (not needed: emissive
factors stay below 1)."""
import io, json, struct
import numpy as np
from PIL import Image, ImageFile
ImageFile.MAXBLOCK = 2 ** 27

X0, X1, Z0, Z1, H = -4.0, 4.0, -6.0, 6.0, 3.6
SCREEN_W, SCREEN_H, SCREEN_Y = 4.0, 2.25, 1.8
SCREEN_Z = Z0 + 0.05


def encode_image(arr, kind, quality=88):
    """arr: uint8 (h,w) or (h,w,3). kind 'png' or 'jpg' (4:4:4 so packed channels do not bleed). Returns (bytes, mime)."""
    im = Image.fromarray(arr)
    b = io.BytesIO()
    if kind == "jpg":
        im.convert("RGB").save(b, "JPEG", quality=quality, subsampling=0, optimize=True)
        return b.getvalue(), "image/jpeg"
    im.save(b, "PNG", optimize=True)
    return b.getvalue(), "image/png"


class Glb3:
    def __init__(self, generator):
        self.buf = bytearray(); self.views = []; self.acc = []; self.meshes = []; self.mats = []; self.nodes = []
        self.images = []; self.textures = []; self.generator = generator; self.root = []
        self.image_bytes = 0
        self.markup = None  # PRIM_world.materials (iteration 4)

    def _view(self, data, target=None):
        while len(self.buf) % 4:
            self.buf.append(0)
        v = {"buffer": 0, "byteOffset": len(self.buf), "byteLength": len(data)}
        if target:
            v["target"] = target
        self.buf.extend(data); self.views.append(v)
        return len(self.views) - 1

    def _acc(self, arr, ctype, atype, target, minmax=False, norm=False):
        a = {"bufferView": self._view(arr.tobytes(), target), "componentType": ctype, "count": len(arr), "type": atype}
        if norm:
            a["normalized"] = True
        if minmax:
            a["min"], a["max"] = arr.min(0).tolist(), arr.max(0).tolist()
        self.acc.append(a)
        return len(self.acc) - 1

    def texture(self, arr, kind="jpg", quality=88):
        data, mime = encode_image(arr, kind, quality)
        self.image_bytes += len(data)
        iv = self._view(data)
        self.images.append({"bufferView": iv, "mimeType": mime})
        self.textures.append({"source": len(self.images) - 1, "sampler": 0})
        return len(self.textures) - 1

    def mesh(self, name, pos, nrm, idx, mat, uv=None, tan=None, col=None):
        pos, nrm = np.asarray(pos, np.float32), np.asarray(nrm, np.float32)
        attrs = {"POSITION": self._acc(pos, 5126, "VEC3", 34962, True), "NORMAL": self._acc(nrm, 5126, "VEC3", 34962)}
        if tan is not None:
            attrs["TANGENT"] = self._acc(np.asarray(tan, np.float32), 5126, "VEC4", 34962)
        if uv is not None:
            attrs["TEXCOORD_0"] = self._acc(np.asarray(uv, np.float32), 5126, "VEC2", 34962)
        if col is not None:
            attrs["COLOR_0"] = self._acc(np.clip(np.asarray(col) * 255 + 0.5, 0, 255).astype(np.uint8), 5121, "VEC3", 34962, norm=True)
        idx = np.asarray(idx, np.uint32 if len(pos) > 65535 else np.uint16).reshape(-1)
        ia = self._acc(idx, 5125 if idx.dtype == np.uint32 else 5123, "SCALAR", 34963)
        self.meshes.append({"name": name, "primitives": [{"attributes": attrs, "indices": ia, "material": mat}]})
        return len(self.meshes) - 1

    def material(self, name, base_tex=None, base_factor=(1, 1, 1), normal_tex=None, normal_scale=1.0, orm_tex=None, rough=1.0, metal=0.0,
                 emis_tex=None, emis_factor=None, unlit=False, double=False):
        pbr = {"baseColorFactor": [*[float(x) for x in base_factor], 1.0], "metallicFactor": float(metal), "roughnessFactor": float(rough)}
        if base_tex is not None:
            pbr["baseColorTexture"] = {"index": base_tex}
        m = {"name": name, "pbrMetallicRoughness": pbr}
        if orm_tex is not None:
            pbr["metallicRoughnessTexture"] = {"index": orm_tex}
            m["occlusionTexture"] = {"index": orm_tex}
        if normal_tex is not None:
            m["normalTexture"] = {"index": normal_tex, "scale": float(normal_scale)}
        if emis_factor is not None:
            m["emissiveFactor"] = [float(x) for x in emis_factor]
            if emis_tex is not None:
                m["emissiveTexture"] = {"index": emis_tex}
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

    def build(self, mesh_nodes, screen_light=None, ssr=True, ambient=(0.5, 0.5, 0.5), ambient_energy=1.0, extras=None):
        """mesh_nodes: list of (name, mesh index). Adds the screen (unlit), frame, speakers, spawn, sun."""
        screen_mat = self.material("Screen", base_factor=(0.1, 0.1, 0.1), unlit=True)
        dark = self.material("ScreenFrame", base_factor=(0.01, 0.01, 0.012), rough=0.6)
        ch = [self.node(n, mesh=m) for n, m in mesh_nodes]
        sx = {"role": "screen", "width": SCREEN_W, "height": SCREEN_H}
        if screen_light:
            sx["light"] = screen_light
        ch.append(self.node("Screen", mesh=self.quad("Screen", [(-SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, -SCREEN_H / 2, 0), (SCREEN_W / 2, SCREEN_H / 2, 0), (-SCREEN_W / 2, SCREEN_H / 2, 0)], screen_mat),
                            translation=[0, SCREEN_Y, SCREEN_Z], extensions={"PRIM_world": sx}))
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
        self.env = {"sky_horizon": [0.02, 0.02, 0.03], "ground_horizon": [0.02, 0.02, 0.03], "ambient": list(ambient), "ambient_energy": ambient_energy,
                    "tonemap": "filmic", "glow": False, "shadows": False, "ssr": ssr}

    def write(self, path, scene_name):
        gltf = {"asset": {"version": "2.0", "generator": self.generator},
                "extensionsUsed": ["PRIM_world", "KHR_lights_punctual", "KHR_materials_unlit"] + sorted({k for m in self.mats for k in m.get("extensions", {})} - {"KHR_materials_unlit"}),
                "extensions": {"KHR_lights_punctual": {"lights": [{"type": "directional", "color": [1, 1, 1], "intensity": 0.3, "name": "Sun"}]},
                               "PRIM_world": dict({"version": 1, "environment": self.env}, **({"materials": self.markup} if self.markup else {}))},
                "scene": 0, "scenes": [{"name": scene_name, "nodes": self.root}],
                "nodes": [{k: v for k, v in n.items() if v is not None} for n in self.nodes], "meshes": self.meshes, "materials": self.mats,
                "accessors": self.acc, "bufferViews": self.views, "buffers": [{"byteLength": len(self.buf)}]}
        if self.images:
            gltf["images"] = self.images
            gltf["textures"] = self.textures
            gltf["samplers"] = [{"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}]
        js = json.dumps(gltf, separators=(",", ":")).encode(); js += b" " * (-len(js) % 4)
        while len(self.buf) % 4:
            self.buf.append(0)
        total = 12 + 8 + len(js) + 8 + len(self.buf)
        with open(path, "wb") as f:
            f.write(struct.pack("<III", 0x46546C67, 2, total) + struct.pack("<II", len(js), 0x4E4F534A) + js + struct.pack("<II", len(self.buf), 0x004E4942) + bytes(self.buf))
        return total
