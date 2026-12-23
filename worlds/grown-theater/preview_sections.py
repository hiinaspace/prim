import sys, numpy as np, time
sys.path.insert(0, "worlds/grown-theater")
import chamber as ch
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt
name, h = sys.argv[1], float(sys.argv[2])
t = time.time()
c = ch.Chamber(ch.CHAMBERS[name], h)
c.field()
print("field", time.time() - t, c.shape)
f = c.f
fig, ax = plt.subplots(2, 2, figsize=(14, 9))
X, Y, Z = c.ax
def show(a, img, ext, title):
    a.imshow(img.T, origin="lower", extent=ext, cmap="RdBu_r", vmin=-1.5, vmax=1.5, aspect="equal"); a.contour(img.T, [0], extents=ext, colors="k", linewidths=0.8) if False else None
    a.contour(np.linspace(ext[0], ext[1], img.shape[0]), np.linspace(ext[2], ext[3], img.shape[1]), img.T, [0], colors="k", linewidths=0.8); a.set_title(title)
iy = int(np.searchsorted(Y, 1.7)); show(ax[0,0], f[:, iy, :], [X[0], X[-1], Z[0], Z[-1]], "plan y=1.7 (x right, z up)")
iy = int(np.searchsorted(Y, 3.3)); show(ax[0,1], f[:, iy, :], [X[0], X[-1], Z[0], Z[-1]], "plan y=3.3")
ix = int(np.searchsorted(X, 0.0)); show(ax[1,0], f[ix], [Z[0], Z[-1], Y[0], Y[-1]], "section x=0 (z right, y up)")
iz = int(np.searchsorted(Z, 3.0)); show(ax[1,1], f[:, :, iz], [X[0], X[-1], Y[0], Y[-1]], "cross z=3")
plt.savefig(f"/w/out/prev-{name}.png", dpi=60)
