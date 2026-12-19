//! The game's formulas, as pure functions, so the client can show the same
//! numbers the sim uses (for example the damage multiplier on hover).

use crate::stats::{CombatTuning, SlopeTuning};

/// Speed multiplier for moving along a `grade` (rise over run along the
/// direction of travel: positive is uphill). DESIGN.md, "Slope affects
/// movement speed".
pub fn slope_speed_multiplier(grade: f32, t: &SlopeTuning) -> f32 {
    let m = 1.0 - t.uphill_penalty * grade.max(0.0) + t.downhill_bonus * (-grade).max(0.0);
    m.clamp(t.min_speed_mult, t.max_speed_mult)
}

/// Damage bonus (a fraction: `0.25` is +25%) for shooting from `dh` meters
/// above the target (negative: below). DESIGN.md, "Elevation affects damage".
pub fn elevation_bonus(dh: f32, t: &CombatTuning) -> f32 {
    (dh / t.full_bonus_height).clamp(-1.0, 1.0) * t.max_elevation_bonus
}

/// Damage of one projectile fired from `dh` meters above its target.
pub fn elevation_damage(base: f32, dh: f32, t: &CombatTuning) -> f32 {
    base * (1.0 + elevation_bonus(dh, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn slope_multiplier_values_and_clamps() {
        let t = SlopeTuning::default();
        assert!(close(slope_speed_multiplier(0.0, &t), 1.0));
        assert!(close(slope_speed_multiplier(0.2, &t), 0.7));
        assert!(close(slope_speed_multiplier(-0.2, &t), 1.1));
        // Steep uphill bottoms out, steep downhill tops out.
        assert!(close(slope_speed_multiplier(1.0, &t), t.min_speed_mult));
        assert!(close(slope_speed_multiplier(-1.0, &t), t.max_speed_mult));
    }

    #[test]
    fn elevation_damage_values_and_clamps() {
        let t = CombatTuning::default();
        assert!(close(elevation_damage(10.0, 0.0, &t), 10.0));
        assert!(close(elevation_damage(10.0, 2.0, &t), 11.25));
        assert!(close(elevation_damage(10.0, -2.0, &t), 8.75));
        assert!(close(elevation_damage(10.0, 4.0, &t), 12.5));
        assert!(close(elevation_damage(10.0, 40.0, &t), 12.5));
        assert!(close(elevation_damage(10.0, -40.0, &t), 7.5));
    }
}
