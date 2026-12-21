# Hills — Roadmap

We work offline first, until the hill mechanics feel good, and add networking
after that. Each milestone gets a detailed plan in `docs/plans/` on its own
branch before work starts.

| # | Milestone | Outcome |
|---|---|---|
| M0 | Project layout | Workspace, crate boundaries, design/architecture docs, CI. ✅ |
| M1 | Scaffolding ([plan](plans/M1-scaffolding.md)) | Window + wgpu renderer, heightmap terrain with RTS camera, egui debug panel, server-in-a-thread over `LocalTransport`, placeholder units you can select and move. ✅ |
| M2 | Hill mechanics & combat ([plan](plans/M2-hill-combat.md)) | Slope speed, ranged attacks, projectiles, elevation damage bonus, death, win condition. Live tuning UI. Headless tests for the formulas. ✅ |
| M3 | Map content ([plan](plans/M3-map-content.md)) | Trees, water, ruins, buildings. Obstacle-aware, slope-weighted pathfinding. Real `.glb` models from Blender. Simple AI opponent for offline play. ✅ |
| M4 | Networking ([plan](plans/M4-networking.md)) | `renet` transport, snapshot encoding, interpolation, host/join/dedicated, connection UI. ✅ |
| M5 | Deathmatch, complete | Match flow (lobby → countdown → fight → result), HUD, control groups, audio, polish. ✅ |
| Later | | More modes, fog of war, replays, ranked/matchmaking. |

## After 1.0

- **Different units.** 1.0 has one unit, the horse archer. Later there
  will be more kinds, and players will choose which to bring and mix them
  in one army. Like the choice of map, this gives players many more ways
  to play a match. It needs: a stat block per unit kind (today there is
  one `UnitStats` for everyone), a way to pick an army before the match
  (the lobby), models and sounds per kind, an AI that knows the kinds,
  and control over mixed groups (select by kind). To be designed: which
  kinds, what each is good against, and whether armies are bought from a
  budget.

## Todo (not yet in a milestone)

- Group hotkeys for the selected units:
  - **Split** the group (for example into halves, to flank or cover two
    approaches).
  - **Regroup**: bring scattered units back together into one tight group.
  - **Firing arc**: spread the group into an arc facing a point, so more
    units have the enemy in range at once.

  These need new `Command`s (validated by the sim like the others) and
  keys that don't clash with `A`/`S`/`H`. Fits with formations (deferred
  in DESIGN.md) and M5's control groups.
