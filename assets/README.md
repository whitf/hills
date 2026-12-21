# Assets

`models/*.glb` are the game's models. They are built from the Blender
Python scripts in `src/`, one script per model, and both are committed:
building the game never needs Blender.

`sounds/*.wav` are the game's sounds: short placeholders synthesized by
`src/sounds.py` (plain Python with numpy, no Blender), also committed.
`assets/build.sh sounds` rebuilds them; `cargo test -p hills-client
committed_sounds` checks that they load. The game maps them to events in
`crates/client/src/audio.rs`. A missing sound is logged and stays silent.

## Rebuilding

```sh
assets/build.sh              # all models
assets/build.sh unit tower   # just these
```

This needs Blender (5.x) either as `blender` on `PATH` or as the Flatpak
`org.blender.Blender`. The script passes absolute paths, which the Flatpak
needs. Then run `cargo test -p hills-client committed_models` to check the
results against the sizes the sim uses.

## Conventions

- Meters. In Blender: +Z up, the model's front along +X, standing on
  `z = 0`, centered on the origin. The exporter converts to glTF's +Y up.
- Flat-shaded, one plain color per material, no textures. `src/common.py`
  has the helpers (`box`, `frustum`, `blob`, `gable`, `material`).
- Faces with the material named `team` are drawn in the owner's team color.
- A feature's model is built to a fixed footprint, and the game scales it to
  each feature's real size, so what you see is what blocks units and shots:

| Model | Footprint (x by z) | Notes |
|---|---|---|
| `unit` | about 1.2 m across | Not scaled. Sim radius 0.6 m. |
| `tree_a`, `tree_b` | trunk circle of radius 1 m | Scaled by the tree's radius; the canopy overhangs. |
| `ruin_wall` | 4 by 0.7 m | Stretched to each wall segment. |
| `house` | 8 by 6 m | The sim's default house size. |
| `tower` | 5 by 5 m | The sim's default tower size. |

  The footprints live in `MeshKind::footprint` in
  `crates/client/src/render/mesh.rs`; change both together.

A missing or broken `.glb` doesn't stop the game: it logs a warning and
draws a placeholder shape. The game looks for `assets/` in `$HILLS_ASSETS`,
then the working directory, then the workspace it was built from.
