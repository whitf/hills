"""A house: 8 m (X) by 6 m (Y), plaster walls and a gable roof, about
5.4 m to the ridge.

It fills the sim's 8 × 6 blocking box exactly: no overhang, so what you see
is what blocks units and shots."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import box, export, gable, material, reset

reset()
plaster = material("plaster", "d8cdb4")
timber = material("timber", "5a4332")
roof = material("roof", "9c4a35")
stone = material("stone", "86837b")
dark = material("dark", "2b2622")

W, D, H = 4.0, 3.0, 3.0  # half width, half depth, wall height
I = 0.12  # walls sit this far inside the footprint; trim reaches the edge

box("base", (-W, -D, 0.0), (W, D, 0.35), stone)
box("walls", (-W + I, -D + I, 0.35), (W - I, D - I, H), plaster)
# Corner posts and a top beam, flush with the footprint.
for sx in (-1, 1):
    for sy in (-1, 1):
        box("post", (sx * W - (I if sx > 0 else 0) , sy * D - (I if sy > 0 else 0), 0.35),
            (sx * W + (I if sx < 0 else 0), sy * D + (I if sy < 0 else 0), H), timber)
box("beam", (-W, -D, H - 0.2), (W, D, H), timber)
gable("roof", (-W, -D, H), (W, D, H), H + 2.4, roof)
box("chimney", (1.8, 0.9, H), (2.5, 1.6, H + 2.9), stone)
# Door and windows, set into the long front wall (-Y) and the ends.
box("door", (-0.55, -D, 0.35), (0.55, -D + I, 2.3), timber)
for x in (-2.6, 2.6):
    box("window", (x - 0.5, -D + 0.04, 1.4), (x + 0.5, -D + I + 0.01, 2.3), dark)
    box("window_back", (x - 0.5, D - I - 0.01, 1.4), (x + 0.5, D - 0.04, 2.3), dark)

export("house")
