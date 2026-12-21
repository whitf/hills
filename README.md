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
cargo run -p hills-client -- --battle    # game, your army already charging
cargo run -p hills-server -- --listen     # dedicated server on UDP port 47800
cargo run -p hills-server -- --battle    # headless 20v20, prints the result
cargo test --workspace

# Render a fixed scene to a PNG and exit (needs a GPU):
cargo run -p hills-client -- --screenshot out.png [--seed N] [--ticks N] \
    [--camera x,z,dist] [--select-all] [--paths]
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
- `F2`: live tuning window. With `--opponent none`, the debug panel can
  switch you to the red side.

Status: M3 is built. Maps have a river with fords, trees, ruins, houses
and towers, all drawn with models built from Blender scripts
([assets](assets/README.md)), with water and sun shadows. Units find
slope-aware paths around obstacles. Slope changes speed, height changes
damage, and the match ends when a side is wiped out. Offline only, against
an embedded server, against the AI by default (`--opponent none` for the
sandbox, where red only shoots what comes into range and the debug panel
can switch you to it). The debug panel can change the opponent at restart
and draw your selected units' paths. Watch AI against AI headless with
`cargo run -p hills-server -- --battle --ai a,b`.

![A fight at a ford](docs/screenshots/m3c-ford-fight.png)

![A whole map](docs/screenshots/m3c-overview.png)
