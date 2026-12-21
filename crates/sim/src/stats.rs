//! Tuning values. Every gameplay number lives here, not in the logic.
//!
//! Start values come from `docs/DESIGN.md`.

use serde::{Deserialize, Serialize};

use crate::map::MapParams;
use crate::terrain::TerrainParams;

/// Everything that tunes a match.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SimConfig {
    pub unit: UnitStats,
    pub movement: MovementTuning,
    pub slope: SlopeTuning,
    pub combat: CombatTuning,
    pub spawn: SpawnParams,
    pub terrain: TerrainParams,
    pub map: MapParams,
    pub limits: MatchLimits,
}

/// What ends a match besides a wipe-out (DESIGN.md, "Deathmatch").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MatchLimits {
    /// Seconds a match may last. When they are up, the side with more
    /// total HP wins, and equal HP is a draw. 0: no limit.
    pub time_limit: f32,
}

impl Default for MatchLimits {
    fn default() -> Self {
        Self { time_limit: 480.0 }
    }
}

impl MatchLimits {
    /// The time limit in ticks, if there is one.
    pub fn time_limit_ticks(&self) -> Option<u32> {
        let ticks = (self.time_limit * crate::TICK_HZ as f32).round() as u32;
        (ticks > 0).then_some(ticks)
    }
}

/// The single stat block shared by all units.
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
    /// Speed multiplier in shallow water, on top of the slope multiplier.
    pub shallow_speed_mult: f32,
    /// A waypoint before the last counts as reached this close (meters).
    pub waypoint_radius: f32,
    /// A chasing unit plans again when its target has moved this far from
    /// where its path leads (meters).
    pub repath_distance: f32,
    /// A walking unit that hasn't got closer to its next waypoint for this
    /// many ticks plans again.
    pub stuck_ticks: u32,
    /// Paths each player's units may plan per tick. Others wait a tick (or
    /// keep their old path), which bounds the cost of a big group order.
    pub path_budget: u32,
    /// Units starting and ending this close to a path planned earlier in
    /// the same tick join it rather than plan their own (meters).
    pub path_share_radius: f32,
    /// Weight on the A* heuristic. 1 finds the fastest path; more explores
    /// less but may settle for a slower one, at most this many times
    /// slower.
    pub path_heuristic_weight: f32,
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
            shallow_speed_mult: 0.5,
            waypoint_radius: 0.5,
            repath_distance: 3.0,
            stuck_ticks: 40,
            path_budget: 10,
            path_share_radius: 15.0,
            path_heuristic_weight: 1.25,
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

/// How slope changes movement speed (DESIGN.md, "Slope affects movement
/// speed"). See [`rules::slope_speed_multiplier`](crate::rules::slope_speed_multiplier).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlopeTuning {
    /// Speed lost per unit of uphill grade (rise over run).
    pub uphill_penalty: f32,
    /// Speed gained per unit of downhill grade.
    pub downhill_bonus: f32,
    pub min_speed_mult: f32,
    pub max_speed_mult: f32,
}

impl Default for SlopeTuning {
    fn default() -> Self {
        Self {
            uphill_penalty: 1.5,
            downhill_bonus: 0.5,
            min_speed_mult: 0.4,
            max_speed_mult: 1.25,
        }
    }
}

/// Projectile and damage tuning (DESIGN.md, "Elevation affects damage").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CombatTuning {
    /// A projectile hits if, when it lands, its target's center is within
    /// `unit.radius + hit_slack` meters of the aim point (on the ground
    /// plane). Otherwise it misses.
    pub hit_slack: f32,
    /// Height advantage (meters) that earns the full elevation bonus.
    pub full_bonus_height: f32,
    /// Largest damage bonus (and penalty) from elevation, as a fraction.
    pub max_elevation_bonus: f32,
    /// Projectiles launch this high above the shooter's feet (meters).
    pub muzzle_height: f32,
    /// ...and aim this high above the target's feet (meters).
    pub aim_height: f32,
}

impl Default for CombatTuning {
    fn default() -> Self {
        Self {
            hit_slack: 0.4,
            full_bonus_height: 4.0,
            max_elevation_bonus: 0.25,
            muzzle_height: 1.2,
            aim_height: 0.9,
        }
    }
}

impl SimConfig {
    /// Checks the values the sim divides by or clamps with. Terrain and
    /// spawn values are checked where they are used.
    pub fn validate(&self) -> Result<(), String> {
        let u = &self.unit;
        let positive = [
            ("unit.max_hp", u.max_hp),
            ("unit.attack_range", u.attack_range),
            ("unit.attack_cooldown", u.attack_cooldown),
            ("unit.move_speed", u.move_speed),
            ("unit.projectile_speed", u.projectile_speed),
            ("unit.radius", u.radius),
            ("combat.full_bonus_height", self.combat.full_bonus_height),
            ("slope.min_speed_mult", self.slope.min_speed_mult),
            ("slope.max_speed_mult", self.slope.max_speed_mult),
            (
                "movement.shallow_speed_mult",
                self.movement.shallow_speed_mult,
            ),
            ("movement.waypoint_radius", self.movement.waypoint_radius),
            ("movement.repath_distance", self.movement.repath_distance),
            (
                "movement.path_heuristic_weight",
                self.movement.path_heuristic_weight,
            ),
        ];
        for (name, v) in positive {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("{name} must be positive, got {v}"));
            }
        }
        let non_negative = [
            ("unit.base_damage", u.base_damage),
            ("slope.uphill_penalty", self.slope.uphill_penalty),
            ("slope.downhill_bonus", self.slope.downhill_bonus),
            ("combat.hit_slack", self.combat.hit_slack),
            (
                "combat.max_elevation_bonus",
                self.combat.max_elevation_bonus,
            ),
            ("limits.time_limit", self.limits.time_limit),
            ("combat.muzzle_height", self.combat.muzzle_height),
            ("combat.aim_height", self.combat.aim_height),
        ];
        for (name, v) in non_negative {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!("{name} must not be negative, got {v}"));
            }
        }
        if self.slope.max_speed_mult < self.slope.min_speed_mult {
            return Err("slope.max_speed_mult must be at least min_speed_mult".into());
        }
        if self.combat.max_elevation_bonus >= 1.0 {
            return Err("combat.max_elevation_bonus must be below 1".into());
        }
        self.map.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert_eq!(SimConfig::default().validate(), Ok(()));
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut c = SimConfig::default();
        c.unit.move_speed = 0.0;
        assert!(c.validate().is_err());
        let mut c = SimConfig::default();
        c.slope.max_speed_mult = 0.1;
        assert!(c.validate().is_err());
        let mut c = SimConfig::default();
        c.combat.hit_slack = f32::NAN;
        assert!(c.validate().is_err());
    }
}
