"""Generated avatar fixtures for the Avatars page's runners (test-avatars.py, test-avatars-shots.py). Not a command.

Only the bundled sample avatar is used: copies of it under other names, plus a broken file, an oversize one, a link, an empty
folder and a sidecar. Nothing here is a real person's avatar and nothing is kept in the repository."""
import json, os, shutil, struct
from pathlib import Path

LONG = "a very long avatar name that goes on and on past the cap"


def make(bundle, dest):
    """Fill `dest` (a new empty directory) and return it. `bundle` is a tree with client/avatar/models/alicia.vrm."""
    src = Path(bundle) / "client/avatar/models/alicia.vrm"
    d = Path(dest)
    d.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, d / "Alicia One.vrm")
    shutil.copyfile(src, d / "kari_kari.vrm")
    (d / "Mine").mkdir()
    shutil.copyfile(src, d / "Mine" / "avatar.vrm")
    (d / "broken.vrm").write_bytes(os.urandom(4096))
    with open(d / "big.vrm", "wb") as f:  # the sample plus padding: over the test's lowered size limit
        f.write(src.read_bytes())
        f.write(b"\0" * (2 << 20))
    os.symlink(d / "Alicia One.vrm", d / "linked.vrm")
    (d / "empty-folder").mkdir()
    shutil.copyfile(src, d / "sidecar pal.vrm")
    (d / "sidecar pal.prim.json").write_text("{}")
    shutil.copyfile(src, d / "gnp‮gpj.vrm")  # a bidi control in the name: dropped from the shown name
    shutil.copyfile(src, d / (LONG + ".vrm"))
    shutil.copyfile(src, d / "sep\u2028ar\u2060ated.vrm")  # a line separator and a word joiner: dropped from the shown name
    return d


MARKER = "ZQMARKERZQ"


def make_marker(bundle, dest):
    """A folder with one avatar whose material, mesh, node and shape names, shader and preset carry MARKER, in a folder that
    carries it too: the importer's diagnostics (unknown shader, unrecognised preset, invalid blend shape index) fire on it, and
    none of them may print the marker. Returns the folder."""
    src = (Path(bundle) / "client/avatar/models/alicia.vrm").read_bytes()
    jlen = struct.unpack_from("<I", src, 12)[0]
    j = json.loads(src[20:20 + jlen])
    for key in ("materials", "meshes", "nodes"):
        for i, o in enumerate(j[key]):
            o["name"] = f"{MARKER}-{key}-{i}"
    v = j["extensions"]["VRM"]
    v["meta"]["title"] = MARKER + "-title"
    v["meta"]["author"] = MARKER + "-author"
    for m in v["materialProperties"]:
        m["name"] = MARKER + "-mat"
    v["materialProperties"][0]["shader"] = "VRM/Bogus-" + MARKER  # an unknown shader on a named material
    groups = v["blendShapeMaster"]["blendShapeGroups"]
    groups.append({"name": MARKER + "-shape", "presetName": MARKER + "-preset", "isBinary": False, "materialValues": [],
                   "binds": [{"mesh": 0, "index": 9999, "weight": 100}]})  # an invalid blend shape index, an unrecognised preset
    groups.append({"name": "plain", "presetName": "neutral", "isBinary": False, "binds": [],
                   "materialValues": [{"materialName": MARKER + "-unused-material", "propertyName": "_Color",
                                       "targetValue": [1, 1, 1, 1]}]})  # a material bind naming a material no mesh uses
    v["humanoid"]["humanBones"].append({"bone": MARKER + "-bone", "node": 0, "useDefaultValues": True})  # a bone name no table knows
    groups.append({"name": "plain2", "presetName": "neutral", "isBinary": False, "materialValues": [],
                   "binds": [{"mesh": 99999, "index": 0, "weight": 100}]})  # a bind naming a mesh that does not exist
    new = json.dumps(j, separators=(",", ":")).encode()
    new += b" " * (-len(new) % 4)
    rest = src[20 + jlen:]
    total = 12 + 8 + len(new) + len(rest)
    out = struct.pack("<III", 0x46546C67, 2, total) + struct.pack("<II", len(new), 0x4E4F534A) + new + rest
    d = Path(dest) / (MARKER + "-folder")
    d.mkdir(parents=True, exist_ok=True)
    (d / "avatar.vrm").write_bytes(out)
    return Path(dest)
