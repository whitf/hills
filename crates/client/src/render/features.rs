//! Where the map's features stand, as mesh instances.
//!
//! Features never move, so the instances are built once from the client's
//! rebuilt [`Map`]. Each model is scaled from the footprint it was built to
//! ([`MeshKind::footprint`]) to the feature's real shape, so what you see
//! is what the sim blocks.
//!
//! Everything stands upright. A feature sits at the lowest ground under its
//! footprint, so on a slope its uphill side is buried instead of its
//! downhill side floating.

use glam::{Mat4, Vec2, Vec3};
use hills_sim::{Feature, FeatureKind, Map, Shape, Terrain};

use super::mesh::{MeshInstance, MeshKind};

/// Trees sink this far (times their scale) so the trunk meets sloped ground.
const TREE_SINK: f32 = 0.15;

/// A stable pseudo-random number in `0..1` from a position, the same for a
/// feature and its mirror image (it only uses `|x|` and `|z|`).
fn hash01(p: Vec2, salt: u32) -> f32 {
    let mut h =
        p.x.abs().to_bits() ^ p.y.abs().to_bits().rotate_left(16) ^ salt.wrapping_mul(0x9e37_79b9);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// The lowest terrain height at the corners and center of a box.
fn lowest_ground(terrain: &Terrain, center: Vec2, half: Vec2, angle: f32) -> f32 {
    let u = Vec2::from_angle(angle);
    let v = u.perp();
    [
        (0.0, 0.0),
        (1.0, 1.0),
        (1.0, -1.0),
        (-1.0, 1.0),
        (-1.0, -1.0),
    ]
    .into_iter()
    .map(|(a, b)| terrain.height_at(center + u * (a * half.x) + v * (b * half.y)))
    .fold(f32::INFINITY, f32::min)
}

/// The mesh and model matrix for one feature.
pub fn place(terrain: &Terrain, feature: &Feature) -> (MeshKind, Mat4) {
    match (feature.kind, feature.shape) {
        (FeatureKind::Tree, shape) => {
            let center = shape.center();
            let radius = shape.bounding_radius();
            let kind = if hash01(center, 1) < 0.55 {
                MeshKind::TreeA
            } else {
                MeshKind::TreeB
            };
            // Model footprint: a blocking circle of radius 1.
            let scale = radius / (kind.footprint().x * 0.5);
            let turn = hash01(center, 2) * std::f32::consts::TAU;
            let ground = terrain.surface_point(center) - Vec3::Y * (TREE_SINK * scale);
            (
                kind,
                Mat4::from_translation(ground)
                    * Mat4::from_rotation_y(turn)
                    * Mat4::from_scale(Vec3::splat(scale)),
            )
        }
        (kind, shape) => {
            let (center, half, angle) = match shape {
                Shape::Box {
                    center,
                    half,
                    angle,
                } => (center, half, angle),
                // Not generated today; draw it as a square.
                Shape::Circle { center, radius } => (center, Vec2::splat(radius), 0.0),
            };
            let mesh = match kind {
                FeatureKind::House => MeshKind::House,
                FeatureKind::Tower => MeshKind::Tower,
                _ => MeshKind::RuinWall,
            };
            let fp = mesh.footprint();
            // A ruin piece crumbles toward one end: flip some of them.
            let flip = if mesh == MeshKind::RuinWall && hash01(center, 3) < 0.5 {
                std::f32::consts::PI
            } else {
                0.0
            };
            let y = lowest_ground(terrain, center, half, angle);
            (
                mesh,
                Mat4::from_translation(Vec3::new(center.x, y, center.y))
                    // The box's local x turns from world x toward world z,
                    // like a unit's facing.
                    * Mat4::from_rotation_y(-angle + flip)
                    * Mat4::from_scale(Vec3::new(2.0 * half.x / fp.x, 1.0, 2.0 * half.y / fp.y)),
            )
        }
    }
}

/// Every feature's instance, grouped by mesh (indexed like
/// [`MeshKind::ALL`]).
pub fn instances(map: &Map) -> Vec<Vec<MeshInstance>> {
    let mut out = vec![Vec::new(); MeshKind::ALL.len()];
    for feature in map.features() {
        let (kind, model) = place(map.terrain(), feature);
        out[kind.index()].push(MeshInstance::feature(model));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hills_sim::SimConfig;

    fn map() -> Map {
        let config = SimConfig::default();
        Map::generate(3, &config.terrain, &config.map)
    }

    #[test]
    fn every_feature_gets_an_instance_at_its_center() {
        let map = map();
        let placed = instances(&map);
        assert_eq!(
            placed.iter().map(Vec::len).sum::<usize>(),
            map.features().len()
        );
        assert!(placed[MeshKind::Unit.index()].is_empty());
        for f in map.features() {
            let (_, m) = place(map.terrain(), f);
            let at = m.transform_point3(Vec3::ZERO);
            let c = f.shape.center();
            assert!((Vec2::new(at.x, at.z) - c).length() < 1e-4);
            // On the ground or sunk a little into it, never floating.
            let ground = map.terrain().height_at(c);
            assert!(at.y <= ground + 1e-4 && at.y > ground - 2.0, "{f:?}");
        }
    }

    #[test]
    fn boxes_are_scaled_and_turned_to_their_shape() {
        let map = map();
        let mut boxes = 0;
        for f in map.features() {
            let Shape::Box {
                center,
                half,
                angle,
            } = f.shape
            else {
                continue;
            };
            boxes += 1;
            let (kind, m) = place(map.terrain(), f);
            let fp = kind.footprint();
            // The model's +x/+z footprint corner lands on a corner of the
            // sim's box (either end: ruin pieces may be flipped).
            let corner = m.transform_point3(Vec3::new(fp.x / 2.0, 0.0, fp.y / 2.0));
            let local = Vec2::new(corner.x, corner.z) - center;
            let u = Vec2::from_angle(angle);
            let (along, across) = (local.dot(u), local.dot(u.perp()));
            assert!((along.abs() - half.x).abs() < 1e-3, "{f:?}: {along}");
            assert!((across.abs() - half.y).abs() < 1e-3, "{f:?}: {across}");
            assert_eq!(along.signum(), across.signum(), "a flip is a half turn");
        }
        assert!(boxes > 0);
    }

    #[test]
    fn mirrored_trees_match() {
        let map = map();
        for f in map.features() {
            let mirrored = Feature {
                kind: f.kind,
                shape: f.shape.rotated_half_turn(),
            };
            assert_eq!(place(map.terrain(), f).0, place(map.terrain(), &mirrored).0);
        }
    }
}
