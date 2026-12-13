# M1 — Scaffolding

**Branch:** `m1-scaffolding` · **Status:** planned, not started

## Goal

Get a playable skeleton working end to end: run `cargo run -p hills-client`,
see rolling-hill terrain from an RTS camera, select placeholder units with
the mouse, right-click to move them, and watch them move. Movement is
simulated by an **embedded server thread** and reaches the client as
**snapshots** that it interpolates.

M1 has no combat and no slope-speed rules yet (those are M2). But all four
crates are connected the way the final game will use them, so later
milestones only add features and never re-plumb.

## Done when

1. `cargo run -p hills-client` opens a window. The terrain is a smooth,
   lit, generated rolling-hills heightmap with elevation tinting and contour
   lines.
2. RTS camera: WASD/arrow and screen-edge pan, scroll zoom, camera clamped to
   map bounds, follows terrain height.
3. 20 blue and 20 red placeholder units (instanced low-poly cones or
   capsules) standing on the terrain at their spawn areas.
4. Left-click or drag-box selects your own (blue) units, with selection
   rings drawn on the terrain. Right-click on the ground orders a group move.
   Units walk there in a straight line with simple separation and stay on
   the terrain surface.
5. Units move because the embedded server stepped `hills-sim` at 20 Hz and
   sent snapshots over `LocalTransport`. The client interpolates and the
   motion looks smooth at 60+ FPS.
6. egui debug panel: FPS, sim tick, snapshot buffer depth, the height and
   slope under the cursor, and a toggle for contour lines.
7. `cargo run -p hills-server` starts, runs a tick loop headless and logs.
   It doesn't need network clients yet.
8. CI passes (fmt, clippy `-D warnings`, tests). `hills-sim` has unit tests
   for terrain sampling and movement.

## Out of scope for M1

Combat, projectiles, slope speed and elevation bonuses (M2). Obstacles,
pathfinding and real models (M3). UDP networking (M4). Menus, audio and
control groups (M5).

## Dependencies to add

Add these to root `[workspace.dependencies]` and reference them per crate:

| Crate | Version | In |
|---|---|---|
| `glam` (feature `serde`) | 0.34 | sim, proto, client |
| `serde` (feature `derive`) | 1 | sim, proto |
| `noise` | 0.9 | sim (terrain generation) |
| `rand` + `rand_chacha` | current stable | sim (seeded RNG) |
| `log` | 0.4 | all |
| `env_logger` | 0.11 | server bin, client |
| `anyhow` | 1 | server bin, client |
| `wgpu` | **30** | client |
| `winit` | **0.30** | client |
| `egui` / `egui-wgpu` / `egui-winit` | 0.38 | client |
| `bytemuck` (feature `derive`) | 1 | client |
| `pollster` | 1 | client |

`wgpu` and `winit` versions must match what `egui-wgpu` / `egui-winit` 0.38
resolve to. Check with `cargo tree -i wgpu` after adding. Leave out `gltf`,
`renet`, `postcard` and `pathfinding` until the milestone that needs them.

## Tasks

Work through the phases in order. Each phase ends compiling, tested and
committed.

### Phase 1 — `hills-sim` core types and terrain

- [ ] `ids.rs`: `UnitId` (generational index), `PlayerId(u8)`, `Team` enum.
- [ ] `terrain.rs`: `Terrain { size_cells, cell_size, heights: Vec<f32> }`.
  - `height_at(Vec2) -> f32` (bilinear), `gradient_at(Vec2) -> Vec2`,
    `normal_at(Vec2) -> Vec3`, `contains(Vec2)`, `bounds()`.
  - `Terrain::generate_rolling_hills(seed, params)`: fBm Perlin from the
    `noise` crate, with a gentle overall shape (for example a low central
    ridge and flatter spawn areas). Target height range is roughly 0–20 m
    over a 256 m map.
  - Tests: bilinear sampling at grid points and midpoints, gradient sign on
    a known slope, determinism for the same seed.
- [ ] `stats.rs`: `UnitStats` with DESIGN.md start values (only `move_speed`
  and `radius` are used in M1).
- [ ] `unit.rs`: `Unit { id, owner, pos: Vec2, facing: f32, order: Order }`,
  where `Order::{Idle, MoveTo(Vec2)}`.
- [ ] `sim.rs`: `Sim { tick, terrain, units, rng, stats }`.
  - `Sim::new_deathmatch(seed)` spawns 20 units per team in two spawn
    blobs on opposite sides.
  - `Sim::apply(PlayerId, &Command)` validates ownership and sets orders.
    `Command::{Move { units, target }, Stop { units }}`.
  - `Sim::step()` advances by `TICK_DT`. Units move toward their targets at
    flat `move_speed`, a simple separation push stops them stacking, and
    they arrive within a small radius. Positions are clamped to terrain
    bounds.
  - Group move: keep each unit's offset from the group centroid, compressed
    if it's large, so the group doesn't collapse to a single point.
  - Tests: unit reaches its target in the expected number of ticks, a
    player can't command enemy units, and units don't overlap after
    settling.

### Phase 2 — `hills-proto` messages

- [ ] `ClientMsg::{Hello { protocol_version, name }, Command(Command)}`.
  `Command` is re-exported from sim, or mirrored if we want proto to be
  independent. Decide when implementing; re-exporting is fine for now.
- [ ] `ServerMsg::{Welcome { player, team, terrain_seed, terrain_params },
  Snapshot(Snapshot)}`.
  - Clients regenerate the terrain from seed and params instead of
    receiving the heightmap. That works because generation is
    deterministic on one build. Revisit for M4 (send a hash to verify).
- [ ] `Snapshot { tick, units: Vec<UnitSnapshot> }` with
  `UnitSnapshot { id, owner, pos: Vec2, facing }`.
- [ ] All types `Serialize + Deserialize + Clone + Debug`, but no encoding
  yet.

### Phase 3 — `hills-server` loop and local transport

- [ ] `transport.rs`: the server talks to "seats" through a small trait
  (`poll_incoming() -> Vec<(PlayerId, ClientMsg)>`,
  `send(PlayerId, ServerMsg)`). Implement `LocalTransport` with
  `std::sync::mpsc` and a matching client-side `LocalConnection` handle.
- [ ] `server.rs`: `Server::new(config, transport)` and `Server::run()`, a
  fixed-rate loop (sleep until the next 50 ms deadline, catch up without
  spiral, warn if behind). Each tick: drain messages, apply commands, step
  the sim, broadcast the snapshot.
- [ ] `spawn_embedded(config) -> (JoinHandle, LocalConnection)` for the
  client. A shutdown flag or channel lets the client exit cleanly.
- [ ] Headless binary: parse `--seed` and `--ticks N` (to exit after N ticks,
  useful for CI smoke testing), run with no seats, and log the tick rate.
- [ ] Test: drive a `Server` manually for N ticks through `LocalTransport`
  and check that the snapshots reflect a move command.

### Phase 4 — Client window and renderer foundation

- [ ] `app.rs`: winit 0.30 `ApplicationHandler`. Creates the window and the
  `Gpu` (instance, surface, device, queue, surface config) and handles
  resize and redraw. Uses `pollster` for async init.
- [ ] `render/mod.rs`: frame orchestration (depth buffer, clear, passes in
  order: terrain → units → overlays → egui).
- [ ] `camera.rs`: RTS camera state (focus point on ground, distance, fixed
  pitch ~55°, yaw fixed for now). Produces view/proj matrices with
  reverse-Z or a standard depth buffer (pick one and note it). Handles
  input for pan and zoom and clamps to the map.
- [ ] `render/terrain.rs` + `shaders/terrain.wgsl`: build the vertex/index
  buffer from `hills_sim::Terrain` (position and normal per grid vertex).
  Lambert directional light plus ambient, elevation-based color ramp, and
  contour lines every 2 m using `fwidth` for anti-aliasing. Uniform toggle
  for contours.
- [ ] Check that the window shows lit terrain and the camera controls
  work, at 60+ FPS in a debug build.

### Phase 5 — Units, interpolation, selection and orders

- [ ] `net.rs` (client side): `SnapshotBuffer` keeps the last ~8 snapshots.
  `sample(render_time) -> interpolated unit states`. Render time is the
  latest tick time minus 100 ms. Tests for interpolation and the edge cases
  where the buffer is empty or underruns.
- [ ] `render/units.rs` + `shaders/unit.wgsl`: procedural low-poly mesh (a
  cone or capsule pointing in the facing direction). One instanced draw,
  with per-instance model matrix and team color. Units sit at
  `terrain.height_at(pos)`.
- [ ] `picking.rs`: turn the cursor into a ray, then march along it and
  bisect against the heightmap to get the ground point. Pick units with a
  screen-space or ground-distance test against the unit radius.
- [ ] `input.rs` / `selection.rs`: click select, drag-box select (project
  unit positions to screen), shift-add. Only own-team units can be
  selected. Right-click sends `Command::Move` over `LocalConnection`.
- [ ] `render/overlay.rs`: selection rings (terrain-conforming decal or a
  ring mesh offset slightly above the ground), the drag box (egui painter is
  fine), and a move marker that fades.
- [ ] Offline seats: the embedded server gets two local seats. The client
  controls seat 0. Seat 1 sits idle (or gets a debug toggle so you can
  control red too, which is handy for M2 testing).

### Phase 6 — Debug UI and polish

- [ ] egui integration (`egui-winit` for input, `egui-wgpu` for rendering).
  egui must swallow clicks over its panels.
- [ ] Debug panel: FPS/frame time, sim tick, snapshot buffer depth and
  interpolation delay, cursor world position with height and slope
  (degrees), and toggles for contours and wireframe (if cheap).
- [ ] `env_logger` set up in both binaries. Clean shutdown that joins the
  server thread.
- [ ] Update README status and tick off this plan. Confirm CI is green.

## Proposed file layout after M1

```
crates/sim/src/    lib.rs ids.rs terrain.rs stats.rs unit.rs sim.rs command.rs
crates/proto/src/  lib.rs (ClientMsg, ServerMsg, Snapshot)
crates/server/src/ lib.rs main.rs server.rs transport.rs
crates/client/src/ main.rs app.rs gpu.rs camera.rs input.rs selection.rs
                   picking.rs net.rs debug_ui.rs
                   render/{mod.rs, terrain.rs, units.rs, overlay.rs}
                   shaders/{terrain.wgsl, unit.wgsl, overlay.wgsl}
```

## Risks and notes

- **wgpu/winit/egui version lockstep.** This is the most likely source of
  friction. Pin exact minor versions and don't upgrade wgpu on its own.
- **winit 0.30's `ApplicationHandler` model.** The window has to be created
  in `resumed`, so GPU init happens there too.
- **System libraries on Fedora.** Wayland/X11 and Vulkan are loaded at
  runtime. If the window or adapter fails, check
  `dnf install vulkan-loader mesa-vulkan-drivers`.
- **Terrain generation determinism.** Client and server must generate
  identical terrain from the same seed. That holds on one binary build. M4
  will add a hash check, or send the heightmap instead (256×256 f32 is
  256 KB, fine to send once).
- **Fixed camera yaw.** Keeping yaw fixed in M1 makes picking and the
  drag-box simpler. Rotation stays an open design question (DESIGN.md).
