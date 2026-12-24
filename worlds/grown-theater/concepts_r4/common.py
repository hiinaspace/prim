"""Shared pieces of the r4 concept prototypes: edit an existing PRIM_world glb (add UV2, textures, meshes, markup) and sample its rock surface.

Every concept takes any rock glb as input and derives what it needs from the mesh itself plus world-space functions, so the layer can be
re-run on a new shell. Nothing here changes the rock mesh."""
from __future__ import annotations

import io
import json
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "vines_r1"))
from glbread import read_glb, accessor, image_bytes  # noqa: E402

DIP_SIDE, DIP_FRONT = 36.0, 26.0
_a, _b = np.radians(DIP_SIDE), np.radians(DIP_FRONT)
BED_N = np.array([-np.tan(_b), 1.0, np.tan(_a)], np.float64)
BED_N = (BED_N / np.linalg.norm(BED_N)).astype(np.float32)
SCREEN_C = np.array([0.0, 1.8, -5.95], np.float32)
SCREEN_W, SCREEN_H = 4.0, 2.25


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def plane_noise(seed, n, kmin, kmax):
    """Same generator as theater_r3/build_rock_r3.py (seed 2032 with 8, 0.12, 0.45 is that shell's bed bending)."""
    r = np.random.default_rng(seed)
    d = r.normal(size=(n, 3))
    d /= np.linalg.norm(d, axis=1, keepdims=True)
    k = (d * r.uniform(kmin, kmax, size=(n, 1)) * 2 * np.pi).astype(np.float32)
    ph = r.uniform(0, 2 * np.pi, size=n).astype(np.float32)
    return lambda p: (np.sin(p @ k.T + ph).sum(1) / np.sqrt(n / 2.0)).astype(np.float32)


_wbed = plane_noise(2032, 8, 0.12, 0.45)


def bed_coord(P):
    """Metres up through the strata: the shell's own bedding function."""
    P = np.asarray(P, np.float32)
    return P @ BED_N + 0.12 * _wbed(P)


class Glb:
    def __init__(self, path):
        self.js, b = read_glb(path)
        self.bin = bytearray(b)
        js = self.js
        self.rock_mesh = [i for i, m in enumerate(js["meshes"]) if m["name"] == "TheaterRock"][0]
        self.rock_prim = js["meshes"][self.rock_mesh]["primitives"][0]
        at = self.rock_prim["attributes"]
        self.pos = accessor(js, b, at["POSITION"]).astype(np.float32)
        self.nrm = accessor(js, b, at["NORMAL"]).astype(np.float32)
        self.uv = accessor(js, b, at["TEXCOORD_0"]).astype(np.float32)
        self.idx = accessor(js, b, self.rock_prim["indices"]).astype(np.int64).reshape(-1, 3)
        self.markup = js["extensions"]["PRIM_world"]["materials"]["TheaterRock"]

    def image(self, tex):
        return np.asarray(Image.open(io.BytesIO(image_bytes(self.js, bytes(self.bin), self.js["textures"][tex]["source"]))))

    def orm(self):
        return self.image(self.js["materials"][self.rock_prim["material"]]["occlusionTexture"]["index"])

    def _view(self, data, target=None):
        while len(self.bin) % 4:
            self.bin.append(0)
        v = {"buffer": 0, "byteOffset": len(self.bin), "byteLength": len(data)}
        if target:
            v["target"] = target
        self.bin.extend(data)
        self.js["bufferViews"].append(v)
        return len(self.js["bufferViews"]) - 1

    def _acc(self, arr, ct, ty, target, mm=False, norm=False):
        a = {"bufferView": self._view(arr.tobytes(), target), "componentType": ct, "count": len(arr), "type": ty}
        if mm:
            a["min"], a["max"] = arr.min(0).tolist(), arr.max(0).tolist()
        if norm:
            a["normalized"] = True
        self.js["accessors"].append(a)
        return len(self.js["accessors"]) - 1

    def set_rock_uv2(self, uv2):
        self.rock_prim["attributes"]["TEXCOORD_1"] = self._acc(np.asarray(uv2, np.float32), 5126, "VEC2", 34962)

    def texture(self, arr, kind="png", quality=92):
        b = io.BytesIO()
        im = Image.fromarray(arr)
        if kind == "jpg":
            im.save(b, "JPEG", quality=quality, subsampling=0)
        else:
            im.save(b, "PNG", compress_level=3)
        self.js["images"].append({"bufferView": self._view(b.getvalue()), "mimeType": "image/jpeg" if kind == "jpg" else "image/png"})
        self.js["textures"].append({"source": len(self.js["images"]) - 1, "sampler": 0})
        return len(self.js["textures"]) - 1

    def add_mesh(self, name, pos, nrm, idx, uv=None, uv2=None, col=None):
        """A new node with its own material `name` (the stills harness gives it the concept's shader)."""
        pos, nrm = np.asarray(pos, np.float32), np.asarray(nrm, np.float32)
        at = {"POSITION": self._acc(pos, 5126, "VEC3", 34962, True), "NORMAL": self._acc(nrm, 5126, "VEC3", 34962)}
        if uv is not None:
            at["TEXCOORD_0"] = self._acc(np.asarray(uv, np.float32), 5126, "VEC2", 34962)
        if uv2 is not None:
            at["TEXCOORD_1"] = self._acc(np.asarray(uv2, np.float32), 5126, "VEC2", 34962)
        if col is not None:
            at["COLOR_0"] = self._acc(np.clip(np.asarray(col) * 255 + 0.5, 0, 255).astype(np.uint8), 5121, "VEC4", 34962, norm=True)
        ia = self._acc(np.asarray(idx, np.uint32).reshape(-1), 5125, "SCALAR", 34963)
        self.js["materials"].append({"name": name, "doubleSided": True, "pbrMetallicRoughness": {"baseColorFactor": [0.2, 0.2, 0.2, 1], "metallicFactor": 0.0, "roughnessFactor": 0.9}})
        self.js["meshes"].append({"name": name, "primitives": [{"attributes": at, "indices": ia, "material": len(self.js["materials"]) - 1}]})
        self.js["nodes"].append({"name": name, "mesh": len(self.js["meshes"]) - 1})
        self.js["scenes"][0]["nodes"].append(len(self.js["nodes"]) - 1)

    def write(self, path):
        while len(self.bin) % 4:
            self.bin.append(0)
        self.js["buffers"][0]["byteLength"] = len(self.bin)
        j = json.dumps(self.js, separators=(",", ":")).encode()
        j += b" " * (-len(j) % 4)
        with open(path, "wb") as f:
            f.write(struct.pack("<III", 0x46546C67, 2, 12 + 8 + len(j) + 8 + len(self.bin)) + struct.pack("<II", len(j), 0x4E4F534A) + j
                    + struct.pack("<II", len(self.bin), 0x004E4942) + bytes(self.bin))


def surface(glb: Glb, res=2048, cache=None):
    """World position, normal, AO and curvature of every rock texel at `res`: dict(mask, y, x, P, N, ao, curv)."""
    if cache and Path(cache).exists():
        d = np.load(cache)
        return {k: d[k] for k in d.files}
    import rock_bake as rb
    tan = np.zeros((len(glb.pos), 4), np.float32)
    tan[:, 0] = 1
    tan[:, 3] = 1
    r = rb.rasterize_uv_attributes(glb.pos, glb.nrm, tan, glb.uv, glb.idx, res=res)
    y, x = np.nonzero(r["mask"])
    orm = glb.orm()
    f = orm.shape[0] / res
    oy, ox = np.minimum(((y + 0.5) * f).astype(int), orm.shape[0] - 1), np.minimum(((x + 0.5) * f).astype(int), orm.shape[1] - 1)
    s = dict(mask=r["mask"], y=y, x=x, P=r["pos"][y, x], N=r["nrm"][y, x], ao=orm[oy, ox, 0].astype(np.float32) / 255, curv=orm[oy, ox, 2].astype(np.float32) / 255)
    if cache:
        np.savez(cache, **s)
    return s


def pack16(v):
    """0..1 -> two 8-bit channels whose weighted sum is linear, so bilinear filtering of both still interpolates the value exactly."""
    q = np.clip(np.asarray(v, np.float64) * 65535 + 0.5, 0, 65535).astype(np.uint32)
    return (q >> 8).astype(np.uint8), (q & 255).astype(np.uint8)


def to_image(s, chans, fill=0, radius=10):
    """Texel values (list of uint8 arrays, one per channel) -> padded RGB image."""
    from scipy import ndimage
    res = s["mask"].shape[0]
    img = np.full((res, res, 3), fill, np.uint8)
    for c, v in enumerate(chans):
        img[s["y"], s["x"], c] = v
    d, ii = ndimage.distance_transform_edt(~s["mask"], return_indices=True)
    f = (~s["mask"]) & (d <= radius)
    img[f] = img[ii[0][f], ii[1][f]]
    return img


def screen_keepout(P):
    """1 away from the screen, 0 in the calm frame around it."""
    dx = np.maximum(np.abs(P[:, 0]) - 2.35, 0)
    dy = np.maximum(np.maximum(0.45 - P[:, 1], P[:, 1] - 3.15), 0)
    dz = np.maximum(P[:, 2] + 5.95, 0)
    return smoothstep(0.5, 1.3, np.sqrt(dx * dx + dy * dy + dz * dz))
