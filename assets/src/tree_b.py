"""Tree B: a broadleaf, about 5 m tall, with a round canopy.

The sim blocks a circle of radius 1 m at this scale; the canopy overhangs
it."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import blob, box, export, frustum, material, reset

reset()
bark = material("bark", "6a4a33")
leaf = material("leaves", "4f7a2e")
leaf_light = material("leaves_light", "6b943a")
leaf_dark = material("leaves_dark", "3c6126")

frustum("trunk", 0.38, 0.26, 0.0, 2.3, 6, bark)
box("branch", (-0.1, -0.1, 1.7), (0.9, 0.1, 1.9), bark, rot_z=0.6)
blob("canopy", (0.0, 0.0, 3.4), (1.7, 1.7, 1.45), leaf)
blob("canopy_side", (0.95, 0.5, 2.9), (0.95, 0.95, 0.8), leaf_dark)
blob("canopy_back", (-0.85, -0.6, 3.0), (1.0, 1.0, 0.85), leaf_dark)
blob("canopy_top", (-0.2, 0.3, 4.3), (1.0, 1.0, 0.8), leaf_light)

export("tree_b")
