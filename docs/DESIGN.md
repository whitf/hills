# Hills — Game Design

## Pitch

A 1v1 multiplayer micro game. Each player commands a small army of identical
ranged units (think Age of Empires II cavalry archer fights). There is no
economy and no unit variety: the skill is in positioning, kiting, focus fire
and, above all, **using terrain**. Going uphill is slow, but holding high
ground makes your shots hit harder.

## Initial mode: Deathmatch

- 20 vs 20 identical ranged units, all spawned at match start.
- Open map of rolling hills with scattered trees, water, ruins and buildings.
- The last side with living units wins. A match lasts at most 8 minutes
  (`MatchLimits::time_limit`): when time is up, the side whose living
  units have more HP in total wins, and equal HP is a draw.

After 1.0, more unit kinds are planned, which players mix and match in
their armies (see the roadmap). Until then every unit is the same horse
archer, and the rules below assume it.

Future modes (not in scope yet): king of the hill (hold a summit), escort,
capture points, fog of war, best-of-N rounds.

## Units

All units share one stat block. The starting numbers below are tuning
placeholders. They live in a single `UnitStats` struct in `hills-sim` and will
be exposed in a debug UI for live tuning.

| Stat | Start value | Notes |
|---|---|---|
| Max HP | 100 | |
| Base damage | 10 | per projectile, before modifiers |
| Attack range | 18 m | measured on the ground plane (see open questions) |
| Attack cooldown | 1.5 s | |
| Base move speed | 6 m/s | on flat ground |
| Turn / stop | instant | cav-archer style; revisit if micro feels too twitchy |
| Projectile speed | 30 m/s | dodgeable, as in AoE2 |
| Collision radius | 0.6 m | |

**Firing while moving:** units must stop to fire (AoE2 rule). That's what
makes kiting a skill: you choose between closing distance, retreating and
shooting.

## Terrain & the hill mechanics

The map is a **heightmap** (continuous elevation) rather than discrete height
levels, so "rolling hills" are smooth.

### 1. Slope affects movement speed

Speed depends on the slope **along the direction of travel**, not on absolute
height:

```
grade      = dh / d_ground            // rise over run along the step
multiplier = 1 - UPHILL_PENALTY  * max(grade, 0)
               + DOWNHILL_BONUS  * max(-grade, 0)
multiplier = clamp(multiplier, MIN_SPEED_MULT, MAX_SPEED_MULT)
speed      = base_speed * multiplier
```

Start values: `UPHILL_PENALTY = 1.5`, `DOWNHILL_BONUS = 0.5`,
`MIN_SPEED_MULT = 0.4`, `MAX_SPEED_MULT = 1.25`.

The result: moving along a ridge is fast, charging straight up is slow, and
retreating downhill is quick. That creates the tension between kiting
downhill and holding the hill.

### 2. Elevation affects damage

The damage multiplier comes from the height difference between shooter and
target, scaled continuously and clamped:

```
dh         = attacker_height - target_height
bonus      = clamp(dh / FULL_BONUS_HEIGHT, -1, 1) * MAX_ELEVATION_BONUS
damage     = base_damage * (1 + bonus)
```

Start values: `FULL_BONUS_HEIGHT = 4 m`, `MAX_ELEVATION_BONUS = 0.25`. This
gives the same ±25% cap as AoE2, but it ramps up instead of switching on.

**Readability is a requirement.** Players must be able to see the slope. The
renderer will draw contour lines or elevation tinting on the terrain, and the
UI should show the current multiplier when you hover over an enemy with units
selected.

### 3. (Candidate) Elevation affects range

For example, +1 m of range per 2 m of height advantage, capped. We'll decide
after playtesting 1 and 2.

### 4. (Candidate) Hills block line of sight

Shots that would pass through terrain are blocked. Only relevant once fog of
war exists. Deferred.

## Map features

| Feature | Blocks movement | Blocks projectiles | Notes |
|---|---|---|---|
| Trees | yes | no (for now) | Clumps of 5–10. Soft cover: they shape movement, not fire. |
| Water | yes (deep) / slows (shallow, ×0.5) | no | A winding river crosses the map between the armies, with three fords. It runs through a broad, gentle valley with low, flat banks (not a canyon), so the high ground is back from the water. A unit in a ford stands low, so it also takes the elevation penalty. |
| Ruins (low walls) | yes | no | Two or three wall segments on the sides of a square. Cover for movement only. |
| Buildings (houses, towers) | yes | yes | Hard cover. Units don't target or fire at an enemy behind one. |

As built in M3a: maps are generated from the seed (no hand-made maps
yet). Features stay out of the water and 30 m clear of the spawns.

Maps have **180° rotational symmetry** about the center, spawns included, so
neither side starts with better high ground. (Rotational rather than mirror
symmetry, so the left and right flanks play differently.)

Projectiles are simulated objects with travel time. That makes them dodgeable
and lets obstacles intercept them.

## Computer opponent

Built in M3b (`hills-ai`). It plays with the same commands a player has,
four times a second, and sees only what's on the board (positions, HP,
orders, shots in flight). Its plan: gather on high ground on its own side
that it reaches first, hold there, and attack when it's clearly stronger,
when the enemy comes close without being below it, or after 30 s. Each
unit shoots the weakest standing enemy in range that the shots already in
the air won't kill; badly hurt units step back behind the group while the
rest can cover them. Its thresholds are in `AiConfig`; results are in the
M3 plan.

## Network matches

- The first player to connect is blue, the second red. Before the match
  both see who is in and which map (seed) it will be; blue can draw
  another map. The match starts 3 seconds after both have said they are
  ready.
- A player who quits forfeits and the other player wins.
- A player whose connection drops has 30 seconds to rejoin (with the same
  installation of the game), counted from when they were last heard
  from. Play goes on meanwhile and their units keep their last
  orders. If they don't make it back, they forfeit.
- After a match, if both ask for a rematch, they play again on the next
  map with sides swapped.

## Controls (RTS standard)

- Left-click / drag-box to select; shift to add; double-click a unit to
  select all your units on screen.
- Right-click ground to move; right-click enemy to attack.
- `A` + click: attack-move. `S`: stop. `H`: hold position.
- Control groups: `Ctrl+1..9` stores the selection, `1..9` selects it
  (shift adds), twice quickly centers the camera on it. Dead units drop
  out. Groups are forgotten when a new match starts.
- Camera: edge-pan and arrow-key pan (letters are orders, so no WASD),
  scroll to zoom, middle-drag or `Q/E` to rotate (to be decided: AoE uses a
  fixed camera angle, and we may lock it).
- Formations: deferred. Group moves preserve relative offsets.

## Decisions (from the M2 plan, revisit after playtesting)

- **Range is 2D**, measured on the ground plane.
- **Units auto-acquire** the nearest enemy within attack range when idle or
  holding. Idle units don't chase; attack-moving units fight, then carry on.
  A unit ordered to attack a specific enemy chases it.
- **No overkill prevention.** Spreading fire is a player skill.
- **Projectiles aim at the target's position at launch, with no lead.** They
  hit only if the target is still close to that point on arrival, so shots
  can be dodged. The elevation bonus is fixed at launch.
- **Firing is instant once stopped** (no wind-up yet).
- **Camera is fixed** (no rotation) for now.
