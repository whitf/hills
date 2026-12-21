//! `hills-sim`: the authoritative game simulation.
//!
//! This crate owns all game rules (movement, slope speed, combat, elevation
//! bonuses, projectiles, win conditions). It must stay free of rendering,
//! networking, threads, wall-clock time and global RNG so it can be:
//!
//! - run by the server at a fixed tick rate,
//! - run headless in tests and balance experiments,
//! - stepped deterministically from a seed (useful for tests, not a network
//!   requirement — see `docs/ARCHITECTURE.md`).
//!
//! Coordinates: meters, Y-up. Ground-plane positions are `Vec2(x, z)`; a
//! point's height comes from [`Terrain::height_at`].
//!
//! See `docs/DESIGN.md` for the rules this crate implements.

pub mod command;
pub mod ids;
pub mod map;
pub mod path;
pub mod projectile;
pub mod rules;
pub mod sim;
pub mod stats;
pub mod terrain;
pub mod unit;

pub use command::Command;
pub use glam::{Vec2, Vec3};
pub use ids::{PlayerId, Team, UnitId};
pub use map::{Feature, FeatureKind, Ground, Map, MapParams, Shape};
pub use projectile::{Event, Outcome, Projectile, ProjectileId};
pub use sim::Sim;
pub use stats::{
    CombatTuning, MatchLimits, MovementTuning, SimConfig, SlopeTuning, SpawnParams, UnitStats,
};
pub use terrain::{Terrain, TerrainParams};
pub use unit::{Order, OrderKind, Unit};

/// Simulation ticks per second. The server steps the sim at exactly this rate.
pub const TICK_HZ: u32 = 20;

/// Fixed timestep in seconds, derived from [`TICK_HZ`].
pub const TICK_DT: f32 = 1.0 / TICK_HZ as f32;

/// Units per side in the deathmatch mode.
pub const UNITS_PER_SIDE: usize = 20;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_dt_matches_rate() {
        assert!((TICK_DT * TICK_HZ as f32 - 1.0).abs() < 1e-6);
    }
}
