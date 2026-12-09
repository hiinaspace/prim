"""Generated avatar fixtures for the Avatars page's runners (test-avatars.py, test-avatars-shots.py). Not a command.

Only the bundled sample avatar is used: copies of it under other names, plus a broken file, an oversize one, a link, an empty
folder and a sidecar. Nothing here is a real person's avatar and nothing is kept in the repository."""
import os, shutil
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
    return d
