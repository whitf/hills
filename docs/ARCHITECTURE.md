# Hills — Technical Architecture

## Goals

- Native desktop only (Linux first, Windows/macOS should "just work").
- Rust, with no general-purpose game engine. A small hand-written renderer on
  `wgpu`.
- Server-authoritative multiplayer. Supports dedicated servers **and** listen
  servers (a player hosts).
- Game rules are testable headless.

## Crate layout

```
crates/
  sim/     hills-sim     Pure game rules. No rendering, networking, threads, clocks.
  proto/   hills-proto   Message types (commands, snapshots, lobby) + encoding.
  ai/      hills-ai      Computer opponent: reads the sim, returns player commands.
  server/  hills-server  lib: tick loop, command validation, snapshotting.
                         bin: headless dedicated server.
  client/  hills-client  bin `hills`: window, renderer, input, UI, interpolation.
                         Embeds hills-server for offline / host play.
assets/                  models/*.glb, built from the Blender scripts in src/
docs/                    design, architecture, roadmap, milestone plans
```

### Dependency rules

```
client ──► server ──► sim
   │          │  └──► ai ──► sim (read-only)
   └──► proto ◄┘        proto may depend on sim for plain data types (ids, enums)
   └──► sim (read-only: constants, terrain height/slope queries)
```

- `sim` depends on no other workspace crate and no I/O, windowing or GPU
  crates. Allowed: `glam`, `serde`, a seeded RNG, `pathfinding`.
- `ai` reads `&Sim` and returns `Command`s; the server applies them with the
  same validation as a client's. AI seats run in the server (the embedded
  one too), never in the client. All AIs think about the same state before
  any of their commands apply, so mirrored AI battles stay exact mirrors.
- The client **never** mutates simulation state. It uses `sim` only for
  shared constants and terrain lookups (for example, picking on the
  heightmap).
- Only `client` may depend on `wgpu`, `winit`, `egui`, or audio crates.

## Simulation

- Fixed timestep: `TICK_HZ = 20` (50 ms). The server steps `sim` exactly once
  per tick.
- `Sim::step(&mut self, commands: &[PlayerCommand])` is the only mutation
  entry point.
- Seeded RNG owned by the `Sim`. No `rand::thread_rng`, no `Instant::now()`.
  The game doesn't need cross-machine determinism (we aren't using lockstep),
  but same-seed reproducibility makes tests and bug reports much easier.
- Data layout: plain `Vec<Unit>` with generational ids. 40 units and a few
  hundred projectiles don't need an ECS.

### Coordinates and units

- Meters and seconds everywhere.
- World is **Y-up, right-handed** (matches glTF / Blender's glTF exporter).
- The simulation works on the ground plane: positions are `Vec2(x, z)`, and
  height is always `terrain.height_at(x, z)`. Units don't jump or fly.
  Projectiles carry a 3D position.
- Terrain is a regular heightmap grid (start: 1 m cells, ~256×256 m map) with
  bilinear `height_at` and `gradient_at`.
- **The world origin is the map center**: the map spans `-128..128` m on x
  and z. The map's 180° rotation is then `p → -p`, which is exact in
  floating point. Rules are written so that negating the inputs negates the
  result bit for bit (symmetric terrain lookups, order-independent
  separation sums), so a mirrored battle stays an exact mirror; a test
  checks this.

### Movement and pathing

- Grid A* over the terrain grid, with edge costs weighted by slope (consistent
  with the speed formula in DESIGN.md) and blocked cells for obstacles.
- Steering: follow path waypoints, plus simple separation between units. No
  physics engine.

## Networking

**Server-authoritative snapshots with client-side interpolation.**

```
Client ──(PlayerCommand: move/attack/stop, tagged with client seq)──► Server
Server ──(Snapshot: tick, unit states, projectiles, events)──────────► Client
```

- The server sends a snapshot every tick (20 Hz). Full snapshots are tiny at
  this scale: 40 units × ~16 B ≈ 640 B, plus projectiles. Delta compression
  is optional and deferred.
- The client renders roughly 100 ms (2 ticks) in the past, interpolating
  between the two snapshots that bracket render time.
- No client-side prediction of unit movement at first. RTS commands tolerate
  latency. Immediate feedback comes from local effects such as the move-order
  marker, selection and the command acknowledgement sound.
- The server validates commands: a player may only command their own units,
  and ids must exist.

### Transports

One `Transport` trait in `hills-server` with two implementations:

| Transport | Used for | Implementation |
|---|---|---|
| `LocalTransport` | offline play, the host's own client in listen-server mode | `std::sync::mpsc` channels; messages passed as values (no encoding) |
| `NetTransport` | remote clients (dedicated server, or the joining player in listen-server mode) | `renet` over UDP; messages encoded with `postcard` |

The client always talks to "a server" through this interface, so offline,
host and join take the same code path. Offline mode is a server with two
local seats (or one local seat and an AI seat).

### Server modes

| Mode | Where the server runs | Seats |
|---|---|---|
| Offline / sandbox | thread inside the client | local + local/AI |
| Host (listen server) | thread inside host's client | local + remote |
| Dedicated | `hills-server` binary | remote + remote |

## Client

- `winit` event loop, `wgpu` renderer, `egui` for UI and debug panels.
- Renderer, kept small on purpose:
  - Terrain: one heightmap mesh, vertex normals, slope/elevation tinting and
    contour lines in the fragment shader.
  - Meshes: `.glb` loaded with `gltf`, drawn with GPU instancing (one draw
    call per mesh type).
  - One directional light with a single shadow map.
  - Overlays: selection circles, health bars, drag box, move markers.
- Camera: perspective RTS camera with a fixed pitch, panning and zoom.
- Picking: cast a ray from the cursor against the heightmap for ground clicks,
  and against unit bounding circles for unit clicks.

## Dependencies (planned)

Versions are pinned so they work together. `egui-wgpu` decides which `wgpu`
and `winit` we can use.

| Crate | Version | Used by |
|---|---|---|
| `glam` | 0.34 | sim, client |
| `serde` | 1 | sim, proto |
| `postcard` | 1.x (stable) | proto |
| `wgpu` | 30 (what egui-wgpu 0.38 requires) | client |
| `winit` | 0.30 (what egui-winit 0.38 requires) | client |
| `egui`, `egui-wgpu`, `egui-winit` | 0.38 | client |
| `gltf` | 1.4 | client |
| `bytemuck` | 1 | client |
| `pollster` | 1 | client |
| `renet` | 2 | server, client |
| `pathfinding` | 4 | sim |
| `kira` | 0.12 | client (later) |
| `log` + `env_logger` | | all binaries |
| `anyhow` | 1 | binaries only (libraries use typed errors) |
