//! Grid pathfinding (M3 decision 5).
//!
//! A* over the map's cells, 8-connected, on a clearance grid: a cell is
//! walkable if a unit standing at its center doesn't touch a blocked cell.
//! Edge costs are travel time, in seconds per meter at flat speed, under
//! the DESIGN.md slope formula and the shallow-water multiplier, so uphill
//! costs more than downhill and a ford can beat a detour. Paths are then
//! smoothed: a waypoint is dropped only when the straight line past it is
//! clear and no slower.
//!
//! Mirror symmetry: a search and its 180° image explore mirrored cells in
//! the same order. Every cost is computed from mirrored inputs, and heap
//! ties break on keys that are the same for a cell and its image within a
//! mirrored search (the distance to the goal, then the side of the
//! start–goal line), not on cell indices.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::Vec2;

use crate::map::{Ground, Map, mirror_flip};
use crate::rules::slope_speed_multiplier;
use crate::stats::SimConfig;

/// Which cells a unit of a given radius can stand in.
#[derive(Clone, Debug, PartialEq)]
pub struct NavGrid {
    n: usize,
    radius: f32,
    walkable: Vec<bool>,
    /// Ground multiplier per cell: 1, or the shallow-water multiplier.
    ground_mult: Vec<f32>,
    /// Terrain height at each cell center.
    height: Vec<f32>,
    /// Travel cost from each cell to each of its [`NEIGHBORS`], or
    /// infinity where the step isn't allowed.
    edges: Vec<[f32; 8]>,
    /// The tuning the costs were computed with.
    slope: crate::stats::SlopeTuning,
    shallow_mult: f32,
}

impl NavGrid {
    pub fn build(map: &Map, config: &SimConfig) -> Self {
        let n = map.cells();
        let radius = config.unit.radius;
        let mut walkable = Vec::with_capacity(n * n);
        let mut ground_mult = Vec::with_capacity(n * n);
        let mut height = Vec::with_capacity(n * n);
        for z in 0..n {
            for x in 0..n {
                let c = map.cell_center(x, z);
                walkable
                    .push(map.ground(x, z) != Ground::Blocked && map.penetration(c, radius) <= 0.0);
                ground_mult.push(match map.ground(x, z) {
                    Ground::Shallow => config.movement.shallow_speed_mult,
                    _ => 1.0,
                });
                height.push(map.terrain().height_at(c));
            }
        }
        if map.is_symmetric() {
            // Exact symmetry, whatever the rounding in the tests above.
            let len = walkable.len();
            for k in 0..len / 2 {
                walkable[len - 1 - k] = walkable[k];
                ground_mult[len - 1 - k] = ground_mult[k];
                height[len - 1 - k] = height[k];
            }
        }
        let cell_m = map.terrain().cell_size;
        let mut edges = vec![[f32::INFINITY; 8]; n * n];
        for z in 0..n {
            for x in 0..n {
                let c = z * n + x;
                for (k, &(dx, dz, len)) in NEIGHBORS.iter().enumerate() {
                    let (nx, nz) = (x as i32 + dx, z as i32 + dz);
                    if nx < 0 || nz < 0 || nx >= n as i32 || nz >= n as i32 {
                        continue;
                    }
                    let (nx, nz) = (nx as usize, nz as usize);
                    let m = nz * n + nx;
                    // No cutting corners past blocked cells.
                    if !walkable[m]
                        || (dx != 0 && dz != 0 && !(walkable[z * n + nx] && walkable[nz * n + x]))
                    {
                        continue;
                    }
                    let dist = len * cell_m;
                    let grade = (height[m] - height[c]) / dist;
                    let mult = slope_speed_multiplier(grade, &config.slope)
                        * ground_mult[m].min(ground_mult[c]);
                    edges[c][k] = dist / mult;
                }
            }
        }
        Self {
            n,
            radius,
            walkable,
            ground_mult,
            height,
            edges,
            slope: config.slope.clone(),
            shallow_mult: config.movement.shallow_speed_mult,
        }
    }

    /// Whether this grid was built for these settings.
    pub fn matches(&self, config: &SimConfig) -> bool {
        self.radius == config.unit.radius
            && self.slope == config.slope
            && self.shallow_mult == config.movement.shallow_speed_mult
    }

    pub fn walkable(&self, x: usize, z: usize) -> bool {
        self.walkable[z * self.n + x]
    }

    /// Whether a unit could stand at `p`. A point on a cell border counts
    /// as both cells, so the answer is the same for `p` and its image.
    pub fn walkable_at(&self, map: &Map, p: Vec2) -> bool {
        // On a symmetric map the grid is too; look up the canonical half so
        // `p` and `-p` agree exactly.
        let p = if map.is_symmetric() && mirror_flip(p) {
            -p
        } else {
            p
        };
        const E: f32 = 1e-3;
        let half = map.terrain().half_extent();
        let g = (p + Vec2::splat(half)) / map.terrain().cell_size;
        let n = self.n as f32;
        if !(g.x - E >= 0.0 && g.y - E >= 0.0 && g.x + E <= n && g.y + E <= n) {
            return false;
        }
        let (x0, x1) = ((g.x - E) as usize, ((g.x + E) as usize).min(self.n - 1));
        let (z0, z1) = ((g.y - E) as usize, ((g.y + E) as usize).min(self.n - 1));
        self.walkable(x0, z0)
            && self.walkable(x1, z0)
            && self.walkable(x0, z1)
            && self.walkable(x1, z1)
    }
}

/// Reusable search buffers, so searches don't allocate.
#[derive(Clone, Debug, Default)]
pub struct Pathfinder {
    g: Vec<f32>,
    parent: Vec<u32>,
    /// `stamp[i] == search` means cell `i` has been reached in this search.
    stamp: Vec<u32>,
    closed: Vec<u32>,
    search: u32,
    heap: BinaryHeap<Node>,
    /// Long paths planned this tick, for units nearby with goals nearby to
    /// join (see [`Pathfinder::find`]).
    shared: Vec<Shared>,
    stats: PathStats,
}

/// How paths were found, since the pathfinder was made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathStats {
    /// Straight lines, no search needed.
    pub straight: u64,
    /// Joined a path planned earlier in the same tick.
    pub joined: u64,
    /// Full A* searches.
    pub searched: u64,
}

/// A path planned this tick from `from` toward `goal`: the smoothed
/// waypoints, and the grid cells it was smoothed from.
#[derive(Clone, Debug)]
struct Shared {
    from: Vec2,
    goal: Vec2,
    path: Vec<Vec2>,
    raw: Vec<Vec2>,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    /// `f` then `h`, as the bits of non-negative floats (which order like
    /// the floats).
    key: u64,
    side: i64,
    cell: u32,
}

impl Node {
    fn new(f: f32, h: f32, side: i64, cell: usize) -> Self {
        Self {
            key: ((f.to_bits() as u64) << 32) | h.to_bits() as u64,
            side,
            cell: cell as u32,
        }
    }

    fn h(&self) -> f32 {
        f32::from_bits(self.key as u32)
    }
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Node {
    /// Reversed, so the `BinaryHeap` pops the smallest key first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .key
            .cmp(&self.key)
            .then(other.side.cmp(&self.side))
            .then(other.cell.cmp(&self.cell))
    }
}

/// The 8 neighbor offsets and their lengths in cells.
const NEIGHBORS: [(i32, i32, f32); 8] = [
    (1, 0, 1.0),
    (-1, 0, 1.0),
    (0, 1, 1.0),
    (0, -1, 1.0),
    (1, 1, std::f32::consts::SQRT_2),
    (-1, 1, std::f32::consts::SQRT_2),
    (1, -1, std::f32::consts::SQRT_2),
    (-1, -1, std::f32::consts::SQRT_2),
];

impl Pathfinder {
    /// A path from `from` to `to` for a unit of the grid's radius: the
    /// waypoints after `from`, ending at the goal. A goal a unit can't
    /// stand at moves to the nearest cell it can; an unreachable goal is
    /// replaced by the reachable cell nearest to it. Empty if `from` is
    /// already there.
    ///
    /// A group order would otherwise plan the same long route once per
    /// unit. So a path planned with A* is kept for the rest of the tick
    /// (until [`Pathfinder::begin_tick`]), and a later unit that starts and
    /// ends within `path_share_radius` of it joins it instead: straight to
    /// one of its first waypoints, along it, and straight from one of its
    /// last waypoints to its own goal. If it can't join, it plans its own.
    pub fn find(
        &mut self,
        map: &Map,
        nav: &NavGrid,
        config: &SimConfig,
        from: Vec2,
        to: Vec2,
    ) -> Vec<Vec2> {
        let goal_pos = if nav.walkable_at(map, to) {
            to
        } else {
            match nearest_walkable(map, nav, to, from) {
                Some(p) => p,
                None => return Vec::new(),
            }
        };
        // A clear straight line is taken without a search if it is no
        // slower than the search's own guarantee: weighted A* settles for
        // up to `weight` times the best, and nothing beats the straight
        // distance at the fastest speed.
        let bound = from.distance(goal_pos) * config.movement.path_heuristic_weight
            / config.slope.max_speed_mult.max(1.0);
        if straight_cost(map, nav, config, from, goal_pos).is_some_and(|c| c <= bound + 1e-3) {
            self.stats.straight += 1;
            return vec![goal_pos];
        }
        let r = config.movement.path_share_radius;
        for shared in &self.shared {
            if shared.from.distance(from) <= r
                && shared.goal.distance(goal_pos) <= r
                && let Some(path) = join(map, nav, config, from, goal_pos, shared)
            {
                self.stats.joined += 1;
                return path;
            }
        }
        self.stats.searched += 1;
        let (path, raw) = self.search(map, nav, config, from, goal_pos);
        if path.len() > 1 {
            self.shared.push(Shared {
                from,
                goal: goal_pos,
                path: path.clone(),
                raw,
            });
        }
        path
    }

    pub fn stats(&self) -> PathStats {
        self.stats
    }

    /// Forgets the paths shared during the last tick.
    pub fn begin_tick(&mut self) {
        self.shared.clear();
    }

    /// A* from `from` to the walkable `goal_pos`: the smoothed path, and
    /// the grid points it was smoothed from (starting at `from`).
    fn search(
        &mut self,
        map: &Map,
        nav: &NavGrid,
        config: &SimConfig,
        from: Vec2,
        goal_pos: Vec2,
    ) -> (Vec<Vec2>, Vec<Vec2>) {
        let n = nav.n;
        let (Some(start), Some(goal)) = (map.cell_at(from), map.cell_at(goal_pos)) else {
            return (Vec::new(), Vec::new());
        };

        // A*. Costs are in meters at flat speed, so the heuristic (octile
        // distance at the fastest possible speed) never overestimates.
        if self.g.len() != n * n {
            *self = Self {
                g: vec![0.0; n * n],
                parent: vec![0; n * n],
                stamp: vec![0; n * n],
                closed: vec![0; n * n],
                search: 0,
                heap: BinaryHeap::new(),
                shared: std::mem::take(&mut self.shared),
                stats: self.stats,
            };
        }
        self.search = self.search.wrapping_add(1);
        if self.search == 0 {
            self.stamp.fill(0);
            self.closed.fill(0);
            self.search = 1;
        }
        let search = self.search;
        // Above 1 the heuristic overestimates: paths may be up to that much
        // slower than the best, but the search explores far less.
        let fastest = config.slope.max_speed_mult.max(1.0) / config.movement.path_heuristic_weight;
        let idx = |x: usize, z: usize| z * n + x;
        let (sx, sz) = (start.0 as i64, start.1 as i64);
        let (gx, gz) = (goal.0 as i64, goal.1 as i64);
        let heuristic = |x: usize, z: usize| {
            let dx = (x as i64 - gx).unsigned_abs() as f32;
            let dz = (z as i64 - gz).unsigned_abs() as f32;
            let (lo, hi) = if dx < dz { (dx, dz) } else { (dz, dx) };
            (hi + (std::f32::consts::SQRT_2 - 1.0) * lo) * map.terrain().cell_size / fastest
        };
        // Which side of the start→goal line a cell is on. The same for a
        // cell and its image in the mirrored search.
        let side = |x: usize, z: usize| (gx - sx) * (z as i64 - sz) - (gz - sz) * (x as i64 - sx);

        let s = idx(start.0, start.1);
        self.g[s] = 0.0;
        self.parent[s] = s as u32;
        self.stamp[s] = search;
        self.heap.clear();
        let h0 = heuristic(start.0, start.1);
        self.heap.push(Node::new(h0, h0, 0, s));
        let mut best = (h0, s);
        let mut reached = None;
        while let Some(node) = self.heap.pop() {
            let c = node.cell as usize;
            if self.closed[c] == search {
                continue;
            }
            self.closed[c] = search;
            let h = node.h();
            if h < best.0 {
                best = (h, c);
            }
            let (x, z) = (c % n, c / n);
            if (x, z) == goal {
                reached = Some(c);
                break;
            }
            let gc = self.g[c];
            for (k, &cost) in nav.edges[c].iter().enumerate() {
                if cost == f32::INFINITY {
                    continue;
                }
                let (dx, dz, _) = NEIGHBORS[k];
                let (nx, nz) = ((x as i32 + dx) as usize, (z as i32 + dz) as usize);
                let m = idx(nx, nz);
                if self.closed[m] == search {
                    continue;
                }
                let g = gc + cost;
                if self.stamp[m] != search || g < self.g[m] {
                    self.stamp[m] = search;
                    self.g[m] = g;
                    self.parent[m] = c as u32;
                    let h = heuristic(nx, nz);
                    self.heap.push(Node::new(g + h, h, side(nx, nz), m));
                }
            }
        }

        // Walk the parents back from the goal (or the closest cell to it).
        let end = reached.unwrap_or(best.1);
        let mut cells = vec![end];
        let mut c = end;
        while c != s {
            c = self.parent[c] as usize;
            cells.push(c);
        }
        cells.reverse();
        let mut points: Vec<(Vec2, f32)> = cells
            .iter()
            .map(|&c| (map.cell_center(c % n, c / n), self.g[c]))
            .collect();
        // The ends are the real positions, not cell centers. Their costs
        // include the short leg to or from the cell center, so smoothing
        // compares like with like.
        let leg = |a: Vec2, b: Vec2| straight_cost(map, nav, config, a, b).unwrap_or(a.distance(b));
        points[0].1 = -leg(from, points[0].0);
        points[0].0 = from;
        if reached.is_some() {
            let last = points.len() - 1;
            points[last].1 += leg(points[last].0, goal_pos);
            points[last].0 = goal_pos;
        }
        let raw = points.iter().map(|p| p.0).collect();
        (smooth(map, nav, config, &points), raw)
    }
}

/// A path from `from` to `goal` that joins `shared`. The unit walks
/// straight to the shared path's first waypoint, or else to one of the
/// first grid points behind it (near where the shared path started) and on
/// from there; then along the shared waypoints; then straight to its own
/// goal from one of the last few. `None` if those straight legs aren't
/// clear.
fn join(
    map: &Map,
    nav: &NavGrid,
    config: &SimConfig,
    from: Vec2,
    goal: Vec2,
    shared: &Shared,
) -> Option<Vec<Vec2>> {
    const TRIES: usize = 6;
    let clear = |a: Vec2, b: Vec2| straight_cost(map, nav, config, a, b).is_some();
    // The shared path's last point is its own goal; join before it.
    let interior = &shared.path[..shared.path.len() - 1];
    let entry = *interior.first()?;
    let mut path = Vec::new();
    if !clear(from, entry) {
        let via = shared
            .raw
            .iter()
            .skip(1)
            .take(TRIES)
            .copied()
            .find(|&p| clear(from, p) && clear(p, entry))?;
        path.push(via);
    }
    let last = (0..interior.len())
        .rev()
        .take(TRIES)
        .find(|&m| clear(interior[m], goal))?;
    path.extend_from_slice(&interior[..=last]);
    path.push(goal);
    Some(path)
}

/// Greedy string pulling. From each anchor, skip ahead while the straight
/// line to a later point is clear and no slower than the grid path (within
/// 1%). The
/// skip grows by doubling and then narrows by bisection, so long open
/// stretches cost a few line checks, not one per point.
fn smooth(map: &Map, nav: &NavGrid, config: &SimConfig, points: &[(Vec2, f32)]) -> Vec<Vec2> {
    let ok = |a: usize, b: usize| {
        let ((pa, ga), (pb, gb)) = (points[a], points[b]);
        // A little slack: the line and the grid sample slopes differently.
        matches!(straight_cost(map, nav, config, pa, pb), Some(cost) if cost <= (gb - ga) * 1.01 + 1e-3)
    };
    let last = points.len() - 1;
    let mut out = Vec::new();
    let mut anchor = 0;
    while anchor < last {
        // `good` is reachable straight from the anchor; `bad` isn't (or is
        // past the end).
        let mut good = anchor + 1;
        let mut step = 1;
        let mut bad = loop {
            let next = good + step;
            if next > last {
                break last + 1;
            }
            if !ok(anchor, next) {
                break next;
            }
            good = next;
            step *= 2;
        };
        while bad - good > 1 {
            let mid = (good + bad) / 2;
            if ok(anchor, mid) {
                good = mid;
            } else {
                bad = mid;
            }
        }
        out.push(points[good].0);
        anchor = good;
    }
    out
}

/// The cost of walking straight from `a` to `b`, or `None` if the line
/// isn't walkable. Sampled in pieces of at most a cell, with the same cost
/// model as grid edges.
fn straight_cost(map: &Map, nav: &NavGrid, config: &SimConfig, a: Vec2, b: Vec2) -> Option<f32> {
    let len = a.distance(b);
    let cell = map.terrain().cell_size;
    // Check walkability more finely than the cost.
    let checks = ((len / (0.25 * cell)).ceil() as usize).max(1);
    for k in 0..=checks {
        let p = a + (b - a) * (k as f32 / checks as f32);
        if !nav.walkable_at(map, p) {
            return None;
        }
    }
    let pieces = ((len / cell).ceil() as usize).max(1);
    let step = len / pieces as f32;
    let mut cost = 0.0;
    let mut prev = a;
    let mut h_prev = map.terrain().height_at(a);
    for k in 1..=pieces {
        let p = a + (b - a) * (k as f32 / pieces as f32);
        let h = map.terrain().height_at(p);
        let grade = if step > 0.0 { (h - h_prev) / step } else { 0.0 };
        let mid = 0.5 * (prev + p);
        let ground = match map.ground_at(mid) {
            Ground::Shallow => config.movement.shallow_speed_mult,
            _ => 1.0,
        };
        cost += step / (slope_speed_multiplier(grade, &config.slope) * ground);
        prev = p;
        h_prev = h;
    }
    Some(cost)
}

/// The walkable cell center nearest to `p`, searching outward ring by
/// ring. Ties break toward `toward` (the path's start), then on which side
/// of the line to it the cell is, so the choice mirrors.
fn nearest_walkable(map: &Map, nav: &NavGrid, p: Vec2, toward: Vec2) -> Option<Vec2> {
    let n = nav.n as i64;
    let (cx, cz) = map.cell_at(map.terrain().clamp(p, 0.0))?;
    let (cx, cz) = (cx as i64, cz as i64);
    let dir = toward - p;
    for ring in 0..n {
        let mut best: Option<(f32, f32, f32, Vec2)> = None;
        for z in (cz - ring)..=(cz + ring) {
            for x in (cx - ring)..=(cx + ring) {
                let on_ring = (x - cx).abs() == ring || (z - cz).abs() == ring;
                if !on_ring || x < 0 || z < 0 || x >= n || z >= n {
                    continue;
                }
                if !nav.walkable(x as usize, z as usize) {
                    continue;
                }
                let c = map.cell_center(x as usize, z as usize);
                let key = (
                    c.distance_squared(p),
                    c.distance_squared(toward),
                    dir.perp_dot(c - p),
                );
                if best.is_none_or(|b| (key.0, key.1, key.2) < (b.0, b.1, b.2)) {
                    best = Some((key.0, key.1, key.2, c));
                }
            }
        }
        // A cell on a later ring can still be nearer than a corner of this
        // one, but only by less than a ring; check one more ring.
        if let Some(b) = best {
            let mut result = b;
            let ring = ring + 1;
            for z in (cz - ring)..=(cz + ring) {
                for x in (cx - ring)..=(cx + ring) {
                    let on_ring = (x - cx).abs() == ring || (z - cz).abs() == ring;
                    if !on_ring || x < 0 || z < 0 || x >= n || z >= n {
                        continue;
                    }
                    if !nav.walkable(x as usize, z as usize) {
                        continue;
                    }
                    let c = map.cell_center(x as usize, z as usize);
                    let key = (
                        c.distance_squared(p),
                        c.distance_squared(toward),
                        dir.perp_dot(c - p),
                    );
                    if (key.0, key.1, key.2) < (result.0, result.1, result.2) {
                        result = (key.0, key.1, key.2, c);
                    }
                }
            }
            return Some(result.3);
        }
    }
    None
}
