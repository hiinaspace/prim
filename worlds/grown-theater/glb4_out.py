"""glTF 2.0 writer for grown-theater iteration 4: iteration 3's writer plus a second UV set (TEXCOORD_1), a normal texture read on that set
(`texCoord: 1`, core glTF, so a plain viewer shows the tiling detail), textures that no material slot uses (the detail albedo, referenced from
`PRIM_world.materials`), and the markup itself."""
import numpy as np
from glb3_out import Glb3, X0, X1, Z0, Z1, H, SCREEN_W, SCREEN_H, SCREEN_Y, SCREEN_Z  # noqa: F401


class Glb4(Glb3):
    def material(self, name, normal_texcoord=None, **kw):
        i = super().material(name, **kw)
        if normal_texcoord is not None:
            self.mats[i]["normalTexture"]["texCoord"] = int(normal_texcoord)
        return i

    def mesh(self, name, pos, nrm, idx, mat, uv=None, tan=None, col=None, uv1=None):
        i = super().mesh(name, pos, nrm, idx, mat, uv=uv, tan=tan, col=col)
        if uv1 is not None:
            self.meshes[i]["primitives"][0]["attributes"]["TEXCOORD_1"] = self._acc(np.asarray(uv1, np.float32), 5126, "VEC2", 34962)
        return i
