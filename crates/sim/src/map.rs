//! The map: terrain plus features (trees, ruins, buildings) and water, and
//! the per-cell ground grid that movement and pathing read.
//!
//! Generation is seeded and has exact 180° rotational symmetry: features
//! are placed in the western half and copied to their rotated images, the
//! river is carved before the terrain's samples are made symmetric, and the
//! ground grid is copied cell for cell to its image. See M3 decisions 2–3
//! in `docs/plans/M3-map-content.md`.

use glam::Vec2;
use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

use crate::ids::Team;
use crate::terrain::{Terrain, TerrainParams, rotate_half_turn};

/// Inputs to [`Map::generate`] besides the terrain. Sent to clients so they
/// can regenerate the same map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapParams {
    /// Height of the water surface (meters). Land is rescaled to start at
    /// 0, so only the carved river is below it.
    pub water_level: f32,
    /// Water deeper than this blocks movement; shallower water slows it
    /// (meters).
    pub deep_depth: f32,
    /// River bed depth below the water surface, away from fords (meters).
    pub river_depth: f32,
    /// Bed depth at the middle of a ford (meters). Below `deep_depth`.
    pub ford_depth: f32,
    /// Half-width of the flat river bed (meters).
    pub river_half_width: f32,
    /// Width of the bank that blends the bed into the land (meters).
    pub bank_width: f32,
    /// Height of the top of the bank above the water (meters). Beyond the
    /// bank the ground starts from here.
    pub bank_height: f32,
    /// Width of the valley floor on each side, beyond the bank (meters):
    /// the ground eases from the bank top up to the natural terrain over
    /// this distance, so the river runs through a broad, gentle valley and
    /// not a canyon. 0 gives the old steep banks.
    pub valley_width: f32,
    /// The river's centerline is `x = amplitude · sin(2π z / wavelength)`.
    pub river_amplitude: f32,
    pub river_wavelength: f32,
    /// Fords, spaced evenly along the river. An odd count puts one at the
    /// map center.
    pub fords: u32,
    /// Half-length of a ford along the river (meters).
    pub ford_half_length: f32,
    /// Tree clumps per half of the map.
    pub tree_clumps: u32,
    /// Trees per clump, inclusive range.
    pub trees_per_clump: (u32, u32),
    /// Trees are scattered within this radius of the clump center (meters).
    pub clump_radius: f32,
    /// Tree trunk-and-canopy footprint radius, inclusive range (meters).
    pub tree_radius: (f32, f32),
    /// Ruins per half. Each is two or three low wall segments on the sides
    /// of a square.
    pub ruins: u32,
    /// Side length of a ruin's square, inclusive range (meters).
    pub ruin_size: (f32, f32),
    /// Wall thickness (meters).
    pub wall_thickness: f32,
    /// Houses per half; footprint `house_size` (meters, full extents).
    pub houses: u32,
    pub house_size: Vec2,
    /// Towers per half; footprint `tower_size` (meters, full extents).
    pub towers: u32,
    pub tower_size: Vec2,
    /// A building's footprint may not span more height than this (meters).
    pub building_max_rise: f32,
    /// Free space kept between features (meters), so units can pass.
    pub feature_gap: f32,
    /// No features within this distance of a spawn center (meters).
    pub spawn_clear_radius: f32,
    /// No features within this distance of the map edge (meters).
    pub edge_margin: f32,
    /// Features keep this much ground clearance above the water (meters).
    pub dry_margin: f32,
}

impl Default for MapParams {
    fn default() -> Self {
        Self {
            water_level: 0.0,
            deep_depth: 0.8,
            river_depth: 1.6,
            ford_depth: 0.4,
            river_half_width: 5.0,
            bank_width: 7.0,
            bank_height: 0.5,
            valley_width: 60.0,
            river_amplitude: 14.0,
            river_wavelength: 180.0,
            fords: 3,
            ford_half_length: 7.0,
            tree_clumps: 6,
            trees_per_clump: (5, 10),
            clump_radius: 7.0,
            tree_radius: (0.8, 1.4),
            ruins: 3,
            ruin_size: (6.0, 10.0),
            wall_thickness: 0.7,
            houses: 2,
            house_size: Vec2::new(8.0, 6.0),
            towers: 1,
            tower_size: Vec2::new(5.0, 5.0),
            building_max_rise: 1.5,
            feature_gap: 4.0,
            spawn_clear_radius: 30.0,
            edge_margin: 6.0,
            dry_margin: 0.5,
        }
    }
}

impl MapParams {
    /// Checks that the values make sense.
    pub fn validate(&self) -> Result<(), String> {
        let positive = [
            ("map.deep_depth", self.deep_depth),
            ("map.river_depth", self.river_depth),
            ("map.ford_depth", self.ford_depth),
            ("map.river_half_width", self.river_half_width),
            ("map.bank_width", self.bank_width),
            ("map.river_wavelength", self.river_wavelength),
            ("map.ford_half_length", self.ford_half_length),
            ("map.clump_radius", self.clump_radius),
            ("map.tree_radius.0", self.tree_radius.0),
            ("map.ruin_size.0", self.ruin_size.0),
            ("map.wall_thickness", self.wall_thickness),
            ("map.house_size.x", self.house_size.x),
            ("map.house_size.y", self.house_size.y),
            ("map.tower_size.x", self.tower_size.x),
            ("map.tower_size.y", self.tower_size.y),
        ];
        for (name, v) in positive {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("{name} must be positive, got {v}"));
            }
        }
        let finite = [
            ("map.water_level", self.water_level),
            ("map.bank_height", self.bank_height),
            ("map.valley_width", self.valley_width),
            ("map.river_amplitude", self.river_amplitude),
            ("map.building_max_rise", self.building_max_rise),
            ("map.feature_gap", self.feature_gap),
            ("map.spawn_clear_radius", self.spawn_clear_radius),
            ("map.edge_margin", self.edge_margin),
            ("map.dry_margin", self.dry_margin),
        ];
        for (name, v) in finite {
            if !v.is_finite() {
                return Err(format!("{name} must be finite, got {v}"));
            }
        }
        if self.bank_height < 0.0 || self.valley_width < 0.0 {
            return Err("map.bank_height and map.valley_width can't be negative".into());
        }
        if self.ford_depth >= self.deep_depth {
            return Err("map.ford_depth must be below deep_depth, or fords block".into());
        }
        if self.trees_per_clump.0 > self.trees_per_clump.1
            || self.tree_radius.0 > self.tree_radius.1
            || self.ruin_size.0 > self.ruin_size.1
        {
            return Err("map ranges must be (min, max)".into());
        }
        Ok(())
    }

    /// The river centerline's `x` at `z`. Odd in `z`, so the river is its
    /// own 180° image.
    pub fn river_x(&self, z: f32) -> f32 {
        self.river_amplitude * (std::f32::consts::TAU * z / self.river_wavelength).sin()
    }

    /// The `z` of each ford's middle, symmetric about 0, spread over the
    /// middle 80% of a map `extent` meters long.
    pub fn ford_zs(&self, extent: f32) -> Vec<f32> {
        let n = self.fords as f32;
        let span = 0.8 * extent;
        (0..self.fords)
            .map(|k| -0.5 * span + (k as f32 + 0.5) * span / n)
            .collect()
    }
}

/// What a feature is. Decides how it blocks (DESIGN.md "Map features").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FeatureKind {
    /// Blocks movement; shots pass.
    Tree,
    /// A low wall. Blocks movement; shots pass.
    Ruin,
    /// Blocks movement and shots.
    House,
    /// Blocks movement and shots.
    Tower,
}

impl FeatureKind {
    /// Whether the feature stops projectiles and line of fire.
    pub fn blocks_shots(self) -> bool {
        matches!(self, Self::House | Self::Tower)
    }
}

/// A footprint on the ground plane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Circle {
        center: Vec2,
        radius: f32,
    },
    /// An oriented box. `half` is the half-extents along its local axes;
    /// `angle` turns the local x axis from the world x axis toward world z.
    /// A box is its own image under a half turn about its center, so its
    /// 180° map image only negates `center`.
    Box {
        center: Vec2,
        half: Vec2,
        angle: f32,
    },
}

impl Shape {
    pub fn center(&self) -> Vec2 {
        match *self {
            Shape::Circle { center, .. } | Shape::Box { center, .. } => center,
        }
    }

    /// Radius of a circle around the center that holds the whole shape.
    pub fn bounding_radius(&self) -> f32 {
        match *self {
            Shape::Circle { radius, .. } => radius,
            Shape::Box { half, .. } => half.length(),
        }
    }

    /// The shape's image under the map's 180° rotation.
    pub fn rotated_half_turn(&self) -> Shape {
        match *self {
            Shape::Circle { center, radius } => Shape::Circle {
                center: rotate_half_turn(center),
                radius,
            },
            Shape::Box {
                center,
                half,
                angle,
            } => Shape::Box {
                center: rotate_half_turn(center),
                half,
                angle,
            },
        }
    }

    /// The box's local axes `(u, v)`.
    fn axes(angle: f32) -> (Vec2, Vec2) {
        let u = Vec2::from_angle(angle);
        (u, u.perp())
    }

    pub fn contains(&self, p: Vec2) -> bool {
        match *self {
            Shape::Circle { center, radius } => p.distance_squared(center) <= radius * radius,
            Shape::Box {
                center,
                half,
                angle,
            } => {
                let (u, v) = Self::axes(angle);
                let d = p - center;
                d.dot(u).abs() <= half.x && d.dot(v).abs() <= half.y
            }
        }
    }

    /// Whether the shape overlaps the axis-aligned square with the given
    /// center and half side length.
    pub fn overlaps_square(&self, square_center: Vec2, square_half: f32) -> bool {
        match *self {
            Shape::Circle { center, radius } => {
                let lo = square_center - Vec2::splat(square_half);
                let hi = square_center + Vec2::splat(square_half);
                center.clamp(lo, hi).distance_squared(center) <= radius * radius
            }
            Shape::Box {
                center,
                half,
                angle,
            } => {
                // Separating axis test: world x, world z, and the box's axes.
                let (u, v) = Self::axes(angle);
                let d = square_center - center;
                let box_extent =
                    |axis: Vec2| half.x * u.dot(axis).abs() + half.y * v.dot(axis).abs();
                let square_extent = |axis: Vec2| square_half * (axis.x.abs() + axis.y.abs());
                [Vec2::X, Vec2::Y, u, v]
                    .into_iter()
                    .all(|a| d.dot(a).abs() <= box_extent(a) + square_extent(a))
            }
        }
    }

    /// Whether the segment `a → b` crosses the shape (touching counts).
    pub fn intersects_segment(&self, a: Vec2, b: Vec2) -> bool {
        match *self {
            Shape::Circle { center, radius } => {
                let ab = b - a;
                let len_sq = ab.length_squared();
                let t = if len_sq > 0.0 {
                    ((center - a).dot(ab) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (a + ab * t).distance_squared(center) <= radius * radius
            }
            Shape::Box {
                center,
                half,
                angle,
            } => {
                // Slab test in the box's frame.
                let (u, v) = Self::axes(angle);
                let to_local = |p: Vec2| {
                    let d = p - center;
                    Vec2::new(d.dot(u), d.dot(v))
                };
                let (la, lb) = (to_local(a), to_local(b));
                let dir = lb - la;
                let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
                for (p, d, h) in [(la.x, dir.x, half.x), (la.y, dir.y, half.y)] {
                    if d.abs() < 1e-9 {
                        if p.abs() > h {
                            return false;
                        }
                        continue;
                    }
                    let (mut ta, mut tb) = ((-h - p) / d, (h - p) / d);
                    if ta > tb {
                        std::mem::swap(&mut ta, &mut tb);
                    }
                    t0 = t0.max(ta);
                    t1 = t1.min(tb);
                    if t0 > t1 {
                        return false;
                    }
                }
                true
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    pub kind: FeatureKind,
    pub shape: Shape,
}

/// What a grid cell's ground is like for movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Ground {
    Open,
    /// Shallow water: walkable but slow.
    Shallow,
    /// A feature or deep water.
    Blocked,
}

/// Terrain, features and the ground grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    terrain: Terrain,
    features: Vec<Feature>,
    /// One entry per terrain cell, row-major like the terrain's samples but
    /// `size_cells` per side.
    ground: Vec<Ground>,
    water_level: f32,
    /// Whether the terrain, features and grid all have exact 180° symmetry.
    /// Then cell lookups are made exactly mirror-symmetric too (see
    /// [`Map::cell_at`]).
    symmetric: bool,
}

/// The canonical half for mirror-exact lookups: `true` if `p` should be
/// looked up through its image `-p`. The same answer as for `-p` would be
/// wrong; this picks one of each pair (`x > 0`, or `x == 0` and `z >= 0`,
/// is canonical).
pub(crate) fn mirror_flip(p: Vec2) -> bool {
    p.x < 0.0 || (p.x == 0.0 && p.y < 0.0)
}

impl Map {
    /// A map with no features or water: every cell is open.
    pub fn bare(terrain: Terrain) -> Self {
        let n = (terrain.size_cells as usize).pow(2);
        Self {
            symmetric: terrain.is_symmetric(),
            terrain,
            features: Vec::new(),
            ground: vec![Ground::Open; n],
            water_level: f32::NEG_INFINITY,
        }
    }

    /// A map from parts, for tests and tools. The ground grid is built from
    /// the features and water.
    pub fn from_parts(terrain: Terrain, features: Vec<Feature>, params: &MapParams) -> Self {
        let mut map = Self {
            terrain,
            features,
            ground: Vec::new(),
            water_level: params.water_level,
            symmetric: false,
        };
        map.ground = map.rasterize(params);
        map
    }

    /// Generates the match map: rolling hills with the river carved in,
    /// then features. Same seed and params, same map.
    pub fn generate(seed: u64, terrain_params: &TerrainParams, params: &MapParams) -> Self {
        let hills = Terrain::generate_rolling_hills(seed, terrain_params);
        let terrain = carve_river(&hills, params);
        let features = place_features(seed, &terrain, terrain_params, params);
        let mut map = Self::from_parts(terrain, features, params);
        // Make the grid exactly symmetric, as the terrain is.
        let len = map.ground.len();
        for k in 0..len / 2 {
            map.ground[len - 1 - k] = map.ground[k];
        }
        map.symmetric = true;
        map
    }

    /// Whether the map has exact 180° symmetry (generated maps do).
    pub fn is_symmetric(&self) -> bool {
        self.symmetric
    }

    pub fn terrain(&self) -> &Terrain {
        &self.terrain
    }

    pub fn features(&self) -> &[Feature] {
        &self.features
    }

    pub fn water_level(&self) -> f32 {
        self.water_level
    }

    /// Cells per side of the ground grid.
    pub fn cells(&self) -> usize {
        self.terrain.size_cells as usize
    }

    /// Ground of cell `(x, z)`.
    pub fn ground(&self, x: usize, z: usize) -> Ground {
        self.ground[z * self.cells() + x]
    }

    /// The ground grid, row-major.
    pub fn ground_cells(&self) -> &[Ground] {
        &self.ground
    }

    /// The cell containing `p`, or `None` off the map. On a symmetric map,
    /// the cell for `-p` is exactly the image of the cell for `p`, even for
    /// points on a cell border.
    pub fn cell_at(&self, p: Vec2) -> Option<(usize, usize)> {
        if self.symmetric && mirror_flip(p) {
            let max = self.cells() - 1;
            return self.cell_at_unflipped(-p).map(|(x, z)| (max - x, max - z));
        }
        self.cell_at_unflipped(p)
    }

    fn cell_at_unflipped(&self, p: Vec2) -> Option<(usize, usize)> {
        let g = (p + Vec2::splat(self.terrain.half_extent())) / self.terrain.cell_size;
        let n = self.cells() as f32;
        if !(g.x >= 0.0 && g.y >= 0.0 && g.x <= n && g.y <= n) {
            return None;
        }
        let max = self.cells() - 1;
        Some(((g.x as usize).min(max), (g.y as usize).min(max)))
    }

    /// The center of cell `(x, z)`.
    pub fn cell_center(&self, x: usize, z: usize) -> Vec2 {
        self.terrain.sample_pos(x, z) + Vec2::splat(0.5 * self.terrain.cell_size)
    }

    /// Ground at `p`; off the map is `Blocked`.
    pub fn ground_at(&self, p: Vec2) -> Ground {
        self.cell_at(p)
            .map_or(Ground::Blocked, |(x, z)| self.ground(x, z))
    }

    /// Water depth at `p` (0 on dry land).
    pub fn depth_at(&self, p: Vec2) -> f32 {
        (self.water_level - self.terrain.height_at(p)).max(0.0)
    }

    /// Moves a circle at `pos` with `radius` out of blocked cells (off-map
    /// counts as blocked only through the caller's clamping).
    ///
    /// Each pass computes the push from every overlapping blocked cell at
    /// the same position and sums them in fixed point, so the result
    /// doesn't depend on the order cells are visited: `resolve(-p) ==
    /// -resolve(p)` exactly on a symmetric map.
    pub fn resolve_circle(&self, mut pos: Vec2, radius: f32) -> Vec2 {
        const FIXED: f32 = (1 << 20) as f32;
        const PASSES: usize = 3;
        let cell = self.terrain.cell_size;
        let n = self.cells();
        let half = self.terrain.half_extent();
        for _ in 0..PASSES {
            // One spare cell on each side: which cells the floor picks
            // depends on rounding, which isn't symmetric, but a spare cell
            // never contributes (the distance test below is).
            let lo = ((pos - Vec2::splat(radius) + Vec2::splat(half)) / cell).floor() - 1.0;
            let hi = ((pos + Vec2::splat(radius) + Vec2::splat(half)) / cell).floor() + 1.0;
            let clamp = |v: f32| (v.max(0.0) as usize).min(n - 1);
            let mut push = [0i64; 2];
            let mut any = false;
            for z in clamp(lo.y)..=clamp(hi.y) {
                for x in clamp(lo.x)..=clamp(hi.x) {
                    if self.ground(x, z) != Ground::Blocked {
                        continue;
                    }
                    let min = self.terrain.sample_pos(x, z);
                    let max = min + Vec2::splat(cell);
                    let nearest = pos.clamp(min, max);
                    let d = pos - nearest;
                    let dist = d.length();
                    let v = if dist > 1e-6 {
                        if dist >= radius {
                            continue;
                        }
                        d / dist * (radius - dist)
                    } else {
                        // The center is inside the cell: out through the
                        // nearest side.
                        let exits = [
                            (pos.x - min.x, Vec2::NEG_X),
                            (max.x - pos.x, Vec2::X),
                            (pos.y - min.y, Vec2::NEG_Y),
                            (max.y - pos.y, Vec2::Y),
                        ];
                        let (depth, dir) =
                            exits
                                .into_iter()
                                .fold((f32::INFINITY, Vec2::ZERO), |best, e| {
                                    if e.0 < best.0 { e } else { best }
                                });
                        dir * (depth + radius)
                    };
                    push[0] += (v.x * FIXED).round() as i64;
                    push[1] += (v.y * FIXED).round() as i64;
                    any = true;
                }
            }
            if !any {
                break;
            }
            pos += Vec2::new(push[0] as f32, push[1] as f32) / FIXED;
        }
        pos
    }

    /// How far into blocked cells a circle reaches: 0 if it's clear.
    pub fn penetration(&self, pos: Vec2, radius: f32) -> f32 {
        let cell = self.terrain.cell_size;
        let n = self.cells();
        let half = self.terrain.half_extent();
        let lo = ((pos - Vec2::splat(radius) + Vec2::splat(half)) / cell).floor();
        let hi = ((pos + Vec2::splat(radius) + Vec2::splat(half)) / cell).floor();
        let clamp = |v: f32| (v.max(0.0) as usize).min(n - 1);
        let mut worst = 0.0_f32;
        for z in clamp(lo.y)..=clamp(hi.y) {
            for x in clamp(lo.x)..=clamp(hi.x) {
                if self.ground(x, z) == Ground::Blocked {
                    let min = self.terrain.sample_pos(x, z);
                    let nearest = pos.clamp(min, min + Vec2::splat(cell));
                    worst = worst.max(radius - pos.distance(nearest));
                }
            }
        }
        worst
    }

    /// Whether the segment `a → b` on the ground plane crosses a feature
    /// that blocks shots.
    pub fn shot_blocked(&self, a: Vec2, b: Vec2) -> bool {
        self.features
            .iter()
            .any(|f| f.kind.blocks_shots() && f.shape.intersects_segment(a, b))
    }

    /// FNV-1a over the terrain hash, the features and the ground grid. Used
    /// to check that client and server built identical maps.
    pub fn content_hash(&self) -> u64 {
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut h = self.terrain.content_hash();
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(PRIME);
            }
        };
        feed(&self.water_level.to_bits().to_le_bytes());
        for f in &self.features {
            feed(&[f.kind as u8]);
            let floats = match f.shape {
                Shape::Circle { center, radius } => [center.x, center.y, radius, 0.0, 0.0],
                Shape::Box {
                    center,
                    half,
                    angle,
                } => [center.x, center.y, half.x, half.y, angle],
            };
            for v in floats {
                feed(&v.to_bits().to_le_bytes());
            }
        }
        for g in &self.ground {
            feed(&[*g as u8]);
        }
        h
    }

    /// Builds the ground grid: a cell is blocked if any feature overlaps it
    /// or the water at its center is deep, shallow if the water there is
    /// shallow, and open otherwise.
    fn rasterize(&self, params: &MapParams) -> Vec<Ground> {
        let n = self.cells();
        let half_cell = 0.5 * self.terrain.cell_size;
        let mut ground = Vec::with_capacity(n * n);
        for z in 0..n {
            for x in 0..n {
                let c = self.cell_center(x, z);
                let depth = self.water_level - self.terrain.height_at(c);
                ground.push(if depth > params.deep_depth {
                    Ground::Blocked
                } else if depth > 0.0 {
                    Ground::Shallow
                } else {
                    Ground::Open
                });
            }
        }
        for f in &self.features {
            let r = f.shape.bounding_radius() + half_cell;
            let center = f.shape.center();
            let (Some((x0, z0)), Some((x1, z1))) = (
                self.cell_at(self.terrain.clamp(center - Vec2::splat(r), 0.0)),
                self.cell_at(self.terrain.clamp(center + Vec2::splat(r), 0.0)),
            ) else {
                continue;
            };
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if f.shape.overlaps_square(self.cell_center(x, z), half_cell) {
                        ground[z * n + x] = Ground::Blocked;
                    }
                }
            }
        }
        ground
    }
}

/// The terrain with the river carved in. Going out from the centerline:
/// a flat bed (shallow at the fords), a short bank up to `bank_height`
/// above the water, then a wide valley floor that eases up to the natural
/// terrain over `valley_width`. Samples are then made exactly symmetric
/// again.
fn carve_river(terrain: &Terrain, params: &MapParams) -> Terrain {
    let side = terrain.side();
    let fords = params.ford_zs(terrain.extent());
    let mut heights = terrain.heights().to_vec();
    let bank_top = params.water_level + params.bank_height;
    let bank_end = params.river_half_width + params.bank_width;
    for z in 0..side {
        for x in 0..side {
            let p = terrain.sample_pos(x, z);
            let d = (p.x - params.river_x(p.y)).abs();
            if d >= bank_end + params.valley_width {
                continue;
            }
            let h = &mut heights[z * side + x];
            // The valley floor: from the bank top (at the bank) to the
            // natural height (at the valley's edge). Flat next to the bank.
            let natural = if params.valley_width > 0.0 {
                smoothstep(0.0, params.valley_width, d - bank_end)
            } else {
                1.0
            };
            let floor = bank_top + (*h - bank_top) * natural;
            // How much of a ford this point is: 1 in the middle, fading to
            // the deep bed over the ford's half-length.
            let ford = fords
                .iter()
                .map(|&fz| {
                    1.0 - smoothstep(
                        0.5 * params.ford_half_length,
                        params.ford_half_length,
                        (p.y - fz).abs(),
                    )
                })
                .fold(0.0, f32::max);
            let depth = params.river_depth + (params.ford_depth - params.river_depth) * ford;
            let bed = params.water_level - depth;
            // The bank: from the bed up to the valley floor.
            let land = smoothstep(params.river_half_width, bank_end, d);
            *h = bed + (floor - bed) * land;
        }
    }
    let len = heights.len();
    for k in 0..len / 2 {
        heights[len - 1 - k] = heights[k];
    }
    Terrain::from_samples(terrain.size_cells, terrain.cell_size, heights)
}

/// Places features in the western half (`x < 0`) and appends their 180°
/// images. Rejection sampling: candidates that break a rule are dropped.
fn place_features(
    seed: u64,
    terrain: &Terrain,
    terrain_params: &TerrainParams,
    params: &MapParams,
) -> Vec<Feature> {
    // A separate stream from the sim's RNG, so map changes don't shift
    // spawn jitter and vice versa.
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0x6d61_7073_u64.rotate_left(32));
    let half = terrain.half_extent();
    let spawns = [Team::A, Team::B].map(|t| terrain_params.spawn_center(t));
    let mut placed: Vec<Feature> = Vec::new();

    // Keep clear of the map's center line, so no feature can touch its own
    // image.
    let center_gap = 0.5 * params.feature_gap;
    let x_range = (-half + params.edge_margin, -center_gap);
    let z_range = (-half + params.edge_margin, half - params.edge_margin);

    let dry = |shape: &Shape| {
        let c = shape.center();
        let r = shape.bounding_radius();
        std::iter::once(c)
            .chain((0..8).map(|i| c + Vec2::from_angle(i as f32 * std::f32::consts::FRAC_PI_4) * r))
            .all(|p| terrain.height_at(p) > params.water_level + params.dry_margin)
    };
    let fits = |shape: &Shape, placed: &[Feature], gap: f32| {
        let c = shape.center();
        let r = shape.bounding_radius();
        c.x + r <= -center_gap
            && c.x - r >= -half + params.edge_margin
            && c.y.abs() + r <= half - params.edge_margin
            && spawns
                .iter()
                .all(|s| s.distance(c) >= params.spawn_clear_radius + r)
            && placed
                .iter()
                .all(|f| f.shape.center().distance(c) >= f.shape.bounding_radius() + r + gap)
            && dry(shape)
    };
    let level = |shape: &Shape| {
        let Shape::Box {
            center,
            half,
            angle,
        } = *shape
        else {
            return true;
        };
        let (u, v) = Shape::axes(angle);
        let corners = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
            .map(|(a, b)| terrain.height_at(center + u * half.x * a + v * half.y * b));
        let lo = corners.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = corners.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        hi - lo <= params.building_max_rise
    };
    let random_point = |rng: &mut ChaCha8Rng| {
        Vec2::new(
            rng.random_range(x_range.0..=x_range.1),
            rng.random_range(z_range.0..=z_range.1),
        )
    };
    const ATTEMPTS: usize = 200;

    // Buildings first: they are the pickiest about where they go.
    for (kind, count, size) in [
        (FeatureKind::House, params.houses, params.house_size),
        (FeatureKind::Tower, params.towers, params.tower_size),
    ] {
        for _ in 0..count {
            for _ in 0..ATTEMPTS {
                let shape = Shape::Box {
                    center: random_point(&mut rng),
                    half: size * 0.5,
                    angle: rng.random_range(0.0..std::f32::consts::PI),
                };
                if fits(&shape, &placed, params.feature_gap) && level(&shape) {
                    placed.push(Feature { kind, shape });
                    break;
                }
            }
        }
    }

    // Ruins: walls on two or three sides of a turned square. The whole ruin
    // is checked as one circle, so its walls stay together.
    for _ in 0..params.ruins {
        for _ in 0..ATTEMPTS {
            let center = random_point(&mut rng);
            let size = rng.random_range(params.ruin_size.0..=params.ruin_size.1);
            let outline = Shape::Circle {
                center,
                radius: size * std::f32::consts::FRAC_1_SQRT_2,
            };
            if !fits(&outline, &placed, params.feature_gap) {
                continue;
            }
            let angle = rng.random_range(0.0..std::f32::consts::FRAC_PI_2);
            let (u, v) = Shape::axes(angle);
            let sides = rng.random_range(2..=3u32);
            let first = rng.random_range(0..4u32);
            for s in 0..sides {
                let side = (first + s) % 4;
                let normal = [u, v, -u, -v][side as usize];
                let along = normal.perp();
                let len = size * rng.random_range(0.5..=1.0_f32);
                let slide = rng.random_range(-0.5..=0.5_f32) * (size - len);
                placed.push(Feature {
                    kind: FeatureKind::Ruin,
                    shape: Shape::Box {
                        center: center + normal * (0.5 * size) + along * slide,
                        half: Vec2::new(0.5 * len, 0.5 * params.wall_thickness),
                        angle: along.to_angle(),
                    },
                });
            }
            break;
        }
    }

    // Tree clumps: a clump center that fits, then trees scattered around it
    // that each fit (with no gap between trees of one clump).
    for _ in 0..params.tree_clumps {
        for _ in 0..ATTEMPTS {
            let center = random_point(&mut rng);
            let outline = Shape::Circle {
                center,
                radius: params.clump_radius,
            };
            if !fits(&outline, &placed, params.feature_gap) {
                continue;
            }
            let others = placed.len();
            let trees = rng.random_range(params.trees_per_clump.0..=params.trees_per_clump.1);
            for _ in 0..trees {
                for _ in 0..20 {
                    let offset = Vec2::from_angle(rng.random_range(0.0..std::f32::consts::TAU))
                        * params.clump_radius
                        * rng.random_range(0.0..=1.0_f32).sqrt();
                    let shape = Shape::Circle {
                        center: center + offset,
                        radius: rng.random_range(params.tree_radius.0..=params.tree_radius.1),
                    };
                    // Trees keep the full gap from other features, and none
                    // from their own clump.
                    if fits(&shape, &placed[..others], params.feature_gap)
                        && fits(&shape, &placed[others..], 0.0)
                    {
                        placed.push(Feature {
                            kind: FeatureKind::Tree,
                            shape,
                        });
                        break;
                    }
                }
            }
            break;
        }
    }

    let images: Vec<Feature> = placed
        .iter()
        .map(|f| Feature {
            kind: f.kind,
            shape: f.shape.rotated_half_turn(),
        })
        .collect();
    placed.extend(images);
    placed
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn map(seed: u64) -> Map {
        Map::generate(seed, &TerrainParams::default(), &MapParams::default())
    }

    #[test]
    fn shapes_contain_overlap_and_intersect() {
        let c = Shape::Circle {
            center: Vec2::new(2.0, 0.0),
            radius: 1.0,
        };
        assert!(c.contains(Vec2::new(2.5, 0.5)));
        assert!(!c.contains(Vec2::new(3.1, 0.0)));
        assert!(c.overlaps_square(Vec2::new(3.4, 0.0), 0.5));
        assert!(!c.overlaps_square(Vec2::new(3.6, 0.0), 0.5));
        assert!(c.intersects_segment(Vec2::new(0.0, 0.9), Vec2::new(4.0, 0.9)));
        assert!(!c.intersects_segment(Vec2::new(0.0, 1.1), Vec2::new(4.0, 1.1)));
        assert!(!c.intersects_segment(Vec2::new(0.0, 0.0), Vec2::new(0.9, 0.0)));

        // A 4×1 box turned 90°: it runs along z.
        let b = Shape::Box {
            center: Vec2::ZERO,
            half: Vec2::new(2.0, 0.5),
            angle: std::f32::consts::FRAC_PI_2,
        };
        assert!(b.contains(Vec2::new(0.0, 1.9)));
        assert!(b.contains(Vec2::new(0.4, -1.9)));
        assert!(!b.contains(Vec2::new(1.0, 0.0)));
        assert!(b.overlaps_square(Vec2::new(0.9, 0.0), 0.5));
        assert!(!b.overlaps_square(Vec2::new(1.1, 0.0), 0.5));
        assert!(b.intersects_segment(Vec2::new(-5.0, 1.0), Vec2::new(5.0, 1.0)));
        assert!(!b.intersects_segment(Vec2::new(-5.0, 2.5), Vec2::new(5.0, 2.5)));
        assert!(!b.intersects_segment(Vec2::new(-5.0, 0.0), Vec2::new(-0.6, 0.0)));
        // A thin wall still blocks a cell its center misses.
        let wall = Shape::Box {
            center: Vec2::new(0.5, 0.0),
            half: Vec2::new(3.0, 0.1),
            angle: 0.0,
        };
        assert!(wall.overlaps_square(Vec2::new(0.5, 0.45), 0.5));
    }

    #[test]
    fn generation_is_deterministic_and_seeded() {
        assert_eq!(map(4).content_hash(), map(4).content_hash());
        assert_ne!(map(4).content_hash(), map(5).content_hash());
    }

    #[test]
    fn maps_are_exactly_symmetric() {
        for seed in 0..5 {
            let m = map(seed);
            assert!(m.terrain().is_symmetric());
            let g = m.ground_cells();
            for k in 0..g.len() {
                assert_eq!(g[k], g[g.len() - 1 - k], "seed {seed} cell {k}");
            }
            let f = m.features();
            assert_eq!(f.len() % 2, 0);
            let (a, b) = f.split_at(f.len() / 2);
            for (fa, fb) in a.iter().zip(b) {
                assert_eq!(fa.kind, fb.kind);
                assert_eq!(fa.shape.rotated_half_turn(), fb.shape);
                assert!(fa.shape.center().x < 0.0);
            }
        }
    }

    #[test]
    fn every_kind_of_feature_and_ground_appears() {
        let p = MapParams::default();
        for seed in 0..5 {
            let m = map(seed);
            let count = |k: FeatureKind| m.features().iter().filter(|f| f.kind == k).count();
            assert_eq!(
                count(FeatureKind::House),
                2 * p.houses as usize,
                "seed {seed}"
            );
            assert_eq!(
                count(FeatureKind::Tower),
                2 * p.towers as usize,
                "seed {seed}"
            );
            assert!(
                count(FeatureKind::Ruin) >= 2 * 2 * p.ruins as usize,
                "seed {seed}"
            );
            assert!(
                count(FeatureKind::Tree) >= 2 * (p.tree_clumps * p.trees_per_clump.0) as usize / 2,
                "seed {seed}: {} trees",
                count(FeatureKind::Tree)
            );
            let cells = |g: Ground| m.ground_cells().iter().filter(|&&c| c == g).count();
            assert!(cells(Ground::Shallow) > 50, "seed {seed}");
            assert!(cells(Ground::Blocked) > 500, "seed {seed}");
        }
    }

    #[test]
    fn features_stay_dry_and_out_of_the_spawns() {
        let p = MapParams::default();
        let tp = TerrainParams::default();
        for seed in 0..5 {
            let m = map(seed);
            for f in m.features() {
                let c = f.shape.center();
                assert!(m.depth_at(c) == 0.0, "seed {seed}: {f:?} is wet");
                for t in [Team::A, Team::B] {
                    assert!(tp.spawn_center(t).distance(c) >= p.spawn_clear_radius);
                }
            }
            for t in [Team::A, Team::B] {
                assert_eq!(m.ground_at(tp.spawn_center(t)), Ground::Open);
            }
        }
    }

    #[test]
    fn fords_are_shallow_and_the_river_is_deep_between_them() {
        let p = MapParams::default();
        let m = map(1);
        for z in p.ford_zs(m.terrain().extent()) {
            let mid = Vec2::new(p.river_x(z), z);
            assert_eq!(m.ground_at(mid), Ground::Shallow, "ford at z = {z}");
            assert!((m.depth_at(mid) - p.ford_depth).abs() < 0.05);
        }
        let between =
            0.5 * (p.ford_zs(m.terrain().extent())[0] + p.ford_zs(m.terrain().extent())[1]);
        let deep = Vec2::new(p.river_x(between), between);
        assert_eq!(m.ground_at(deep), Ground::Blocked);
    }

    /// Breadth-first search over walkable cells.
    fn connected(m: &Map, a: Vec2, b: Vec2) -> bool {
        let n = m.cells();
        let (start, goal) = (m.cell_at(a).unwrap(), m.cell_at(b).unwrap());
        let mut seen = vec![false; n * n];
        let mut queue = VecDeque::from([start]);
        seen[start.1 * n + start.0] = true;
        while let Some((x, z)) = queue.pop_front() {
            if (x, z) == goal {
                return true;
            }
            for (dx, dz) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                let (nx, nz) = (x as i32 + dx, z as i32 + dz);
                if nx < 0 || nz < 0 || nx >= n as i32 || nz >= n as i32 {
                    continue;
                }
                let (nx, nz) = (nx as usize, nz as usize);
                if !seen[nz * n + nx] && m.ground(nx, nz) != Ground::Blocked {
                    seen[nz * n + nx] = true;
                    queue.push_back((nx, nz));
                }
            }
        }
        false
    }

    #[test]
    fn the_spawns_are_connected() {
        let tp = TerrainParams::default();
        for seed in 0..10 {
            let m = map(seed);
            assert!(
                connected(&m, tp.spawn_center(Team::A), tp.spawn_center(Team::B)),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn buildings_block_shots_and_trees_do_not() {
        let tree = Feature {
            kind: FeatureKind::Tree,
            shape: Shape::Circle {
                center: Vec2::new(-10.0, 0.0),
                radius: 1.0,
            },
        };
        let house = Feature {
            kind: FeatureKind::House,
            shape: Shape::Box {
                center: Vec2::new(10.0, 0.0),
                half: Vec2::new(3.0, 2.0),
                angle: 0.3,
            },
        };
        let m = Map::from_parts(
            Terrain::flat(64, 1.0, 1.0),
            vec![tree, house],
            &MapParams::default(),
        );
        assert!(!m.shot_blocked(Vec2::new(-20.0, 0.0), Vec2::new(0.0, 0.0)));
        assert!(m.shot_blocked(Vec2::new(0.0, 0.0), Vec2::new(20.0, 0.0)));
        assert!(!m.shot_blocked(Vec2::new(0.0, 8.0), Vec2::new(20.0, 8.0)));
        assert_eq!(m.ground_at(Vec2::new(-10.0, 0.0)), Ground::Blocked);
        assert_eq!(m.ground_at(Vec2::new(10.0, 0.0)), Ground::Blocked);
        assert_eq!(m.ground_at(Vec2::new(0.0, 0.0)), Ground::Open);
        assert_eq!(m.ground_at(Vec2::new(40.0, 0.0)), Ground::Blocked);
    }
}
