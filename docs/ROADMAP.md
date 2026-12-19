# Hills — Roadmap

We work offline first, until the hill mechanics feel good, and add networking
after that. Each milestone gets a detailed plan in `docs/plans/` on its own
branch before work starts.

| # | Milestone | Outcome |
|---|---|---|
| M0 | Project layout | Workspace, crate boundaries, design/architecture docs, CI. ✅ |
| M1 | Scaffolding ([plan](plans/M1-scaffolding.md)) | Window + wgpu renderer, heightmap terrain with RTS camera, egui debug panel, server-in-a-thread over `LocalTransport`, placeholder units you can select and move. |
| M2 | Hill mechanics & combat ([plan](plans/M2-hill-combat.md)) | Slope speed, ranged attacks, projectiles, elevation damage bonus, death, win condition. Live tuning UI. Headless tests for the formulas. |
| M3 | Map content ([plan](plans/M3-map-content.md)) | Trees, water, ruins, buildings. Obstacle-aware, slope-weighted pathfinding. Real `.glb` models from Blender. Simple AI opponent for offline play. |
| M4 | Networking | `renet` transport, snapshot encoding, interpolation, host/join/dedicated, connection UI. |
| M5 | Deathmatch, complete | Match flow (lobby → countdown → fight → result), HUD, control groups, audio, polish. |
| Later | | More modes, fog of war, replays, ranked/matchmaking. |
