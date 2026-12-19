//! The heightmap.
//!
//! A regular grid of `(size_cells + 1)²` height samples covering
//! `[-e/2, e/2]²` on the ground plane `(x, z)`, where `e = size_cells ·
//! cell_size`. The world origin is the map center, so the map's 180°
//! rotation is `p → -p`, which is exact in floating point. Heights between
//! samples are bilinear.

use glam::{Vec2, Vec3};
use noise::{Fbm, MultiFractal, NoiseFn, Perlin};
use serde::{Deserialize, Serialize};

use crate::ids::Team;

/// Inputs to [`Terrain::generate_rolling_hills`]. Sent to clients so they
/// can regenerate the same terrain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainParams {
    /// Cells per side. The map is `size_cells · cell_size` meters square.
    pub size_cells: u32,
    /// Meters per cell.
    pub cell_size: f32,
    /// Heights are rescaled to span exactly `0..=max_height` meters.
    pub max_height: f32,
    /// Height of the low ridge running north–south through the map center,
    /// before rescaling (meters).
    pub ridge_height: f32,
    /// Gaussian half-width of the ridge (meters).
    pub ridge_width: f32,
    /// fBm amplitude before rescaling (meters).
    pub noise_amplitude: f32,
    /// fBm base frequency (cycles per meter).
    pub noise_frequency: f32,
    pub noise_octaves: u32,
    /// Distance from the west map edge to team A's spawn center (meters).
    /// Team B's is the same distance from the east edge.
    pub spawn_inset: f32,
    /// Noise is damped within this radius of each spawn center, fading back
    /// to full strength by twice the radius (meters).
    pub spawn_flat_radius: f32,
    /// Noise strength left at the spawn centers (0 = flat, 1 = no damping).
    pub spawn_noise_scale: f32,
}

impl Default for TerrainParams {
    fn default() -> Self {
        Self {
            size_cells: 256,
            cell_size: 1.0,
            max_height: 20.0,
            ridge_height: 6.0,
            ridge_width: 40.0,
            noise_amplitude: 8.0,
            noise_frequency: 1.0 / 80.0,
            noise_octaves: 4,
            spawn_inset: 36.0,
            spawn_flat_radius: 14.0,
            spawn_noise_scale: 0.2,
        }
    }
}

impl TerrainParams {
    /// Map side length in meters.
    pub fn extent(&self) -> f32 {
        self.size_cells as f32 * self.cell_size
    }

    /// The map center: the world origin.
    pub fn center(&self) -> Vec2 {
        Vec2::ZERO
    }

    /// Where a team's army spawns. Team B's center is team A's rotated 180°
    /// about the map center.
    pub fn spawn_center(&self, team: Team) -> Vec2 {
        let a = Vec2::new(self.spawn_inset - self.extent() * 0.5, 0.0);
        match team {
            Team::A => a,
            Team::B => rotate_half_turn(a),
        }
    }
}

/// `-p`: the point's image under the map's 180° rotation about the center.
pub fn rotate_half_turn(p: Vec2) -> Vec2 {
    -p
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terrain {
    /// Cells per side; there are `size_cells + 1` samples per side.
    pub size_cells: u32,
    /// Meters per cell.
    pub cell_size: f32,
    /// Row-major samples, `heights[z * (size_cells + 1) + x]`. Sample
    /// `(x, z)` sits at `(x, z) · cell_size - extent / 2`.
    heights: Vec<f32>,
    /// Whether every sample equals its 180° image. Then lookups evaluate a
    /// point and its image identically (see [`Terrain::height_at`]).
    symmetric: bool,
}

impl Terrain {
    /// A flat terrain at height `h`.
    pub fn flat(size_cells: u32, cell_size: f32, h: f32) -> Self {
        let n = (size_cells as usize + 1).pow(2);
        Self::from_samples(size_cells, cell_size, vec![h; n])
    }

    /// Builds a terrain from row-major samples (see [`Terrain::sample`]).
    pub fn from_samples(size_cells: u32, cell_size: f32, heights: Vec<f32>) -> Self {
        assert_eq!(heights.len(), (size_cells as usize + 1).pow(2));
        assert!(size_cells > 0 && cell_size > 0.0);
        let len = heights.len();
        let symmetric = (0..len / 2).all(|k| heights[k] == heights[len - 1 - k]);
        Self {
            size_cells,
            cell_size,
            heights,
            symmetric,
        }
    }

    /// The row-major height samples.
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// Whether the terrain has exact 180° symmetry.
    pub fn is_symmetric(&self) -> bool {
        self.symmetric
    }

    /// Builds a terrain from a height function sampled at each grid point.
    pub fn from_fn(size_cells: u32, cell_size: f32, f: impl Fn(Vec2) -> f32) -> Self {
        let side = size_cells as usize + 1;
        let half = size_cells as f32 * cell_size * 0.5;
        let mut heights = Vec::with_capacity(side * side);
        for z in 0..side {
            for x in 0..side {
                heights.push(f(Vec2::new(x as f32, z as f32) * cell_size - half));
            }
        }
        Self::from_samples(size_cells, cell_size, heights)
    }

    /// The ground position of grid sample `(x, z)`.
    pub fn sample_pos(&self, x: usize, z: usize) -> Vec2 {
        Vec2::new(x as f32, z as f32) * self.cell_size - self.extent() * 0.5
    }

    /// Generates gently rolling hills: a low central ridge plus fBm Perlin
    /// noise, damped around the spawn areas, rescaled to `0..=max_height`.
    ///
    /// The result has exact 180° rotational symmetry about the map center
    /// at the grid samples: `noise` is averaged with its rotated image so the
    /// surface stays continuous, and then each sample is copied bit-for-bit
    /// to its image so no rounding can break the symmetry.
    pub fn generate_rolling_hills(seed: u64, params: &TerrainParams) -> Self {
        let noise_seed = (seed ^ (seed >> 32)) as u32;
        let fbm = Fbm::<Perlin>::new(noise_seed)
            .set_octaves(params.noise_octaves as usize)
            .set_frequency(params.noise_frequency as f64);
        let center = params.center();
        let spawns = [params.spawn_center(Team::A), params.spawn_center(Team::B)];
        let noise_at = |p: Vec2| fbm.get([p.x as f64, p.y as f64]) as f32;

        let mut terrain = Self::from_fn(params.size_cells, params.cell_size, |p| {
            let q = rotate_half_turn(p);
            let n = 0.5 * (noise_at(p) + noise_at(q));
            let dx = (p.x - center.x) / params.ridge_width;
            let ridge = params.ridge_height * (-dx * dx).exp();
            let spawn_dist = spawns
                .iter()
                .map(|s| s.distance(p))
                .fold(f32::INFINITY, f32::min);
            let r = params.spawn_flat_radius;
            let damp = params.spawn_noise_scale
                + (1.0 - params.spawn_noise_scale) * smoothstep(r, 2.0 * r, spawn_dist);
            ridge + params.noise_amplitude * n * damp
        });

        // Make the symmetry exact: sample k's image is sample len-1-k.
        let len = terrain.heights.len();
        for k in 0..len / 2 {
            terrain.heights[len - 1 - k] = terrain.heights[k];
        }

        // Rescale to 0..=max_height. Affine, so symmetry is preserved.
        let (lo, hi) = terrain
            .heights
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &h| {
                (lo.min(h), hi.max(h))
            });
        let scale = if hi > lo {
            params.max_height / (hi - lo)
        } else {
            0.0
        };
        for h in &mut terrain.heights {
            *h = (*h - lo) * scale;
        }
        terrain.symmetric = true;
        terrain
    }

    /// Samples per side.
    pub fn side(&self) -> usize {
        self.size_cells as usize + 1
    }

    /// Map side length in meters.
    pub fn extent(&self) -> f32 {
        self.size_cells as f32 * self.cell_size
    }

    /// The map center: the world origin.
    pub fn center(&self) -> Vec2 {
        Vec2::ZERO
    }

    /// Half the side length: the map spans `-half..=half` on both axes.
    pub fn half_extent(&self) -> f32 {
        self.extent() * 0.5
    }

    /// `(min, max)` corners of the map on the ground plane.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        let h = self.half_extent();
        (Vec2::splat(-h), Vec2::splat(h))
    }

    pub fn contains(&self, p: Vec2) -> bool {
        let h = self.half_extent();
        (-h..=h).contains(&p.x) && (-h..=h).contains(&p.y)
    }

    /// Clamps a point into the map, keeping it at least `margin` meters from
    /// the edges. Symmetric: `clamp(-p) == -clamp(p)`.
    pub fn clamp(&self, p: Vec2, margin: f32) -> Vec2 {
        let h = self.half_extent() - margin;
        p.clamp(Vec2::splat(-h), Vec2::splat(h))
    }

    /// The height sample at grid point `(x, z)`.
    pub fn sample(&self, x: usize, z: usize) -> f32 {
        self.heights[z * self.side() + x]
    }

    /// The cell containing `p` (clamped into the map) and the fractional
    /// position within it.
    fn locate(&self, p: Vec2) -> (usize, usize, Vec2) {
        let max = self.size_cells as f32;
        let g = ((p + Vec2::splat(self.half_extent())) / self.cell_size)
            .clamp(Vec2::ZERO, Vec2::splat(max));
        // The last cell owns the far edge.
        let cx = (g.x.floor() as usize).min(self.size_cells as usize - 1);
        let cz = (g.y.floor() as usize).min(self.size_cells as usize - 1);
        (cx, cz, g - Vec2::new(cx as f32, cz as f32))
    }

    /// On a symmetric terrain, which of `p` and `-p` lookups evaluate, so
    /// both give bit-identical results: `true` means evaluate at `-p`. The
    /// choice is the same for `p` and `-p` (the canonical one has `x > 0`,
    /// or `x == 0` and `z >= 0`).
    fn flip(&self, p: Vec2) -> bool {
        self.symmetric && (p.x < 0.0 || (p.x == 0.0 && p.y < 0.0))
    }

    /// Bilinear height at `p` (clamped into the map), in meters. On a
    /// symmetric terrain, `height_at(-p) == height_at(p)` exactly.
    pub fn height_at(&self, p: Vec2) -> f32 {
        let p = if self.flip(p) { -p } else { p };
        let (x, z, t) = self.locate(p);
        let h00 = self.sample(x, z);
        let h10 = self.sample(x + 1, z);
        let h01 = self.sample(x, z + 1);
        let h11 = self.sample(x + 1, z + 1);
        let a = h00 + (h10 - h00) * t.x;
        let b = h01 + (h11 - h01) * t.x;
        a + (b - a) * t.y
    }

    /// `(∂h/∂x, ∂h/∂z)` of the bilinear surface at `p`: rise per meter. On
    /// a symmetric terrain, `gradient_at(-p) == -gradient_at(p)` exactly.
    pub fn gradient_at(&self, p: Vec2) -> Vec2 {
        if self.flip(p) {
            return -self.gradient_at_unflipped(-p);
        }
        self.gradient_at_unflipped(p)
    }

    fn gradient_at_unflipped(&self, p: Vec2) -> Vec2 {
        let (x, z, t) = self.locate(p);
        let h00 = self.sample(x, z);
        let h10 = self.sample(x + 1, z);
        let h01 = self.sample(x, z + 1);
        let h11 = self.sample(x + 1, z + 1);
        let dx = (h10 - h00) + ((h11 - h01) - (h10 - h00)) * t.y;
        let dz = (h01 - h00) + ((h11 - h10) - (h01 - h00)) * t.x;
        Vec2::new(dx, dz) / self.cell_size
    }

    /// Unit surface normal at `p` (Y-up).
    pub fn normal_at(&self, p: Vec2) -> Vec3 {
        let g = self.gradient_at(p);
        Vec3::new(-g.x, 1.0, -g.y).normalize()
    }

    /// The 3D point on the surface above `p`.
    pub fn surface_point(&self, p: Vec2) -> Vec3 {
        Vec3::new(p.x, self.height_at(p), p.y)
    }

    /// FNV-1a over the grid size, cell size and height bits. Used to check
    /// that client and server generated identical terrain.
    pub fn content_hash(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut h = OFFSET;
        let mut feed = |bytes: [u8; 4]| {
            for b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(PRIME);
            }
        };
        feed(self.size_cells.to_le_bytes());
        feed(self.cell_size.to_bits().to_le_bytes());
        for v in &self.heights {
            feed(v.to_bits().to_le_bytes());
        }
        h
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small terrain whose sample `(x, z)` is `x + 10 z`, a plane. It
    /// spans `-4..=4` m.
    fn ramp() -> Terrain {
        Terrain::from_fn(4, 2.0, |p| (p.x + 4.0) / 2.0 + 10.0 * (p.y + 4.0) / 2.0)
    }

    #[test]
    fn bilinear_at_grid_points_and_midpoints() {
        let t = Terrain::from_fn(2, 1.0, |p| (p.x * 3.0 + p.y * 7.0) * (p.x + 2.0));
        for z in 0..=2 {
            for x in 0..=2 {
                let p = t.sample_pos(x, z);
                assert_eq!(p, Vec2::new(x as f32 - 1.0, z as f32 - 1.0));
                assert_eq!(t.height_at(p), t.sample(x, z));
            }
        }
        let mid = Vec2::new(-0.5, -0.5);
        let expected = (t.sample(0, 0) + t.sample(1, 0) + t.sample(0, 1) + t.sample(1, 1)) / 4.0;
        assert!((t.height_at(mid) - expected).abs() < 1e-5);
        let edge_mid = Vec2::new(0.5, -1.0);
        assert!((t.height_at(edge_mid) - (t.sample(1, 0) + t.sample(2, 0)) / 2.0).abs() < 1e-5);
    }

    #[test]
    fn height_clamps_outside_the_map() {
        let t = ramp();
        assert_eq!(t.height_at(Vec2::new(-5.0, -5.0)), t.sample(0, 0));
        assert_eq!(t.height_at(Vec2::new(100.0, 100.0)), t.sample(4, 4));
    }

    #[test]
    fn gradient_of_known_slope() {
        let t = ramp();
        // Height rises 1 per cell in x and 10 per cell in z; cells are 2 m.
        for p in [
            Vec2::new(-3.0, -3.0),
            Vec2::new(-0.7, 2.1),
            Vec2::new(4.0, 4.0),
        ] {
            let g = t.gradient_at(p);
            assert!((g.x - 0.5).abs() < 1e-5, "{g}");
            assert!((g.y - 5.0).abs() < 1e-5, "{g}");
        }
        let n = t.normal_at(Vec2::new(3.0, 3.0));
        assert!(n.x < 0.0 && n.y > 0.0 && n.z < 0.0);
        assert!((n.length() - 1.0).abs() < 1e-5);

        let flat = Terrain::flat(4, 1.0, 3.0);
        assert_eq!(flat.gradient_at(Vec2::new(1.5, 2.5)), Vec2::ZERO);
        assert_eq!(flat.normal_at(Vec2::new(1.5, 2.5)), Vec3::Y);
    }

    #[test]
    fn bounds_and_contains() {
        let t = ramp();
        assert_eq!(t.bounds(), (Vec2::splat(-4.0), Vec2::splat(4.0)));
        assert!(t.contains(Vec2::new(-4.0, 4.0)));
        assert!(!t.contains(Vec2::new(-4.1, 0.0)));
        assert!(!t.contains(Vec2::new(0.0, 4.1)));
        assert_eq!(t.clamp(Vec2::new(-7.0, 5.0), 0.5), Vec2::new(-3.5, 3.5));
        assert_eq!(t.clamp(Vec2::new(7.0, -5.0), 0.5), Vec2::new(3.5, -3.5));
    }

    #[test]
    fn generation_is_deterministic_and_seeded() {
        let params = TerrainParams::default();
        let a = Terrain::generate_rolling_hills(7, &params);
        let b = Terrain::generate_rolling_hills(7, &params);
        let c = Terrain::generate_rolling_hills(8, &params);
        assert_eq!(a.content_hash(), b.content_hash());
        assert_ne!(a.content_hash(), c.content_hash());
    }

    #[test]
    fn generated_heights_span_the_target_range() {
        let params = TerrainParams::default();
        let t = Terrain::generate_rolling_hills(1, &params);
        assert_eq!(t.heights().len(), 257 * 257);
        let lo = t.heights().iter().copied().fold(f32::INFINITY, f32::min);
        let hi = t
            .heights()
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(lo.abs() < 1e-4, "{lo}");
        assert!((hi - params.max_height).abs() < 1e-3, "{hi}");
    }

    #[test]
    fn spawn_areas_are_flatter_than_average() {
        let params = TerrainParams::default();
        let t = Terrain::generate_rolling_hills(3, &params);
        let mean_slope = |pts: &mut dyn Iterator<Item = Vec2>| {
            let (sum, n) = pts.fold((0.0, 0), |(s, n), p| (s + t.gradient_at(p).length(), n + 1));
            sum / n as f32
        };
        let spawn = params.spawn_center(Team::A);
        let r = params.spawn_flat_radius;
        let near = mean_slope(
            &mut (0..100)
                .map(|i| spawn + Vec2::from_angle(i as f32 * 0.7) * r * (i as f32 / 100.0)),
        );
        let all = mean_slope(&mut (0..2500).map(|i| {
            Vec2::new((i % 50) as f32, (i / 50) as f32) * t.extent() / 50.0 - t.half_extent()
        }));
        assert!(near < all, "spawn slope {near} vs map {all}");
    }

    #[test]
    fn rotational_symmetry() {
        let params = TerrainParams::default();
        let t = Terrain::generate_rolling_hills(42, &params);
        assert!(t.is_symmetric());
        let side = t.side();
        for z in 0..side {
            for x in 0..side {
                assert_eq!(t.sample(x, z), t.sample(side - 1 - x, side - 1 - z));
            }
        }
        for i in 0..500 {
            let p = Vec2::new(
                (i as f32 * 37.913) % t.extent(),
                (i as f32 * 91.337) % t.extent(),
            ) - Vec2::splat(t.half_extent());
            let q = rotate_half_turn(p);
            // Exact, not approximate: lookups evaluate p and -p identically.
            assert_eq!(t.height_at(p), t.height_at(q), "{p} vs {q}");
            assert_eq!(t.gradient_at(p), -t.gradient_at(q), "{p} vs {q}");
        }
        assert_eq!(
            params.spawn_center(Team::B),
            rotate_half_turn(params.spawn_center(Team::A))
        );
        assert_eq!(params.spawn_center(Team::A), Vec2::new(-92.0, 0.0));
    }

    #[test]
    fn asymmetric_terrain_is_not_flipped() {
        let t = ramp();
        assert!(!t.is_symmetric());
        assert!(Terrain::flat(4, 1.0, 2.0).is_symmetric());
        // Lookups on the negative side use the real samples.
        assert_eq!(t.height_at(Vec2::new(-4.0, -4.0)), 0.0);
        assert_eq!(t.height_at(Vec2::new(4.0, 4.0)), 44.0);
    }

    #[test]
    fn hash_covers_layout() {
        let a = Terrain::flat(4, 1.0, 0.0);
        let b = Terrain::flat(4, 2.0, 0.0);
        assert_ne!(a.content_hash(), b.content_hash());
    }
}
