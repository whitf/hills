"""A ruined stone wall piece: 4 m long (X), 0.7 m thick (Y), up to 2.6 m
tall, crumbling toward one end.

The game stretches it to each wall segment's real length and thickness, so
it stays inside the 4 × 0.7 footprint exactly."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import box, export, material, reset

reset()
stones = [material("stone_a", "8d8a82"), material("stone_b", "7b7870"), material("stone_c", "9b978c")]
moss = material("moss", "5f7045")

T = 0.35  # half thickness
# Courses of blocks: (x0, x1, height). Heights step down along +X.
columns = [
    (-2.0, -1.35, 2.6),
    (-1.35, -0.6, 2.3),
    (-0.6, 0.1, 2.45),
    (0.1, 0.75, 1.7),
    (0.75, 1.4, 1.15),
    (1.4, 2.0, 0.6),
]
for i, (x0, x1, h) in enumerate(columns):
    # Two or three stacked blocks per column, alternating stone colors.
    z = 0.0
    k = 0
    while z < h - 1e-6:
        top = min(h, z + 0.85)
        box(f"block_{i}_{k}", (x0, -T, z), (x1, T, top), stones[(i + k) % 3])
        z = top
        k += 1
# Moss on the low end and a cap stone on the high end.
box("moss", (1.4, -T, 0.6), (2.0, T, 0.68), moss)
box("moss_mid", (0.75, -T, 1.15), (1.4, T, 1.22), moss)

export("ruin_wall")
