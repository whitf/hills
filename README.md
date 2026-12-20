# hills

A 1v1 multiplayer micro-RTS: two players, 20 identical ranged units each,
fighting over rolling hills. Climbing is slow, but high ground hits harder.
It's inspired by cavalry archer fights in Age of Empires II.

Written in Rust on `wgpu` without a game engine. Multiplayer is
server-authoritative.

- [Game design](docs/DESIGN.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Roadmap](docs/ROADMAP.md)

## Build

```sh
cargo run -p hills-client                # game
cargo run -p hills-client -- --battle    # game, both armies already charging
cargo run -p hills-server                # dedicated server
cargo run -p hills-server -- --battle    # headless 20v20, prints the result
cargo test --workspace

# Render a fixed scene to a PNG and exit (needs a GPU):
cargo run -p hills-client -- --screenshot out.png [--seed N] [--ticks N] \
    [--camera x,z,dist] [--select-all]
```

On Fedora the client needs Vulkan: `sudo dnf install vulkan-loader
mesa-vulkan-drivers`.

Controls:

- Arrow keys or screen edges to pan, scroll to zoom.
- Left-click or drag to select, shift to add, Esc to deselect.
- Right-click the ground to move, or an enemy to attack.
- `A` then left-click: attack-move. `S`: stop. `H`: hold position.
- Hover over an enemy with units selected to see your damage bonus or
  penalty from height.
- `F2`: live tuning window. The debug panel can switch you to the red side.

Status: M3 in progress. Maps now have a river with fords, trees, ruins and
buildings, and units find slope-aware paths around them; the game doesn't
draw the features or water yet (M3c). Slope changes speed, height changes
damage, and the match ends when a side is wiped out. Offline only, against
an embedded server; red fights back but doesn't move. The AI opponent is
built and plays in the headless server (`cargo run -p hills-server --
--battle --ai a,b`); the game gets it in M3c.

![A fight](docs/screenshots/m2b-fight.png)
