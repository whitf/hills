//! Projectiles, the per-tick event log and the match outcome.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::ids::{PlayerId, Team, UnitId};

/// Projectile ids are never reused within a match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProjectileId(pub u32);

/// A shot in flight. It flies in a straight line at
/// [`UnitStats::projectile_speed`](crate::UnitStats::projectile_speed) to
/// `aim`, where the target stood when it was fired, and on arrival hits the
/// target only if the target is still close to that point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Projectile {
    pub id: ProjectileId,
    pub owner: PlayerId,
    pub target: UnitId,
    pub pos: Vec3,
    pub aim: Vec3,
    /// Fixed at launch, elevation bonus included.
    pub damage: f32,
}

/// Something that happened during one tick, for effects and logs.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    Fired {
        unit: UnitId,
        projectile: ProjectileId,
    },
    Hit {
        projectile: ProjectileId,
        target: UnitId,
        damage: f32,
    },
    /// The target had moved away, or was already dead.
    Missed {
        projectile: ProjectileId,
    },
    Died {
        unit: UnitId,
    },
}

/// How the match stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Ongoing,
    Won(Team),
    /// Both sides lost their last units in the same tick, or time ran out
    /// with their total HP equal.
    Draw,
}
