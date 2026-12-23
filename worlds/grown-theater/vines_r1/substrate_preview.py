# /// script
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Substrate-only world (whole R3 cave, grey rock, no ornament, no bake) with views from a JSON string: for choosing the ornament region."""
import sys, json
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent)); sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import numpy as np, vinelib as vl
from world import write_world
rock = vl.load_rock(sys.argv[1])
Path(sys.argv[2]).parent.mkdir(parents=True, exist_ok=True)
write_world(Path(sys.argv[2]), rock, rock, np.zeros((2048, 2048, 3), np.float32), [], json.loads(sys.argv[3]))
