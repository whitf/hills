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
cargo run -p hills-client   # game
cargo run -p hills-server   # dedicated server
cargo test --workspace

# Render a fixed scene to a PNG and exit (needs a GPU):
cargo run -p hills-client -- --screenshot out.png [--seed N] [--ticks N] \
    [--camera x,z,dist] [--select-all]
```

On Fedora the client needs Vulkan: `sudo dnf install vulkan-loader
mesa-vulkan-drivers`.

Controls: WASD/arrows or screen edges to pan, scroll to zoom, left-click or
drag to select, shift to add, right-click to move, Esc to deselect.

Status: M1 scaffolding. Terrain, camera, selection and movement work
offline against an embedded server. No combat yet.

![Overview](docs/screenshots/m1b-overview.png)
