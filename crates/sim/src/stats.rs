//! Tuning values. Every gameplay number lives here, not in the logic.
//!
//! Start values come from `docs/DESIGN.md`.

use serde::{Deserialize, Serialize};

use crate::terrain::TerrainParams;

/// Everything that tunes a match.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SimConfig {
    pub unit: UnitStats,
    pub movement: MovementTuning,
    pub spawn: SpawnParams,
    pub terrain: TerrainParams,
}

/// The single stat block shared by all units. M1 uses only `move_speed` and
/// `radius`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitStats {
    pub max_hp: f32,
    /// Damage per projectile before modifiers.
    pub base_damage: f32,
    /// Meters, on the ground plane.
    pub attack_range: f32,
    /// Seconds between shots.
    pub attack_cooldown: f32,
    /// Meters per second on flat ground.
    pub move_speed: f32,
    /// Meters per second.
    pub projectile_speed: f32,
    /// Collision radius in meters.
    pub radius: f32,
}

impl Default for UnitStats {
    fn default() -> Self {
        Self {
            max_hp: 100.0,
            base_damage: 10.0,
            attack_range: 18.0,
            attack_cooldown: 1.5,
            move_speed: 6.0,
            projectile_speed: 30.0,
            radius: 0.6,
        }
    }
}

/// Steering and group-move tuning.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MovementTuning {
    /// A unit within this distance of its target has arrived (meters).
    pub arrive_radius: f32,
    /// A moving unit this close to its target that is blocked by other units
    /// (it made less than `stall_fraction` of a full step) gives up and goes
    /// idle, so crowds settle instead of jostling forever (meters).
    pub crowd_arrive_radius: f32,
    /// See `crowd_arrive_radius`. Fraction of a full step.
    pub stall_fraction: f32,
    /// Separation passes per tick. Each pass pushes overlapping pairs apart.
    pub separation_iterations: u32,
    /// Fraction of the overlap resolved per pass (0..=1).
    pub separation_strength: f32,
    /// Group moves keep each unit's offset from the group centroid, but the
    /// group's radius is compressed to at most
    /// `group_spacing * sqrt(unit_count)` meters.
    pub group_spacing: f32,
}

impl Default for MovementTuning {
    fn default() -> Self {
        Self {
            arrive_radius: 0.1,
            crowd_arrive_radius: 2.0,
            stall_fraction: 0.25,
            separation_iterations: 2,
            separation_strength: 0.5,
            group_spacing: 2.0,
        }
    }
}

/// How the armies are laid out around their spawn centers (see
/// [`Terrain::spawn_center`](crate::Terrain::spawn_center)). Team B's layout
/// is team A's rotated 180° about the map center.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpawnParams {
    /// Spawn grid columns (along `z`); rows fill toward the map edge.
    pub columns: u32,
    /// Distance between neighboring units in the spawn grid (meters).
    pub spacing: f32,
    /// Random per-unit offset, up to this many meters on each axis.
    pub jitter: f32,
}

impl Default for SpawnParams {
    fn default() -> Self {
        Self {
            columns: 5,
            spacing: 2.5,
            jitter: 0.3,
        }
    }
}
