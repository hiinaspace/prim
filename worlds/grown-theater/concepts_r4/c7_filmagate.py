"""c7 film agate: c1 and c2 joined. The same creeping agate, but its bands are the film: one band per half minute, colour from that moment, counted
inward from the rim, so every colony's rim is "now" and its heart is the oldest film. The record here is made up; nothing is recorded live yet."""
import numpy as np
import c2_agate
from c1_varves import PIG

ROCK = np.array([0.150, 0.155, 0.160])


def record(seed=9, n=2048):
    """Distance in from the rim -> colour. Scenes of three to six bands, a new pigment each scene, some scenes nearly rock-grey."""
    rng = np.random.default_rng(seed); c, w, last = [], [], -1
    while sum(w) < c2_agate.DMAX + 0.02:
        p = int(rng.choice([k for k in range(len(PIG)) if k != last])); last = p
        base = ROCK + (PIG[p] - ROCK) * rng.uniform(0.75, 1.35); wide = rng.uniform(0.0045, 0.0095)
        for _ in range(int(rng.integers(3, 7))):
            c.append(base * np.exp(rng.normal(0, 0.22))); w.append(wide * rng.uniform(0.6, 1.4))
        if rng.random() < 0.45:
            c.append(base * 0.4 + 0.36); w.append(0.0035)      # a milky line where the front stalled between scenes
    c, w = np.clip(c, 0.03, 0.8), np.array(w); e = np.concatenate([[0], np.cumsum(w)])
    d = c2_agate.DMAX - (np.arange(n) + 0.5) / n * c2_agate.DMAX
    i = np.clip(np.searchsorted(e, d, side="right") - 1, 0, len(c) - 1); f = (d - e[i]) / w[i]
    return np.concatenate([np.sqrt(np.clip(c[i] * (1.08 - 0.3 * f[:, None]), 0, 1)), np.zeros((n, 1))], 1)


def build(g, args):
    p = c2_agate.build(g, args, record(), True); p["c_glow"] = 0.06
    return p
