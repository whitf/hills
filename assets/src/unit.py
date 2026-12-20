"""The ranged unit: a chunky archer, about 2 m tall, facing +X.

Sized to the sim's unit radius (0.6 m). The tunic, cap and quiver band are
team-colored so sides read from the RTS camera."""

import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import box, export, frustum, material, reset, team

reset()
skin = material("skin", "d9a77a")
cloth = material("cloth", "4a3b2a")
wood = material("wood", "7a5230")
string = material("string", "d8d2c0")

# Legs and boots.
for side in (-1, 1):
    box("leg", (-0.14, side * 0.22 - 0.11, 0.0), (0.14, side * 0.22 + 0.11, 0.75), cloth)
    box("boot", (-0.14, side * 0.22 - 0.13, 0.0), (0.24, side * 0.22 + 0.13, 0.2), wood)
# Tunic: wide at the shoulders so the team color shows from above.
frustum("tunic", 0.42, 0.5, 0.65, 1.45, 6, team(), turn=math.pi / 6)
box("belt", (-0.4, -0.4, 0.72), (0.4, 0.4, 0.84), wood)
# Head and cap.
box("head", (-0.17, -0.17, 1.45), (0.17, 0.17, 1.8), skin)
frustum("cap", 0.26, 0.05, 1.76, 2.05, 6, team())
# Arms: the left holds the bow out front, the right draws.
box("arm_l", (0.05, 0.36, 1.12), (0.62, 0.52, 1.3), skin)
box("arm_r", (-0.2, -0.52, 1.12), (0.2, -0.36, 1.3), skin)
# The bow: an upright stave ahead of the body, bent forward at the tips.
box("bow_mid", (0.6, 0.38, 0.95), (0.68, 0.5, 1.5), wood)
box("bow_top", (0.5, 0.38, 1.45), (0.6, 0.5, 1.9), wood)
box("bow_bottom", (0.5, 0.38, 0.55), (0.6, 0.5, 1.0), wood)
box("bowstring", (0.47, 0.42, 0.58), (0.5, 0.46, 1.87), string)
# An arrow on the string, pointing forward.
frustum("arrow", 0.025, 0.025, 0.2, 1.0, 4, string, center=(0.44, 1.22), axis="X")
frustum("arrowhead", 0.06, 0.0, 1.0, 1.18, 4, wood, center=(0.44, 1.22), axis="X")
# Quiver on the back.
box("quiver", (-0.42, -0.14, 0.95), (-0.26, 0.14, 1.6), wood)
box("quiver_band", (-0.44, -0.16, 1.4), (-0.24, 0.16, 1.5), team())

export("unit")
