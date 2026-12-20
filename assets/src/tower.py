"""A stone watchtower: 5 m by 5 m, about 10 m tall, with battlements.

It fills the sim's 5 × 5 blocking box exactly."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import box, export, material, reset

reset()
stone = material("stone", "8b8880")
stone_dark = material("stone_dark", "6f6c66")
stone_light = material("stone_light", "a29e93")
timber = material("timber", "4f3b2c")
dark = material("dark", "24211e")

R = 2.5  # half width
I = 0.25  # the shaft sits this far inside the footprint

box("base", (-R, -R, 0.0), (R, R, 1.2), stone_dark)
box("shaft", (-R + I, -R + I, 1.2), (R - I, R - I, 8.2), stone)
box("band", (-R + I - 0.08, -R + I - 0.08, 4.6), (R - I + 0.08, R - I + 0.08, 4.9), stone_dark)
box("parapet", (-R, -R, 8.2), (R, R, 9.1), stone_light)
# Merlons: corners and one per side.
M = 0.9
for sx in (-1, 0, 1):
    for sy in (-1, 0, 1):
        if sx == 0 and sy == 0:
            continue
        cx, cy = sx * (R - M / 2), sy * (R - M / 2)
        box("merlon", (cx - M / 2, cy - M / 2, 9.1), (cx + M / 2, cy + M / 2, 9.9), stone_light)
# Door and arrow slits.
box("door", (-0.6, -R, 0.0), (0.6, -R + 0.1, 2.2), timber)
for z in (3.2, 6.4):
    box("slit_front", (-0.15, -R + I - 0.02, z), (0.15, -R + I + 0.05, z + 1.0), dark)
    box("slit_back", (-0.15, R - I - 0.05, z), (0.15, R - I + 0.02, z + 1.0), dark)
    box("slit_left", (-R + I - 0.02, -0.15, z), (-R + I + 0.05, 0.15, z + 1.0), dark)
    box("slit_right", (R - I - 0.05, -0.15, z), (R - I + 0.02, 0.15, z + 1.0), dark)

export("tower")
