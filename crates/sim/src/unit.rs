//! Unit state.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::ids::{PlayerId, UnitId};

/// What a unit is currently trying to do.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Order {
    Idle,
    /// Walk to this ground-plane point.
    MoveTo(Vec2),
}

/// One unit. Its height is always `terrain.height_at(pos)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unit {
    pub id: UnitId,
    pub owner: PlayerId,
    /// Ground-plane position `(x, z)` in meters.
    pub pos: Vec2,
    /// Heading in radians, in `(-π, π]`: the unit faces
    /// `(cos facing, sin facing)` on the `(x, z)` plane. It is the heading of
    /// the last non-zero move velocity, so idle units keep their last facing.
    pub facing: f32,
    pub order: Order,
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
