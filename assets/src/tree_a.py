"""Tree A: a conifer, about 6.5 m tall.

The sim blocks a circle of radius 1 m at this scale (the game scales the
model by the tree's real radius); the canopy overhangs it."""

import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import export, frustum, material, reset

reset()
bark = material("bark", "5b4130")
dark = material("needles_dark", "23492c")
mid = material("needles", "2f5e35")
light = material("needles_light", "3d7340")

frustum("trunk", 0.32, 0.22, 0.0, 1.6, 6, bark)
frustum("skirt", 1.6, 0.55, 1.2, 3.2, 8, dark)
frustum("middle", 1.25, 0.35, 2.7, 4.7, 8, mid, turn=math.pi / 8)
frustum("top", 0.85, 0.0, 4.2, 6.5, 8, light)

export("tree_a")
