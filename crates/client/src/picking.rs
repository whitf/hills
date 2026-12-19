//! Turning the cursor into a ground point or a unit.

use glam::{Vec2, Vec3};
use hills_sim::{Terrain, UnitId};

use crate::camera::Projector;

/// Picking tuning.
#[derive(Clone, Debug)]
pub struct PickParams {
    /// Ray-march step (meters).
    pub march_step: f32,
    /// Give up after this many meters.
    pub max_distance: f32,
    pub bisect_iterations: u32,
    /// Click radius around a unit, in meters (larger than its collision
    /// radius so units are easy to click).
    pub unit_radius: f32,
    /// Minimum click radius on screen (physical pixels).
    pub min_unit_radius_px: f32,
    /// Height of a unit's pick center above the ground (meters).
    pub unit_center_height: f32,
}

impl Default for PickParams {
    fn default() -> Self {
        Self {
            march_step: 0.5,
            max_distance: 3000.0,
            bisect_iterations: 24,
            unit_radius: 1.0,
            min_unit_radius_px: 8.0,
            unit_center_height: 0.6,
        }
    }
}

/// The first point where the ray dips below the terrain, if it hits the map.
pub fn pick_ground(
    terrain: &Terrain,
    origin: Vec3,
    dir: Vec3,
    params: &PickParams,
) -> Option<Vec3> {
    let above = |t: f32| {
        let p = origin + dir * t;
        p.y - terrain.height_at(Vec2::new(p.x, p.z))
    };
    if above(0.0) <= 0.0 {
        return None;
    }
    let mut lo = 0.0;
    let mut t = 0.0;
    while t < params.max_distance {
        t += params.march_step;
        if above(t) <= 0.0 {
            let mut hi = t;
            for _ in 0..params.bisect_iterations {
                let mid = 0.5 * (lo + hi);
                if above(mid) > 0.0 { lo = mid } else { hi = mid }
            }
            let p = origin + dir * hi;
            let ground = Vec2::new(p.x, p.z);
            return terrain
                .contains(ground)
                .then(|| terrain.surface_point(ground));
        }
        lo = t;
    }
    None
}

/// A unit's pick center in world space.
pub fn unit_center(terrain: &Terrain, pos: Vec2, params: &PickParams) -> Vec3 {
    terrain.surface_point(pos) + Vec3::Y * params.unit_center_height
}

/// The unit nearest the cursor on screen, within its projected pick radius.
pub fn pick_unit(
    proj: &Projector,
    terrain: &Terrain,
    cursor: Vec2,
    units: impl IntoIterator<Item = (UnitId, Vec2)>,
    params: &PickParams,
) -> Option<UnitId> {
    let mut best: Option<(f32, UnitId)> = None;
    for (id, pos) in units {
        let center = unit_center(terrain, pos, params);
        let Some(c) = proj.world_to_screen(center) else {
            continue;
        };
        // Projected radius: offset the center sideways (screen-right is +x).
        let edge = proj
            .world_to_screen(center + Vec3::X * params.unit_radius)
            .map_or(0.0, |e| e.distance(c));
        let radius = edge.max(params.min_unit_radius_px);
        let d = c.distance(cursor);
        if d <= radius && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, id));
        }
    }
    best.map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{CameraParams, RtsCamera};

    fn cam(terrain: &Terrain) -> Projector {
        let c = RtsCamera::new(
            CameraParams::default(),
            Vec2::new(32.0, 32.0),
            40.0,
            terrain,
        );
        Projector::new(&c, Vec2::new(1280.0, 720.0))
    }

    #[test]
    fn ground_pick_round_trips_through_the_screen() {
        let terrain = Terrain::from_fn(64, 1.0, |p| (p.x * 0.2).sin() * 3.0 + p.y * 0.1);
        let proj = cam(&terrain);
        let params = PickParams::default();
        for g in [
            Vec2::new(32.0, 32.0),
            Vec2::new(20.0, 40.0),
            Vec2::new(45.0, 25.0),
        ] {
            let world = terrain.surface_point(g);
            let px = proj.world_to_screen(world).unwrap();
            let (o, d) = proj.ray(px);
            let hit = pick_ground(&terrain, o, d, &params).expect("missed");
            assert!((hit - world).length() < 0.05, "{hit} vs {world}");
        }
    }

    #[test]
    fn ground_pick_misses_off_the_map() {
        let terrain = Terrain::flat(64, 1.0, 0.0);
        let proj = cam(&terrain);
        // Straight up from the top of the screen is sky.
        let (o, _) = proj.ray(Vec2::new(640.0, 0.0));
        assert_eq!(
            pick_ground(&terrain, o, Vec3::Y, &PickParams::default()),
            None
        );
        // A ray that lands outside the map.
        let far = terrain.surface_point(Vec2::new(32.0, 32.0)) + Vec3::new(500.0, 0.0, 0.0);
        let (o, _) = proj.ray(Vec2::ZERO);
        let d = (far - o).normalize();
        assert_eq!(pick_ground(&terrain, o, d, &PickParams::default()), None);
    }

    #[test]
    fn unit_pick_prefers_the_nearest_on_screen() {
        let terrain = Terrain::flat(64, 1.0, 0.0);
        let proj = cam(&terrain);
        let params = PickParams::default();
        let a = (UnitId::new(0, 0), Vec2::new(30.0, 32.0));
        let b = (UnitId::new(1, 0), Vec2::new(31.5, 32.0));
        let far = (UnitId::new(2, 0), Vec2::new(50.0, 20.0));
        let units = [a, b, far];
        let at = |p: Vec2| {
            proj.world_to_screen(unit_center(&terrain, p, &params))
                .unwrap()
        };
        assert_eq!(
            pick_unit(&proj, &terrain, at(a.1), units, &params),
            Some(a.0)
        );
        assert_eq!(
            pick_unit(
                &proj,
                &terrain,
                at(b.1) + Vec2::new(2.0, 0.0),
                units,
                &params
            ),
            Some(b.0)
        );
        assert_eq!(
            pick_unit(&proj, &terrain, Vec2::new(5.0, 5.0), units, &params),
            None
        );
    }
}
