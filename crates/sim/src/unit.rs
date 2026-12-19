//! Unit state.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::ids::{PlayerId, UnitId};
use crate::stats::UnitStats;

/// What a unit is currently trying to do.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Order {
    /// Stand still, but shoot the nearest enemy in range. Doesn't chase.
    Idle,
    /// Walk to this ground-plane point, ignoring enemies.
    MoveTo(Vec2),
    /// Chase this enemy until it is in range, then shoot it. Goes idle when
    /// the target dies.
    Attack(UnitId),
    /// Walk to this point, but stop to shoot any enemy in range on the way.
    AttackMove(Vec2),
    /// Like `Idle`, and stays that way: never walks.
    Hold,
}

/// The kind of an [`Order`], without its data. Snapshots carry it so the
/// client can show what units are doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderKind {
    Idle,
    Move,
    Attack,
    AttackMove,
    Hold,
}

impl Order {
    pub fn kind(&self) -> OrderKind {
        match self {
            Order::Idle => OrderKind::Idle,
            Order::MoveTo(_) => OrderKind::Move,
            Order::Attack(_) => OrderKind::Attack,
            Order::AttackMove(_) => OrderKind::AttackMove,
            Order::Hold => OrderKind::Hold,
        }
    }
}

/// One unit. Its height is always `terrain.height_at(pos)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unit {
    pub id: UnitId,
    pub owner: PlayerId,
    /// Ground-plane position `(x, z)` in meters.
    pub pos: Vec2,
    /// Heading in radians, in `(-π, π]`: the unit faces
    /// `(cos facing, sin facing)` on the `(x, z)` plane. Moving units face
    /// where they walk, firing units face their target, and idle units keep
    /// their last facing.
    pub facing: f32,
    pub order: Order,
    pub hp: f32,
    /// Seconds until the unit can fire again. Counts down every tick,
    /// moving or not.
    pub cooldown: f32,
    /// Waypoints still to walk, the last one the (possibly adjusted) goal.
    pub path: Vec<Vec2>,
    /// The goal `path` was planned for; `None` means plan again.
    pub path_goal: Option<Vec2>,
    /// Ticks in a row the unit walked without getting closer to its next
    /// waypoint. Enough of them and it plans again.
    pub stalled: u32,
}

impl Unit {
    /// Gives the unit a new order and forgets its path.
    pub fn set_order(&mut self, order: Order) {
        self.order = order;
        self.path.clear();
        self.path_goal = None;
        self.stalled = 0;
    }

    /// An idle unit at full health, ready to fire.
    pub fn new(id: UnitId, owner: PlayerId, pos: Vec2, facing: f32, stats: &UnitStats) -> Self {
        Self {
            id,
            owner,
            pos,
            facing,
            order: Order::Idle,
            hp: stats.max_hp,
            cooldown: 0.0,
            path: Vec::new(),
            path_goal: None,
            stalled: 0,
        }
    }
}

/// The ground-plane direction for a heading. See [`Unit::facing`].
pub fn facing_dir(facing: f32) -> Vec2 {
    Vec2::from_angle(facing)
}

/// The heading of a ground-plane direction. See [`Unit::facing`].
pub fn facing_of(dir: Vec2) -> f32 {
    dir.y.atan2(dir.x)
}

/// Wraps an angle into `(-π, π]`.
pub fn wrap_angle(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let w = (a + PI).rem_euclid(TAU) - PI;
    if w <= -PI { w + TAU } else { w }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn facing_round_trip() {
        for a in [-3.0f32, -1.0, 0.0, 0.5, 2.0, 3.1] {
            assert!((facing_of(facing_dir(a)) - a).abs() < 1e-5);
        }
        assert!(facing_of(Vec2::X).abs() < 1e-6);
        assert!((facing_of(Vec2::Y) - PI / 2.0).abs() < 1e-6);
    }

    #[test]
    fn wrap_angle_range() {
        assert!((wrap_angle(PI) - PI).abs() < 1e-6);
        assert!((wrap_angle(-PI) - PI).abs() < 1e-6);
        assert!((wrap_angle(3.0 * PI / 2.0) + PI / 2.0).abs() < 1e-5);
        assert!(wrap_angle(4.0 * PI).abs() < 1e-5);
    }
}
