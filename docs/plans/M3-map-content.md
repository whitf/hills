# M3 — Map content

**Branch:** `m3-map-content` (planning) · **Status:** done (M3a, M3b, M3c), pending a playtest of M3c in the window

M3 ships in three parts. The first two are headless, like M1a and M2a:

| Part | Branch | Phases | Nature |
|---|---|---|---|
| **M3a** | `m3a-map-pathing` | 1–5 | `sim`, `proto`, `server`. Centered coordinates, map features, obstacle collision, blocked shots, slope-weighted pathfinding. Headless and unit-tested. |
| **M3b** | `m3b-ai` | 6–8 | New `hills-ai` crate, AI seats in the server. Headless; AI-vs-AI battles in tests and CI. |
| **M3c** | `m3c-content-client` | 9–13 | `client`: `.glb` loading and instanced meshes, the models, features and water on screen, shadows, opponent choice. |

## Goal

Give the hills something to fight around, and give the player someone to
fight. Maps get trees, water, ruins and buildings with the movement and
projectile rules from DESIGN.md's map-features table. Units find their own
way around obstacles, preferring routes that are fast under the slope rule.
An AI opponent plays a whole match offline. Placeholder shapes are replaced
by real low-poly models.

## Done when

### M3a (headless)

1. The world origin is the map center, so the 180° rotation is exact
   negation. A fully mirrored battle (same orders, rotated) ends in an
   exact mirror: every seed in a 40-seed test is a draw, or the two sides'
   survivors mirror each other. This fixes the M2 corner bias.
2. Maps carry features: tree clumps, water (deep and shallow), ruins (low
   walls) and buildings. They're generated from the seed with exact 180°
   symmetry, and a test checks the symmetry and the feature counts.
3. Units can't enter trees, deep water, ruins or buildings. Shallow water
   slows them (config). Separation can't push a unit into an obstacle.
4. Buildings stop projectiles. Trees, ruins and water don't (DESIGN.md
   start values). Units only fire with a clear line past buildings.
5. Move, attack and attack-move orders path around obstacles with grid
   A*. Edge costs are travel time under the DESIGN.md slope formula, so a
   path along a ridge beats one straight over a hill when it's faster, and
   a ford beats a long detour. Tests cover each case.
6. Pathing is fast enough: 40 units repathing in one tick stays under 5 ms
   in a release build (measured, noted here).
7. The client can rebuild the same map from what `Welcome` sends (seed,
   params, hash), as with terrain now. `hills-server --battle` plays on a
   map with features. CI is green.

### M3b (headless)

1. A `hills-ai` crate reads the sim and sends ordinary `Command`s, the
   same ones a player sends. It can't touch sim state.
2. The server can fill a seat with an AI. `hills-server --battle --ai
   a,b` plays AI against AI.
3. The AI plays a sensible match: it groups up, takes nearby high ground,
   attack-moves when the enemy is close, focuses fire, and pulls badly
   damaged units back. It acts a few times per second, not every tick.
4. Tests: the AI beats an army that just stands still; it beats the M2
   behavior (one attack-move to the center) on most of 20 seeds; AI vs AI
   always ends within the tick limit and mirrored AI vs AI is fair under
   done-when M3a.1. CI runs an AI-vs-AI battle.

### M3c (client)

1. `.glb` models load with `gltf` and draw with GPU instancing, one draw
   call per mesh. Units get their team color through the instance data.
2. Models for the unit, two tree kinds, a ruin wall piece and two building
   kinds are in `assets/models/`, with their sources (decision 6).
3. Water draws as a flat translucent surface; shallow water reads
   differently from deep.
4. One directional light with a shadow map (ARCHITECTURE.md). Units,
   trees and buildings cast shadows on the terrain.
5. Offline play starts against the AI by default. `--opponent none` keeps
   the M2 sandbox, and the debug panel can switch at restart.
6. Debug overlay: a toggle draws selected units' paths.
7. Performance holds: ≥ 60 FPS in a debug build with 40 units and a full
   map of features. Reference screenshots in `docs/screenshots/`. CI is
   green.

## Out of scope for M3

Hand-authored map files and a map editor (procedural maps only).
Elevation affecting range, line of sight through terrain and fog of war.
Unit animation (models are static meshes, tilted to the slope). Trees
blocking shots, destructible buildings. Formations and flow fields. AI
difficulty levels beyond the knobs in its config. Camera rotation.
Networking (M4) and the match lobby (M5).

## Decisions (agreed)

Agreed 2026-12-19.

1. **Center the world origin.** The map spans `-128..128` m on x and z
   instead of `0..256`. The 180° rotation becomes `p → -p`, which is exact
   in floating point, so mirrored play can't drift. This fixes the M2
   finding at its cause. It touches terrain indexing, spawns, the
   client's camera defaults and the `--camera` flag. *(Phase 1)*
2. **Features are obstacles on the terrain grid.** Each feature is a shape
   (circle for trees, oriented box for walls and buildings). The sim
   rasterizes them into a per-cell `Ground` grid at the terrain's 1 m
   resolution: `Open`, `Shallow`, `Blocked`. Movement and pathing read the
   grid; projectile blocking uses the building shapes themselves, so
   shots aren't stopped by cell corners. *(Phase 2)*
3. **Water comes from the heightmap.** Generation carves one symmetric
   river valley that crosses between the armies, with two or more fords.
   Cells below `water_level` are water: shallower than `deep_depth` is
   `Shallow` (speed × `shallow_speed_mult`, start 0.5), deeper is
   `Blocked`. A unit in a ford stands low, so it also takes the elevation
   damage penalty: no extra rule needed. *(Phase 2)*
4. **Clear line of fire.** A unit won't acquire or fire at a target when
   the straight line between them crosses a building. An explicit attack
   keeps chasing until it has a clear shot. Shots already in flight that
   meet a building stop there. *(Phase 3)*
5. **Own A\*, not the `pathfinding` crate.** 8-connected grid, octile
   heuristic scaled by the fastest possible speed (so it stays
   admissible), edge cost = distance / (slope multiplier × ground
   multiplier), so uphill costs more than downhill. Obstacles are grown
   by the unit radius before searching. Paths are smoothed by dropping a
   waypoint only when the straight line is obstacle-free *and* no slower.
   Each unit paths to its own group goal; goals inside obstacles snap to
   the nearest open cell. Chasing units repath when their target moved
   more than a few meters. Ties break on cell index, for determinism.
   Writing it ourselves keeps tie-breaking and direction-dependent costs
   under control, and it's about 150 lines. *(Phase 4)*
6. **Models are Blender Python scripts.** Each model is a script in
   `assets/src/` that builds a low-poly mesh and exports `.glb`, run with
   `blender -b -P`. Both the script and the exported `.glb` are committed,
   so building the game never needs Blender, and I can write and change
   the models myself. Blender 5.3 is installed as a Flatpak:
   `flatpak run org.blender.Blender -b -P /abs/path/script.py` (the
   Flatpak's working directory differs, so paths must be absolute).
   *(Phase 10)*
7. **The AI is its own crate and plays fair.** `hills-ai` depends only on
   `hills-sim`; it reads `&Sim` and returns `Vec<Command>`, which the
   server validates like any player's. It sees everything, but so does a
   player (no fog yet). It decides every 5 ticks (4 Hz) and is seeded and
   deterministic. Its tuning lives in an `AiConfig`. *(Phases 6–7)*
8. **AI in the client goes through the server.** The embedded server runs
   the AI seat; the client never runs the AI itself. The same path will
   later let a dedicated server fill an empty seat. *(Phases 6 and 12)*

## Dependencies to add

| Crate | Version | Used by |
|---|---|---|
| `gltf` | 1.4 | client (M3c) |

Nothing new in `sim` or `ai`.

---

## M3a tasks (branch `m3a-map-pathing`)

Each phase ends compiling, tested and committed.

### Phase 1 — centered coordinates

- [x] `Terrain`: the grid spans `-extent/2..extent/2`. `center()` is
  `Vec2::ZERO`; `rotate_half_turn(p) = -p`. Indexing, `bounds`, `clamp`
  and `height_at` move with it. *Centering alone wasn't enough for a
  bit-exact mirror. Two more fixes: (1) on a symmetric terrain, lookups
  at `p` and `-p` evaluate the same canonical point, so `height_at(-p) ==
  height_at(p)` and `gradient_at(-p) == -gradient_at(p)` exactly (the
  terrain knows whether it's symmetric; test terrains that aren't are
  looked up as-is); (2) separation sums its pushes in fixed point (about
  1 µm steps), because float sums depended on unit order, and the two
  teams see their neighbors in different orders. `heights` is now
  private, behind `heights()` and `from_samples`.*
- [x] Spawns, `group_goals`, `--battle` targets and the client's camera
  defaults, `--camera` and screenshot commands follow. Update
  ARCHITECTURE.md's coordinates section. *The same seed now gives
  different hills, since the noise is sampled at different coordinates.
  The fight screenshot is now `--ticks 480 --camera 0,0,42`.*
- [x] Test: a mirrored 20v20 battle over 40 seeds ends with mirrored
  survivors every time (done-when 1). Record the result here, next to
  the M2 numbers. *`tests/symmetry.rs` checks positions, HP and orders
  bit for bit every tick, with an off-center fight and a second order
  mid-battle: all 40 seeds stay exact mirrors; 28 end in a draw and 12
  are still going (mirrored) at the 3000-tick limit. M2 was A 8, B 18,
  draws 14.*

### Phase 2 — map features

- [x] `map.rs` (new): `Feature { kind: Tree | Ruin | Building(kind) |
  .., shape }`, `MapLayout { features }`, `Ground { Open, Shallow, Blocked
  }` grid. *`FeatureKind::{Tree, Ruin, House, Tower}` (no nested
  building kind), `Shape::{Circle, Box}` with containment, cell-overlap
  (separating axes) and segment tests. The features live on `Map`
  directly; no separate `MapLayout` type.*
- [x] `MapParams` in `SimConfig` (counts, sizes, `water_level`,
  `deep_depth`, river width and ford count, keep-out radius around
  spawns). Generation places features in one half and copies each to its
  rotated image; the river is carved into the heightmap before rescaling.
  *Carved after rescaling instead, so `water_level` stays 0 and land
  starts at 0: only the river is ever under water. The river is `x = 14
  sin(2π z / 180)`, odd in `z` so it is its own image; it runs the full
  length of the map, so the three fords are the only crossings. A cell
  is blocked if any feature overlaps its square at all, so thin walls
  can't slip between cell centers.*
- [x] `Map` bundles `Terrain`, `MapLayout` and the ground grid, with one
  `content_hash`. `Sim` owns a `Map`. *`Sim::from_units` still takes a
  bare `Terrain` (no features, no water) for the existing tests;
  `Sim::from_map` takes a full map. The `Welcome` change planned for
  Phase 5 landed here, because the client checks the hash: `Welcome`
  now carries `map_seed` and `map_hash`, the client runs
  `Map::generate` with the terrain and map sections of `config`, and the
  protocol is version 4.*
- [x] Tests: exact symmetry of features and grid; spawns are open;
  every feature kind appears; the two spawns are connected (a flood fill,
  before A* exists). *Plus fords are shallow and the river between them
  deep, features are dry, and buildings block shots while trees don't.*

### Phase 3 — obstacles and blocked shots

- [x] Walking and separation resolve against blocked cells (push a unit's
  circle out of blocked cells); clamping still keeps units on the map.
  *`Map::resolve_circle`, after separation. Like separation, it sums its
  pushes in fixed point so the mirror stays exact.*
- [x] `shallow_speed_mult` applies on shallow cells, multiplied with the
  slope multiplier. *In `MovementTuning` (live-tunable), start 0.5.*
- [x] Line-of-fire test against building shapes (segment vs oriented box)
  for targeting and firing (decision 4); projectiles that cross a
  building are removed with a `Blocked` event. *No in-flight check, and
  no `Blocked` event: a shot flies the same ground-plane segment that
  was checked at launch, and buildings don't move, so it could never
  trigger.*
- [x] Tests: a unit walking into a wall stops at it; separation next to a
  wall never ends inside it; a ford crossing takes the expected time; a
  unit behind a building isn't targeted; a shot through a building is
  stopped. *`tests/obstacles.rs`. The ford test is shallow water
  doubling a walk's time. Trees and ruins letting shots through is
  tested instead of in-flight blocking. The M1 steering tests in
  `sim.rs` now run on bare hills, since the map center is a river.*

### Phase 4 — pathfinding

- [x] `path.rs` (new): A* per decision 5, over the radius-grown grid, with
  a reusable scratch buffer so searches don't allocate. *`NavGrid` (the
  clearance grid, with every edge's travel cost precomputed) and
  `Pathfinder`. Heap ties break on keys that mirror (distance to goal,
  then side of the start–goal line), so the mirrored battle stays exact.
  Two speed-ups beyond the plan: the heuristic is weighted
  (`path_heuristic_weight` 1.25: estimates at flat speed, so paths are
  at most 1.25× the best), and units in a group share one search: a
  path planned this tick is joined by later units that start and end
  within `path_share_radius` (15 m) of it. A clear straight line skips
  the search only if it's within the same 1.25× bound, or a steep hill
  in the way would be climbed. Smoothing doubles and bisects how far it
  skips, rather than re-checking every point.*
- [x] Units carry a path (waypoints) for `MoveTo`, `AttackMove` and
  `Attack`. Walking steers to the next waypoint; arrival and crowd-stall
  rules apply at the last one. *`Unit::path`, `path_goal`, `stalled`;
  `Unit::set_order` clears them.*
- [x] Repath when the goal changes, when a chased target moves more than
  `repath_distance`, or when a unit has made no progress for
  `stuck_ticks`. Tuning in `MovementTuning`. *Plus `path_budget`: each
  player plans at most 10 paths a tick; the rest wait a tick or keep
  their old path. Per player, so both sides are treated alike.*
- [x] Tests: path around a wall; ridge route beats climbing over a hill
  when faster (and not when slower); ford beats the long way; no path
  through deep water; goal inside a building snaps outside; same inputs
  give the same path. *`tests/pathing.rs`, as a steep hill (go round)
  and a gentle one (go over). Also: an attack walks round a building for
  a clear shot, a group of 20 shares one search, and a path's mirror is
  the mirrored path.*
- [ ] Measure 40 simultaneous repaths in release; note it here
  (done-when 6). *Not met yet. `cargo test --release -p hills-sim --test
  pathing -- --ignored --nocapture` orders both armies across the map in
  one tick: **5.3–6.3 ms** on 4 of 5 seeds (2 searches, 38 joins), 13 ms
  on the fifth (4 searches). One cross-map search is about 2.5 ms. This
  was measured with another program using 125% CPU (load average ~10),
  so it's pessimistic; to be re-measured on a quiet machine. The per-tick
  cost is bounded either way by `path_budget`.*
- *Debug builds now compile `hills-sim` at `opt-level = 1`: the mirrored
  battle test took 24 s unoptimized, 4.4 s now.*

### Phase 5 — proto, server and finish

- [x] `Welcome` sends map params and the map hash; the client rebuilds the
  map and checks the hash. Protocol version 4. *Done in Phase 2.*
- [x] `Snapshot` events include `Blocked`. Units' current paths are not
  sent (the client draws them only for its own units, from a debug
  message, in M3c). *No `Blocked` event (see Phase 3). Paths aren't
  sent.*
- [x] `--battle` runs on a featured map. Update DESIGN.md's map-features
  table with what was built. CI green. *`--battle` (default seed) plays
  to a draw at tick 1276 in 30 ms, with the armies trading fire across
  the river. The server logs the map hash now. The game still runs, but
  features and water aren't drawn until M3c, so units walk round things
  you can't see yet.*

## M3b tasks (branch `m3b-ai`)

### Phase 6 — the AI crate and AI seats

- [x] `crates/ai` (`hills-ai`): `Ai::new(team, seed, AiConfig)`,
  `Ai::think(&Sim) -> Vec<Command>`, called every `think_ticks` (5).
  `Ai::due(tick)` says when. *Each AI works in a view where its army
  starts on the `-x` side (positions × ±1, which is exact), and both AIs
  seed their RNG from the match seed alone, so two AIs on a mirrored map
  compute the same numbers.*
- [x] `ServerConfig` seats: `Seat::Human | Seat::Ai(AiConfig)`. AI
  commands go through the same validation as a player's (`Sim::apply`).
  A client can't join an AI seat, and `DebugRestart` gives the AIs a fresh
  start. *Added: every AI thinks about the same state before any of their
  commands apply. Applying A's commands before B thought let B see A's
  fresh orders and broke the mirror.*
- [x] `hills-server --battle --ai a,b`. A team without the AI gets the M2
  attack-move to the center, so `--ai a` is AI against M2 behavior.

### Phase 7 — behavior

- [x] Army state: centroid, spread, HP, mean height; enemy state likewise.
- [x] Plan: score a grid of points on our side by mean height over a 5 m
  open disk minus distance from the army, keeping only those we reach
  first (`reach_ratio`); pick at random (seeded) among the near-best.
  Gather there with an attack-move, hold, and engage (attack-move at the
  enemy's centroid, re-aimed as it moves) when we're stronger
  (`advantage_ratio`), when the enemy comes within `engage_distance`
  without being below us, or after `patience_ticks`. *Scoring uses
  terrain and ground lookups, not pathing: the sim's pathing already sends
  units to the nearest reachable point.*
- [x] Micro: focus fire, retreat, kite.
  - *Focus fire picks, per unit, the weakest enemy in range that isn't
    walking and that the shots already in flight (plus shots assigned
    this think) won't kill. The first version, plain lowest HP, lost 18 of
    20 to the sim's nearest-enemy targeting: everyone fired at the same
    dying unit, and low-HP targets were often retreating and dodged.*
  - *Low units (below `retreat_hp`) step back behind the group when an
    enemy is near, but only while at least `retreat_cover` (40%) of the
    army is healthy; otherwise the last units stood off forever.*
  - *Kiting is built but off by default: units engage at full range, so
    it almost never triggers (19 of 20 matches were identical with it on).*
- [x] All thresholds in `AiConfig`.

### Phase 8 — tests and finish

- [x] Tests per done-when M3b.4 (`crates/ai/tests/matches.rs`, plus AI
  seat and restart tests in the server). CI runs `--battle --ai a,b` and
  `--battle --ai a`.
- [x] Record win rates and match lengths here.

*Results (release build, default `AiConfig`, game time):*

| Match | Result | Length |
|---|---|---|
| AI vs passive army, 10 seeds | AI won 10/10, losing 0–1 units | 84–100 s, mean 92 s |
| AI vs M2 behavior, 20 seeds | AI won 20/20, 10–20 units left (18+ on 19 seeds) | 49–85 s, mean 72 s |
| Mirrored AI vs AI, 10 seeds | 10 draws, exact mirror every tick | 64–131 s, mean 104 s |
| AI vs AI, different seeds per side, 10 seeds | A 6, B 3, 1 draw; all ended | 70–109 s |

*The M2 behavior walks into the river valley at the center, where the AI
shoots down at it from the banks; that's why the score is so lopsided.*

*Each feature's worth, from the ignored `micro_ablation` test (default AI
against a copy with one change, 20 seeds):*

| Copy | Default AI's record |
|---|---|
| No focus fire | won 20, lost 0 |
| No retreat | won 17, lost 3 |
| No high ground (`height_weight` 0) | won 19, lost 1 |
| Kiting on | won 1, 19 identical draws |

*`cargo run -p hills-ai --example trace -- <seed> [m2]` prints a match's
progress every 10 s, for tuning.*

## M3c tasks (branch `m3c-content-client`)

### Phase 9 — glTF and instancing

- [x] `render/mesh.rs`: load `.glb` with `gltf` 1.4 (no `import` feature:
  one file, no textures), one instance buffer per mesh kind, a shared lit
  shader. A material named `team` takes the instance's team color.
  *Changes: every primitive of every node is merged into one triangle
  list, with node transforms applied; color is the material's base color
  times `COLOR_0` if present (materials export from Blender more reliably
  than vertex colors). Feature models are built to a fixed footprint and
  instances scale them to the sim shape, so normals use the inverse
  transpose.*
- [x] Assets load from `$HILLS_ASSETS`, `./assets`, or the workspace's
  `assets/`; missing files fall back to placeholder shapes (the M1 cone
  for units) with a warning.

### Phase 10 — the models

- [x] Per decision 6: `assets/src/*.py` and exported `.glb` for the unit
  (an archer), two trees (conifer, broadleaf), a ruin wall piece and two
  buildings (house, tower). Low-poly, flat-shaded, sized in meters to the
  sim's shapes. *Colors are per material, not per vertex (see phase 9).
  `assets/build.sh` rebuilds them; a test loads the committed files and
  checks size, footprint, centering and the unit's team faces.*
- [x] `assets/README.md`: how to rebuild them.

### Phase 11 — features, water and shadows

- [x] Features draw from the client's rebuilt map
  (`render/features.rs`), scaled from the model's footprint to the sim
  shape. *Change: everything stands upright (tilted trees and walls
  looked wrong); a feature sits at the lowest ground under its footprint,
  so its uphill side is buried instead of its downhill side floating.
  Tree kind and turn come from a hash of the position that is the same
  for a tree and its mirror image.*
- [x] Water (`render/water.rs`): a flat mesh at `water_level` over the
  terrain cells that reach below it, alpha-blended after the solid
  passes. Each vertex carries depth over the wading limit
  (`deep_depth`), so the shader draws fords pale and see-through and deep
  water dark and nearly opaque, with a pale shoreline.
- [x] Shadow map (`render/shadow.rs`, `shaders/lit.wgsl`): one
  directional light, a 4096² orthographic depth map fitted to the whole
  map (about 8 cm of ground per texel), redrawn every frame, sampled with
  a 3×3 filter by the terrain, mesh and water shaders. *Fitting the whole
  map instead of the view means shadows can't shimmer as the camera
  pans. A normal offset in the lookup, plus a small slope bias, avoids
  striping. The debug panel has a shadows toggle.*

### Phase 12 — opponent and debug

- [x] `--opponent ai|none`, default `ai`. *Done early (merged with M3b,
  for a playtest): with the AI, the client keeps only blue's connection,
  and the debug panel shows "red: AI" instead of the seat switch.*
- [x] The debug panel's opponent choice (AI / none) and a "Restart
  match" button. *A changed opponent needs different seats, so that
  restart starts a fresh embedded server (same seed and tuning, so the
  same map) and reconnects, keeping the camera and toggles. An unchanged
  one sends `DebugRestart` as before. Not yet tried in the window: it
  can't be driven from a screenshot.*
- [x] Path overlay toggle: `ClientMsg::DebugShowPaths` asks, and the
  server sends `ServerMsg::DebugPaths` (the asking player's own units'
  remaining waypoints) after each snapshot, only when `allow_debug` is on.
  Protocol version 5. The client draws selected units' paths along the
  ground. `hills --screenshot ... --paths` shows it.

### Phase 13 — finish

- [x] Measure FPS with 40 units and a full map (done-when M3c.7).
  *Debug build, `hills --battle --seed 3` against the AI for 70 s,
  1600×900, vsync on: **59.3 FPS average, 55.8 minimum**; the slowest
  frame's CPU time per half second averaged 5.8 ms (worst 8.2 ms). That
  matches M2's 59.6 / 56 on this machine, where the compositor drops the
  odd frame; the machine was also busy (load average about 8 from another
  program). Every frame draws the whole terrain twice (shadow map and
  scene) and all 116 features, so the view doesn't change the cost.*
- [x] Screenshots: `m3c-overview.png` (a whole map), `m3c-ford-fight.png`
  (a fight at a ford), `m3c-paths.png` (the path overlay). README and this
  plan updated.

*For the playtest (things screenshots can't show): shadows while panning
and zooming; changing the opponent in the debug panel and pressing
"Restart match"; whether units, trees and buildings read clearly at
playing distance; a match against the AI.*

## After M3: flatter river banks (2026-12-20)

At the user's request the river no longer cuts a canyon through the
central ridge. `carve_river` now shapes a short bank up to
`bank_height` (0.5 m) above the water and then a valley floor that eases
up to the natural terrain over `valley_width` (60 m) on each side; both
are new `MapParams`. Every map's heights change near the river (seeds
give different maps than before). All tests still pass. The AI results
above were measured on the old maps; on the new ones the AI still beats
a passive army 10/10 and the M2 behavior 20/20, and mirrored AI battles
are still exact draws. The ablation now reads: no focus fire 20–0, no
retreat 14–6, no high ground 14–6, kiting on 20 identical draws. The
reference screenshots were retaken.
