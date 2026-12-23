"""Minimal glTF/GLB reader: JSON + accessor arrays + embedded image bytes (no third-party deps beyond numpy)."""
import json, struct
import numpy as np

_CT = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
_NC = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}


def read_glb(path):
    b = open(path, "rb").read()
    jl, _ = struct.unpack_from("<II", b, 12)
    js = json.loads(b[20:20 + jl])
    off = 20 + jl
    bl, _ = struct.unpack_from("<II", b, off)
    binb = b[off + 8:off + 8 + bl]
    return js, binb


def accessor(js, binb, i):
    a = js["accessors"][i]
    v = js["bufferViews"][a["bufferView"]]
    n = _NC[a["type"]]
    dt = np.dtype(_CT[a["componentType"]])
    o = v.get("byteOffset", 0) + a.get("byteOffset", 0)
    arr = np.frombuffer(binb, dtype=dt, count=a["count"] * n, offset=o).reshape(a["count"], n if n > 1 else -1)
    return arr.reshape(-1) if n == 1 else arr


def image_bytes(js, binb, i):
    v = js["bufferViews"][js["images"][i]["bufferView"]]
    o = v.get("byteOffset", 0)
    return binb[o:o + v["byteLength"]]


def load_rock(path):
    """Returns dict(pos, nrm, uv, idx, tex={name: bytes}) of the TheaterRock mesh plus the full json for materials."""
    js, b = read_glb(path)
    mi = [i for i, m in enumerate(js["meshes"]) if m["name"] == "TheaterRock"][0]
    p = js["meshes"][mi]["primitives"][0]
    at = p["attributes"]
    mat = js["materials"][p["material"]]
    tex = {}
    for k, ref in (("alb", mat["pbrMetallicRoughness"].get("baseColorTexture")), ("nrm", mat.get("normalTexture")),
                   ("orm", mat.get("occlusionTexture")), ("ems", mat.get("emissiveTexture"))):
        if ref is not None:
            tex[k] = image_bytes(js, b, js["textures"][ref["index"]]["source"])
    return dict(pos=accessor(js, b, at["POSITION"]), nrm=accessor(js, b, at["NORMAL"]), uv=accessor(js, b, at["TEXCOORD_0"]),
                idx=accessor(js, b, p["indices"]).astype(np.int64).reshape(-1, 3), tex=tex, js=js)
