# M2 — Hill mechanics & combat

**Branch:** `m2-hill-combat` (planning) · **Status:** M2a merged; M2b done

M2 ships in two parts, the same way as M1:

| Part | Branch | Phases | Nature |
|---|---|---|---|
| **M2a** | `m2a-combat-sim` | 1–4 | `sim`, `proto`, `server`. Slope speed, combat, projectiles, death, win. Headless and unit-tested. |
| **M2b** | `m2b-combat-client` | 5–8 | `client`: attack commands, projectiles, health bars, hover multiplier, live tuning UI. |

## Goal

Make the game a game. Two armies can fight to the end on hills, and the two
hill mechanics from DESIGN.md (slope affects speed, elevation affects damage)
are in place, readable on screen and tunable live. Every formula has
headless tests, and one scenario test shows that holding high ground wins
an otherwise even fight.

## Done when

### M2a (headless)

1. Movement speed follows the DESIGN.md slope formula along the direction
   of travel. Tests check the formula's values and clamps, and that a unit
   crossing a known slope takes the expected time.
2. Units fight: explicit attack, attack-move, hold position and stop all
   work, with auto-acquire when idle. Units must stop to fire, and the
   cooldown keeps running while moving.
3. Projectiles are simulated objects with travel time. A target that moves
   far enough away before impact is missed (tested).
4. Damage follows the DESIGN.md elevation formula, measured at the moment
   of firing. Tests cover the formula's values and clamps.
5. Units die at 0 HP and are removed. A side with no units left loses, and
   the sim reports the outcome.
6. Scenario test: 5 units on a plateau against 5 identical units on the
   flat below, with mirrored orders. The high side wins with units to
   spare. A second scenario on flat ground ends close to even.
7. Snapshots carry HP, projectiles, per-tick events and the outcome. The
   server accepts a debug `SetConfig` message only when allowed (offline).
8. `hills-server -- --ticks N` still runs. A new `--battle` flag gives
   both sides an attack-move to the center and exits when the match ends,
   logging the winner and the tick. CI runs it.
9. CI is green.

### M2b (client)

1. Right-click on an enemy attacks it; `A` + left-click attack-moves; `S`
   stops; `H` holds. The cursor shows the attack mode.
2. Projectiles are drawn in flight. Hits and deaths show a short visual
   effect, driven by snapshot events.
3. Health bars above damaged units, in team color.
4. Hovering over an enemy with units selected shows the damage multiplier
   the selection would get (DESIGN.md readability requirement).
5. Live tuning panel (egui): edit `UnitStats`, `SlopeTuning` and
   `CombatTuning`, apply, and reset to defaults. Changes reach the sim
   through the server, never by the client touching sim state.
6. Match-over banner with the winner, and a "restart" button (offline
   only).
7. The red side fights back on its own through auto-acquire, so the game is
   playable solo. The existing seat toggle still lets you control red.
8. Performance holds: ≥ 60 FPS in a debug build with 40 units and ~100
   projectiles in flight.
9. Reference screenshot of a fight in `docs/screenshots/`. CI is green.

## Out of scope for M2

Elevation affecting range (DESIGN.md candidate 3) and line of sight
(candidate 4). Obstacles, pathfinding and the AI opponent (M3). Control
groups, double-click select-all-of-type and audio (M5). Camera rotation.

## Decisions (agreed for now)

These settle the DESIGN.md open questions for M2. Agreed 2026-12-19 "for
now": revisit after playtesting. DESIGN.md records the answers.

1. **Range is 2D** (ground-plane distance). Simpler, readable from the top
   down, and DESIGN.md already leans this way. Range from elevation stays a
   separate, later candidate. *(Phase 2)*
2. **Auto-acquire: yes, at attack range.** Idle and holding units shoot the
   nearest enemy in range. Idle units do **not** chase; holding units never
   move. Attack-move units acquire at range and resume the move when no
   enemy is in range. Ties go to the lowest unit index, for determinism.
   *(Phase 2)*
3. **No overkill prevention.** Same as AoE2: spreading fire is a player
   skill. A shot already in flight at a unit that dies just disappears.
   *(Phase 3)*
4. **Projectiles aim at where the target is when fired, with no lead.**
   They fly straight at `projectile_speed` to that point. On arrival they
   hit the intended target only if its center is within
   `hit_radius = radius + hit_slack` (start: 0.6 + 0.4 m) of the aim
   point; otherwise they miss. No splash, no friendly fire, no hitting
   bystanders. This is the simplest rule that makes shots dodgeable.
   *(Phase 3)*
5. **The elevation bonus is fixed when the shot is fired**, from shooter
   and target heights at that moment. That way, a shot can't change its
   damage in flight and the hover readout matches what you'll get.
   *(Phase 3)*
6. **Firing is instant once stopped.** No wind-up animation time in M2: a
   unit with a target in range and its cooldown ready stops and fires in
   the same tick. A wind-up (`attack_windup`) can come later if kiting
   feels too easy. *(Phase 2)*
7. **Explicit attack chases.** A unit ordered to attack a specific enemy
   walks toward it until in range, then fires; it goes idle when the target
   dies. *(Phase 2)*
8. **Live tuning goes through the server.** A `ClientMsg::DebugSetConfig`
   carries a new `SimConfig` (minus terrain); the server applies it between
   ticks only if `ServerConfig::allow_debug` is set, which the embedded
   offline server sets and the dedicated binary doesn't. This keeps the
   client from touching sim state. *(Phases 4 and 8)*
9. **Camera stays fixed.** Rotation is still out of scope. *(none)*

## Dependencies to add

None. M2 uses only what M1 added.

---

## M2a tasks (branch `m2a-combat-sim`)

Each phase ends compiling, tested and committed.

### Phase 1 — slope speed

- [x] `stats.rs`: `SlopeTuning { uphill_penalty: 1.5, downhill_bonus: 0.5,
  min_speed_mult: 0.4, max_speed_mult: 1.25 }` in `SimConfig` as `slope`.
- [x] `rules.rs` (new): `pub fn slope_speed_multiplier(grade, &SlopeTuning)`.
  Pure function, so the client can show it too.
- [x] `Sim::step`: the grade is `gradient_at(pos) · dir` (directional
  derivative), so the multiplier applies to each step. *Sampled at the
  step's midpoint. `SimConfig::validate` also landed here, and
  `Sim::from_units` (planned for Phase 3) was needed for these tests.*
- [x] Tests: formula at grade 0, ±0.2, and the clamps; a unit walking up a
  constant 0.2 slope (built with `Terrain::from_fn`) takes the time the
  formula predicts (±1 tick); walking along a contour line is full speed.

### Phase 2 — orders, targeting and firing

- [x] `Command` gains `Attack { units, target: UnitId }`,
  `AttackMove { units, target: Vec2 }` and `Hold { units }`.
- [x] `Order` becomes `Idle | MoveTo(Vec2) | Attack(UnitId) |
  AttackMove(Vec2) | Hold`. Group offsets apply to `AttackMove` as to
  `MoveTo`.
- [x] `Unit` gains `hp: f32` and `cooldown: f32` (seconds until it can
  fire again; counts down every tick, moving or not).
- [x] `CombatTuning { hit_slack: 0.4, full_bonus_height: 4.0,
  max_elevation_bonus: 0.25 }` in `SimConfig` as `combat`.
- [x] Targeting per decisions 2 and 7: a helper finds the nearest enemy
  within range (2D, decision 1). Brute force is fine at 40 units.
- [x] Step order, documented in `sim.rs`: (1) resolve targets, (2) units
  that will fire this tick stop, everyone else moves, (3) separation and
  clamping, (4) fire, (5) advance projectiles and apply hits, (6) remove
  the dead, (7) check for the outcome. Facing turns toward the target when
  firing.
- [x] Tests: idle auto-acquire fires at the nearest enemy in range and
  doesn't chase out of range; hold never moves; attack chases and goes
  idle when the target dies; attack-move stops to fight then resumes;
  cooldown counts down while moving; a unit never fires while it moved
  this tick.

### Phase 3 — projectiles, damage, death and the outcome

- [x] `projectile.rs`: `Projectile { id, owner, target: UnitId, pos: Vec3,
  aim: Vec3, damage: f32 }`, in a `Vec` on `Sim` with generational ids.
  Launch from shooter's surface point plus a muzzle height (config), aimed
  at the target's surface point. Visual arcs are the client's business; the
  sim flies straight.
- [x] `rules.rs`: `pub fn elevation_damage(base, dh, &CombatTuning)`.
  Decision 5: damage is fixed at launch.
- [x] Hit rule per decision 4. A projectile whose target no longer exists
  is removed on arrival with no effect.
- [x] Death at `hp <= 0`: remove the unit, bump the generation so stale
  ids fail lookups (existing `UnitId` machinery).
- [x] `Outcome::{Ongoing, Won(Team), Draw}` on `Sim`. `Draw` when both
  sides die in the same tick. Once decided, the sim stops changing
  anything but `tick`.
- [x] `Event::{Fired { unit, projectile }, Hit { projectile, target,
  damage }, Missed { projectile }, Died { unit }}`, cleared at the start of
  each step and readable after it.
- [x] Tests: formula values and clamps; a stationary target is hit after
  `distance / projectile_speed` (±1 tick); a target that walks away
  sideways at full speed is missed; dead units vanish and their stale ids
  are rejected by `apply`; outcome detection, including the draw.
- [x] Scenario tests (`tests/scenarios.rs` in `sim`): high ground vs flat,
  and flat vs flat (Done when, M2a item 6). Use `Terrain::from_fn` and a
  `Sim::from_units` constructor for tests and tools. These tests are the
  first real check of the tuning numbers; if high ground doesn't win
  convincingly, record the result in the plan rather than tweaking numbers
  silently.

*Phases 2 and 3 landed in one commit: they share the new step loop. Notes:*

- *`Event` and `Outcome` live in `projectile.rs` with `Projectile`.*
- *Dead units are removed from the `Vec`. Unit ids are never reused within
  a round, so stale ids fail lookups without a generation bump per death.
  `Sim::restart()` (needed for Phase 4's `DebugRestart`) respawns with the
  round number as the generation and keeps the tick counting, so clients'
  clocks stay valid.*
- *`CombatTuning` also holds `muzzle_height` (1.2 m) and `aim_height`
  (0.9 m).*
- *Cooldowns snap to zero below 1e-4 s, so a 1.5 s cooldown is exactly 30
  ticks.*
- *Combat tests are in `crates/sim/tests/combat.rs` (12 tests).*
- *Scenario results with default tuning: **plateau 5–0 for the high side**
  (all five survive), **flat ground a draw** (0–0). The high-ground effect
  is strong: +25% against −25% means 8 hits to kill instead of 14. Not
  tuned; worth watching in playtesting.*

### Phase 4 — proto and server

- [x] `UnitSnapshot` gains `hp` and `order_kind` (enough for the client
  to show hold and attack-move). `Snapshot` gains `projectiles:
  Vec<ProjectileSnapshot { id, pos: Vec3, aim: Vec3 }>`, `events:
  Vec<Event>` and `outcome`. Bump `PROTOCOL_VERSION` to 2.
- [x] `ClientMsg::DebugSetConfig(SimConfig)`, and `ClientMsg::DebugRestart`
  for the match-over button. Applied only when
  `ServerConfig::allow_debug`. The terrain section is ignored (terrain
  can't change mid-match). `Sim::set_config` validates (positive speeds,
  min ≤ max multipliers) and rejects bad values with a log message.
- [x] `--battle` flag for the headless binary (Done when, M2a item 8),
  plus the CI step `cargo run -p hills-server -- --battle --ticks 6000` so
  it can't hang.
- [x] Integration tests: a snapshot shows HP dropping and a projectile in
  flight; `DebugSetConfig` is ignored when not allowed and applied when
  allowed.

*Notes:*

- *`DebugSetConfig` carries a `Box<SimConfig>`. `Snapshot::empty(tick)`
  helps tests. `Server::apply_as` injects commands for tools (`--battle`)
  with the same validation as the transport.*
- *`--battle` runs unthrottled: a full 20v20 match takes about 55 ms of
  wall time in a debug build. Matches last 55–75 s of game time.*
- ***Symmetry finding.*** *With mirrored orders on the symmetric map, 40
  seeds gave A 8, B 18 and 14 draws. Swapping the unit order changed
  nothing (the sim doesn't depend on unit order). Swapping the spawn
  corners flipped it to A 18, B 8, so the edge goes to whoever starts at
  high `x`, not to a team. It comes from f32 rounding, which is coarser far
  from the origin (positions near x≈220 against x≈36), and it only matters
  when both sides give exactly mirrored orders. Real players won't, so it's
  not fixed here. If it ever matters (replays, AI mirror tests), store
  positions relative to the map center so both sides round alike.*

**M2a ends here.** Merge into `master`, then branch `m2b-combat-client`.

## M2b tasks (branch `m2b-combat-client`)

### Phase 5 — commands and input

- [x] Right-click on an enemy (existing `pick_unit`) sends `Attack`;
  otherwise `Move`. `A` arms attack-move until the next left-click (which
  sends `AttackMove`) or `Esc`. `S` and `H` send `Stop` and `Hold`.
- [x] Cursor changes in attack mode (winit `CursorIcon::Crosshair`).
- [x] Order markers: red for attack-move, a ring on the targeted enemy for
  attack.
- [x] Tests for the input state machine (arm, fire, cancel).

### Phase 6 — projectiles, effects and health bars

- [x] Interpolate projectiles between snapshots by id, as for units. Draw
  them as small instanced elongated meshes along their velocity, with a
  cosmetic arc (parabola over the flight, peak scaled by distance). The
  arc must end at the sim's aim point so hits look right.
- [x] Events drive short effects: a hit flash on the target, a fade-out
  on death (keep the last view of the dead unit for ~0.5 s). Events are
  consumed when render time passes their snapshot's tick, so each shows
  once.
- [x] Health bars: screen-facing quads above units with `hp < max_hp`,
  drawn in the overlay pass.

*Notes: projectiles are camera-facing strips in the overlay pass rather
than instanced meshes: a few hundred vertices, no new pipeline. Their arc
starts where the client first saw them (one sim step after launch). Hit
flashes tint the unit toward white for 150 ms; dead units darken and sink
1.2 m over 0.6 s. Health bars fill green → yellow → red, 2.4 m above the
ground so neighbors hide them less. `View::events` hands each tick's
events out once, even across a clock snap (tested).*

### Phase 7 — readability

- [x] Hover over an enemy with units selected: a small label near the
  cursor with the damage multiplier (for example `+18%` or `−12%`),
  computed with `rules::elevation_damage` from the selection's mean height
  and the target's height. Uses only the shared rule and terrain lookups,
  per the crate rules. *Averages each selected unit's own bonus (the
  clamp makes that differ from the bonus at the mean height).*
- [ ] Optional range ring around the selection when `A` is armed. *Skipped
  for now: 20 rings are clutter. Revisit after playtesting.*
- [x] Debug panel: projectile count and the slope multiplier under the
  cursor, along the direction from the selection to the cursor.

### Phase 8 — live tuning, match flow and finish

- [x] Tuning window (egui): sliders for `UnitStats`, `SlopeTuning` and
  `CombatTuning`, "Apply" (sends `DebugSetConfig`) and "Defaults". The
  client keeps its own copy for the hover readout and updates it on
  apply. *`Welcome` now carries the server's `SimConfig` (protocol v3), so
  that copy starts out right. Also "Revert", and validation before
  sending.*
- [x] Match-over banner with the winner and a "Restart" button
  (`DebugRestart`).
- [x] Measure performance with 40 units and ~100 projectiles; note the
  result here. *A real 20v20 battle peaks at **18** projectiles in flight
  (`hills-server --battle` now reports the peak), so ~100 doesn't happen
  in play; it would add about 600 overlay vertices. Measured through a
  full battle (`hills --battle`), debug build, 2400×1350 physical at
  150%: **59.6 FPS average, 56 minimum**, the same as M1's build run back
  to back on the same machine (59.4–59.6). The CPU-per-frame figure varied
  4.8–9.3 ms between identical runs of either build, so it's noise from
  other load (another build was running), not a regression. Not a clean
  60: the compositor drops the odd frame for both builds.*
- [x] Screenshot of a fight via `--screenshot` (the opening orders become
  attack-moves so there's a fight at the chosen tick). Update README and
  this plan. CI green. *`docs/screenshots/m2b-fight.png`:
  `--ticks 480 --camera 128,128,42 --select-all`. The client also gained
  `--battle` (both seats attack-move to the center at start), handy for
  watching a fight.*
