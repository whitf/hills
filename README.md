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
```

Status: early development (M0, project layout).
