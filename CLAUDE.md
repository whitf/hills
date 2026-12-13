# CLAUDE.md

1v1 ranged-unit micro RTS in Rust where hills matter. Read these before making
changes:

- `docs/DESIGN.md`: game rules and tuning values.
- `docs/ARCHITECTURE.md`: crate boundaries, networking model, coordinates.
- `docs/ROADMAP.md` and `docs/plans/`: what's being built now.

## Rules

- **Crate boundaries are strict.** `hills-sim` has no I/O, GPU, windowing,
  threads, wall-clock time or unseeded RNG. Game rules live only in `sim`. The
  client never mutates sim state.
- Coordinates: meters, Y-up. The sim uses `Vec2(x, z)` on the ground plane and
  gets heights from the terrain.
- Tuning numbers go in one stats/config struct, not as magic numbers in logic.
- Add shared dependency versions to `[workspace.dependencies]` in the root
  `Cargo.toml`.
- Keep `wgpu`/`winit` at the versions `egui-wgpu`/`egui-winit` require.
- Each milestone's work goes on its own branch, following its plan in
  `docs/plans/`. Update the plan's checklist as tasks complete.

## Commands

```sh
cargo run -p hills-client          # the game (binary: hills)
cargo run -p hills-server          # headless dedicated server
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

Environment: Fedora (use `dnf` for system packages), SELinux enforcing.
