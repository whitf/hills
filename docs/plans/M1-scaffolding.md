# M1 — Scaffolding

**Branch:** `m1-scaffolding` (planning) · **Status:** M1a and M1b merged; three manual checks still open

M1 ships as two pull requests:

| Part | Branch | Phases | Nature |
|---|---|---|---|
| **M1a** | `m1a-headless` | 1–3 | `sim`, `proto`, `server`. Fully headless and unit-tested. |
| **M1b** | `m1b-client` | 4–7 | `client`: window, renderer, input, UI. Branches from `master` after M1a merges. (In practice, branched from `m1a-headless` early; rebased onto `master` after M1a merged.) |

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

### M1a (headless)

1. `hills-sim` generates deterministic rolling-hills terrain, spawns 20v20
   units, and moves units on `Move` orders with group offsets and
   separation. All of this is covered by unit tests.
2. `hills-server` runs a fixed 20 Hz loop. An integration test drives it
   through `LocalTransport`: send a move command and check that the
   snapshots show the units arriving.
3. `cargo run -p hills-server -- --ticks 100` runs headless, logs the
   achieved tick rate and exits 0.
4. CI is green (fmt, clippy `-D warnings`, tests).

### M1b (client)

1. `cargo run -p hills-client` opens a window. The terrain is a smooth,
   lit, generated rolling-hills heightmap with elevation tinting and contour
   lines, rendered with 4× MSAA.
2. RTS camera: WASD/arrow and screen-edge pan, scroll zoom, camera clamped to
   map bounds. The camera's focus height follows the terrain *smoothly*
   (low-pass filtered) so it doesn't bob when panning over hills.
3. 20 blue and 20 red placeholder units (instanced low-poly cones) standing
   on the terrain at their spawn areas, each facing its direction of
   movement.
4. Left-click or drag-box selects your own (blue) units, with selection
   rings drawn on the terrain. Right-click on the ground orders a group move.
   Units walk there and stay on the terrain surface. Picking and drag-box
   work correctly at fractional display scaling (for example 125% or 150%
   on Wayland).
5. Units move because the embedded server stepped `hills-sim` at 20 Hz and
   sent snapshots over `LocalTransport`. The client interpolates using the
   clock model below, and the motion looks smooth.
6. egui debug panel: FPS, sim tick, snapshot buffer depth, interpolation
   delay, the height and slope under the cursor, and a toggle for contour
   lines.
7. `hills --screenshot out.png` renders a fixed scene to a PNG and exits
   (see Phase 4). Reference screenshots of the finished M1b scene are
   committed under `docs/screenshots/`.
8. Performance: **≥ 60 FPS in a debug build at 1920×1080** with all 40 units
   on screen, on the dev machine. Show it in the debug panel.
9. No GPU adapter found → clear error message suggesting
   `dnf install vulkan-loader mesa-vulkan-drivers`, and exit, no panic.
10. CI is green.

## Out of scope for M1

Combat, projectiles, slope speed and elevation bonuses (M2). Obstacles,
pathfinding and real models (M3). UDP networking (M4). Menus, audio and
control groups (M5). Camera rotation.

## Decisions (settled)

- **`Command` lives in `hills-sim`; `hills-proto` re-exports it.** No
  mirrored types until we have a reason to version the protocol separately.
- **The interpolation clock model** is specified in Phase 5 and must be
  implemented as written, even though `LocalTransport` has near-zero
  latency. M4 reuses it unchanged.
- **Depth buffer:** standard (not reverse-Z) `Depth32Float`. The map is
  small and depth precision isn't a concern.
- **Pixels:** all input, picking and drag-box math uses **physical pixels**.
  Convert winit logical positions once at the input boundary.
- **Camera yaw fixed** in M1. Pitch ~55°.
- **Terrain has 180° rotational symmetry** about the map center:
  `height_at(p) == height_at(2·center − p)`. Spawns are placed symmetrically
  too, so neither side starts with a height advantage. Rotational, not
  mirror, so the two flanks differ.

## Dependencies to add

Add these to root `[workspace.dependencies]` and reference them per crate:

| Crate | Version | In | Part |
|---|---|---|---|
| `glam` (feature `serde`) | 0.34 | sim, proto, client | M1a |
| `serde` (feature `derive`) | 1 | sim, proto | M1a |
| `noise` | 0.9 | sim (terrain generation) | M1a |
| `rand` + `rand_chacha` | current stable | sim (seeded RNG) | M1a |
| `log` | 0.4 | all | M1a |
| `env_logger` | 0.11 | server bin, client | M1a |
| `anyhow` | 1 | server bin, client | M1a |
| `wgpu` | **30** | client | M1b |
| `winit` | **0.30** | client | M1b |
| `egui` / `egui-wgpu` / `egui-winit` | 0.38 | client | M1b |
| `bytemuck` (feature `derive`) | 1 | client | M1b |
| `pollster` | 1 | client | M1b |
| `image` (feature `png` only) | current stable | client (screenshots) | M1b |

`wgpu` and `winit` versions must match what `egui-wgpu` / `egui-winit` 0.38
resolve to. Check with `cargo tree -i wgpu` after adding. *Checked: egui
0.38.1 resolves to wgpu 30.0.2 and winit 0.30.13. egui 0.38 needs Rust
1.95, so the workspace MSRV is now 1.95. egui needs its `default_fonts`
feature, or no text renders.* Leave out `gltf`,
`renet`, `postcard` and `pathfinding` until the milestone that needs them.

---

## M1a tasks (branch `m1a-headless`)

Each phase ends compiling, tested and committed.

### Phase 1 — `hills-sim` core types and terrain

- [x] `ids.rs`: `UnitId` (generational index), `PlayerId(u8)`, `Team` enum.
- [x] `terrain.rs`: `Terrain { size_cells, cell_size, heights: Vec<f32> }`.
  - `height_at(Vec2) -> f32` (bilinear), `gradient_at(Vec2) -> Vec2`,
    `normal_at(Vec2) -> Vec3`, `contains(Vec2)`, `bounds()`.
  - `TerrainParams` (serializable) and
    `Terrain::generate_rolling_hills(seed, &TerrainParams)`: fBm Perlin
    from the `noise` crate, with a gentle overall shape (for example a low
    central ridge and flatter spawn areas). Target height range is roughly
    0–20 m over a 256 m map. The result must have 180° rotational symmetry
    (for example, sample noise at `p` and at `2·center − p` and average them).
  - `Terrain::content_hash() -> u64` (FNV or similar over the height bits),
    used later to check that client and server generated the same terrain.
  - Tests: bilinear sampling at grid points and midpoints, gradient sign on
    a known slope, same seed → same hash, different seed → different hash,
    and rotational symmetry of heights (grid and off-grid points).
- [x] `stats.rs`: `UnitStats` with DESIGN.md start values (only `move_speed`
  and `radius` are used in M1). All tuning sits under one `SimConfig`
  (`unit`, `movement`, `spawn`, `terrain`), which `Sim` holds as `config`.
- [x] `command.rs`: `Command::{Move { units: Vec<UnitId>, target: Vec2 },
  Stop { units: Vec<UnitId> }}`. Serializable.
- [x] `unit.rs`: `Unit { id, owner, pos: Vec2, facing: f32, order: Order }`,
  where `Order::{Idle, MoveTo(Vec2)}`. `facing` is the heading of the last
  non-zero velocity, so idle units keep their last facing.
- [x] `sim.rs`: `Sim { tick, terrain, units, rng, stats }`.
  - `Sim::new_deathmatch(seed)` spawns 20 units per team in two spawn
    blobs on opposite sides, facing the enemy. Team B's spawn positions are
    team A's rotated 180° about the map center (tested).
  - `Sim::apply(PlayerId, &Command)` validates ownership (silently drops
    unowned or unknown ids and logs at debug level) and sets orders.
  - `Sim::step()` advances by `TICK_DT`. Units move toward their targets at
    flat `move_speed`, a simple separation push stops them stacking, and
    they arrive within a small radius. Positions are clamped to terrain
    bounds after the separation push.
  - Group move: keep each unit's offset from the group centroid, compressed
    if it's large, so the group doesn't collapse to a single point.
  - Tests: unit reaches its target in the expected number of ticks (±1), a
    player can't command enemy units, units don't overlap after settling,
    units never leave map bounds, and the same seed plus the same commands
    give identical state.

### Phase 2 — `hills-proto` messages

- [x] `pub use hills_sim::Command;`
- [x] `ClientMsg::{Hello { protocol_version, name }, Command(Command)}`.
- [x] `ServerMsg::{Welcome { player, team, terrain_seed, terrain_params,
  terrain_hash }, Snapshot(Snapshot)}`. The client regenerates the terrain
  and asserts the hash matches. In M1 a mismatch is a hard error; M4
  decides whether to fall back to sending the heightmap.
- [x] `Snapshot { tick: u32, units: Vec<UnitSnapshot> }` with
  `UnitSnapshot { id, owner, pos: Vec2, facing }`.
- [x] All types `Serialize + Deserialize + Clone + Debug`, but no encoding
  yet.

### Phase 3 — `hills-server` loop and local transport

- [x] `transport.rs`: the server talks to "seats" through a small trait
  (`poll_incoming() -> Vec<(PlayerId, ClientMsg)>`,
  `send(PlayerId, ServerMsg)`). Implement `LocalTransport` with
  `std::sync::mpsc` and a matching client-side `LocalConnection` handle
  (`send(ClientMsg)`, `try_recv() -> Option<ServerMsg>`).
- [x] `server.rs`: `Server::new(config, transport)`. `Server::tick()` does
  one tick's work: drain messages, apply commands, step the sim, broadcast
  the snapshot. `Server::run(shutdown)` wraps it in a fixed-rate loop:
  sleep until the next 50 ms deadline, catch up at most N ticks if behind
  then reset the deadline (no spiral), and warn when behind. Keeping
  `tick()` separate makes the server testable without sleeping.
- [x] `spawn_embedded(config) -> EmbeddedServer { handle, connections }`
  for the client. Dropping it or calling `shutdown()` signals the loop and
  joins the thread.
- [x] Headless binary: `--seed <u64>` and `--ticks <N>` (exit after N ticks,
  used in CI). Runs with no seats and logs the achieved tick rate (every
  10 s when running without `--ticks`).
- [x] Integration test: drive `Server::tick()` manually through
  `LocalTransport`, send `Hello` + `Move`, and assert that `Welcome` arrives
  and that later snapshots show the units at the target.
- [x] CI: add the `cargo run -p hills-server -- --ticks 20` smoke step.

**M1a ends here.** Open a pull request, get it merged, then branch
`m1b-client` from `master`. *Merged into `master` directly (no PR); CI
green on the merge commit.*

---

## M1b tasks (branch `m1b-client`)

### Phase 4 — Window, renderer foundation, and screenshot capture

- [x] `app.rs`: winit 0.30 `ApplicationHandler`. Create the window and the
  GPU in `resumed` (required by winit 0.30), and handle resize, scale-factor
  change and redraw. `ControlFlow::Poll` with `PresentMode::AutoVsync`.
- [x] `gpu.rs`: instance, surface, adapter, device, queue, surface config.
  If no adapter is found, return an error with the `dnf install
  vulkan-loader mesa-vulkan-drivers` hint, and have `main` print it and
  exit non-zero.
- [x] `render/mod.rs`: frame orchestration with a **4× MSAA** color target
  (resolved to the surface) and a `Depth32Float` depth target, both sample
  count 4. Passes in order: terrain → units → overlays → egui. egui must
  render into the same MSAA pass setup, or into a post-resolve pass. Pick
  one and note it in code. *Done: egui draws in its own single-sample pass
  after the resolve (see `render/mod.rs`). The scene writes an sRGB view of
  the surface; egui writes the non-sRGB view, which it prefers.*
- [x] `camera.rs`: RTS camera (ground focus point, distance, fixed pitch
  ~55°, fixed yaw). Focus height = low-pass-filtered `terrain.height_at`
  under the focus point. Pan (keys and screen edge, speed scaled by zoom),
  zoom (clamped min/max distance), clamp the focus to the map. Unit test the
  view-projection round-trip (world → NDC → world).
- [x] `render/terrain.rs` + `shaders/terrain.wgsl`: build the vertex/index
  buffer from `hills_sim::Terrain` (position and normal per grid vertex).
  Lambert directional light plus ambient, elevation-based color ramp, and
  contour lines every 2 m using `fwidth` for anti-aliasing. Uniform toggle
  for contours.
- [x] **Screenshot mode** (`screenshot.rs`): `hills --screenshot <path>
  [--seed N] [--ticks N]` (`--ticks` rather than `--frames`: it counts sim
  ticks, and there is only ever one rendered frame). Don't create a visible window. Render offscreen
  into a texture of a fixed size (1280×720), using the same render path as
  normal frames, with a fixed camera pose. Let the embedded server run a
  fixed number of ticks (default: enough to reach a deterministic scene),
  copy the texture to a buffer, write a PNG and exit 0.
  - This is how Claude checks rendering work. Every visual change in M1b
    should be checked with a screenshot before it's called done.
  - Optional flags for later: `--camera x,z,dist` and `--select-all` to
    show overlays. *Both implemented.*
  - Screenshots need a GPU, so they don't run in CI (GitHub runners have
    none). Lavapipe/llvmpipe software rendering could enable them later.

### Phase 5 — Snapshot interpolation (the clock model)

- [x] `net.rs`: `SnapshotBuffer`, a ring of the last ~16 snapshots, each
  tagged with its local arrival `Instant`.
- [x] **Clock model.** Each snapshot's server time is `tick × TICK_DT`. For
  each arrival, compute `offset_sample = arrival_local − server_time`, and
  smooth it with an exponential moving average (α ≈ 0.1). Snap
  immediately on the first snapshot, or if the error exceeds 250 ms.
  - `render_server_time = (now_local − offset) − INTERP_DELAY`, where
    `INTERP_DELAY = 2 × TICK_DT` (100 ms).
  - Find the two snapshots that bracket `render_server_time`, and lerp
    position and slerp facing (shortest arc). Units present in only one of
    the pair aren't interpolated (no spawns or deaths in M1 anyway).
  - **Underrun** (render time is newer than the latest snapshot): hold the
    latest state, don't guess ahead. Count underruns for the debug panel.
  - **Overrun** (render time is older than the oldest snapshot): use the
    oldest.
- [x] Tests, driven by fake `Instant`s and no sleeping: a steady stream
  interpolates linearly, jittered arrivals still produce monotonic render
  time, underrun holds the last state, a big clock jump snaps the offset,
  and facing interpolation wraps correctly across ±π.

### Phase 6 — Units, picking, selection and orders

- [x] `render/units.rs` + `shaders/unit.wgsl`: procedural low-poly cone
  pointing along `facing`. One instanced draw with per-instance model
  matrix and team color. Units sit at `terrain.height_at(pos)`.
- [x] `input.rs`: convert winit logical positions to **physical pixels**
  once, here. Everything downstream uses physical pixels.
- [x] `picking.rs`: turn the cursor into a ray, then march along it and
  bisect against the heightmap to get the ground point. Pick units with a
  screen-space distance test against the unit's projected radius. Unit
  tests for both pickers with a synthetic camera and terrain.
- [x] `selection.rs`: click select, drag-box select (project unit positions
  to screen), shift-add. Only own-team units can be selected. Right-click
  sends `Command::Move` over `LocalConnection`.
- [x] `render/overlay.rs`: selection rings (a ring mesh offset slightly
  above the ground, or a terrain-conforming decal), the drag box (egui
  painter is fine), and a move marker that fades.
- [x] Offline seats: the embedded server gets two local seats. The client
  controls seat 0. A debug toggle hands control to seat 1, which is handy
  for M2 testing.
- [x] Screenshot check: units on the terrain, all selected, with rings
  visible.
- [ ] Manual check at fractional scaling: run under Wayland at 125% or
  150% and confirm click and drag-box accuracy. *(Needs a person. The dev
  machine runs at 150%: surface 2400×1350 for a 1600×900 window.)*

### Phase 7 — Debug UI and polish

- [x] egui integration (`egui-winit` for input, `egui-wgpu` for rendering).
  egui must swallow clicks over its panels.
- [x] Debug panel: FPS/frame time, sim tick, snapshot buffer depth,
  interpolation delay, underrun count, cursor world position with height
  and slope (degrees), and toggles for contours and wireframe (if cheap).
- [x] `env_logger` set up in both binaries. Clean shutdown joins the
  server thread.
- [ ] Measure the performance criterion (debug build, 1080p, 40 units) and
  record the result in the pull request. *So far: a steady 60 FPS (vsync)
  at 2400×1350 in a debug build on an RX 580, with ≤ 2 ms CPU per frame.
  Still to do: confirm with all 40 units on screen. The debug panel and
  `RUST_LOG=hills=debug` show FPS and CPU time.*
- [ ] Commit reference screenshots to `docs/screenshots/`. Update README
  status and tick off this plan. Confirm CI is green. *Screenshots, README
  and plan done; CI pending on `m1b-client`.*

## Proposed file layout after M1

```
crates/sim/src/    lib.rs ids.rs terrain.rs stats.rs command.rs unit.rs sim.rs
crates/proto/src/  lib.rs (ClientMsg, ServerMsg, Snapshot; re-exports Command)
crates/server/src/ lib.rs main.rs server.rs transport.rs
crates/client/src/ main.rs app.rs gpu.rs camera.rs input.rs selection.rs
                   picking.rs net.rs screenshot.rs debug_ui.rs
                   game.rs (window-independent client state, shared by
                   app.rs and screenshot.rs)
                   render/{mod.rs, terrain.rs, units.rs, overlay.rs}
                   shaders/{globals.wgsl, terrain.wgsl, unit.wgsl, overlay.wgsl}
docs/screenshots/  reference PNGs
```

## Risks and notes

- **wgpu/winit/egui version lockstep.** This is the most likely source of
  friction. Pin exact minor versions and don't upgrade wgpu on its own.
- **winit 0.30's `ApplicationHandler` model.** The window has to be created
  in `resumed`, so GPU init happens there too. Screenshot mode skips the
  window entirely, so it must not depend on `resumed`.
- **MSAA and egui.** egui-wgpu's renderer must be created with a matching
  sample count, or render after the resolve. Settle this in Phase 4, not
  later.
- **Fractional scaling on Wayland.** This is the most common source of
  "clicks land slightly off" bugs. Mitigated by the physical-pixels rule
  and the manual check in Phase 6.
- **System libraries on Fedora.** Wayland/X11 and Vulkan are loaded at
  runtime. See the no-adapter error path.
- **Terrain determinism.** Client and server must generate identical
  terrain from the same seed. Mitigated by `terrain_hash` in `Welcome`.
- **Screenshot determinism.** For screenshot comparisons to mean anything,
  the scene must be identical each run. That means a fixed seed, a fixed
  tick count, and the server stepped by tick count rather than wall-clock
  time in screenshot mode.
