//! The simulation state and its step function.

use glam::Vec2;
use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::TICK_DT;
use crate::command::Command;
use crate::ids::{PlayerId, Team, UnitId};
use crate::rules::slope_speed_multiplier;
use crate::stats::{SimConfig, SlopeTuning};
use crate::terrain::{Terrain, rotate_half_turn};
use crate::unit::{Order, Unit, facing_of, wrap_angle};

/// The authoritative game state.
///
/// Mutated only through [`Sim::apply`] (player commands) and [`Sim::step`]
/// (advance one tick). Everything else is read-only.
#[derive(Clone, Debug)]
pub struct Sim {
    tick: u32,
    seed: u64,
    config: SimConfig,
    terrain: Terrain,
    units: Vec<Unit>,
    rng: ChaCha8Rng,
}

impl Sim {
    /// A deathmatch with default tuning: rolling hills and
    /// [`UNITS_PER_SIDE`](crate::UNITS_PER_SIDE) units per team.
    pub fn new_deathmatch(seed: u64) -> Self {
        Self::new(seed, SimConfig::default())
    }

    /// A deathmatch with the given tuning.
    pub fn new(seed: u64, config: SimConfig) -> Self {
        let terrain = Terrain::generate_rolling_hills(seed, &config.terrain);
        let mut sim = Self {
            tick: 0,
            seed,
            terrain,
            units: Vec::new(),
            rng: ChaCha8Rng::seed_from_u64(seed),
            config,
        };
        sim.spawn_armies(crate::UNITS_PER_SIDE);
        sim
    }

    /// A sim with the given terrain and units, for tests and tools. Unit ids
    /// must be unique.
    pub fn from_units(seed: u64, config: SimConfig, terrain: Terrain, units: Vec<Unit>) -> Self {
        Self {
            tick: 0,
            seed,
            config,
            terrain,
            units,
            rng: ChaCha8Rng::seed_from_u64(seed),
        }
    }

    /// Spawns `per_side` units per team. Team A's units are laid out in a
    /// jittered grid facing east; team B's are their 180° rotation.
    fn spawn_armies(&mut self, per_side: usize) {
        let spawn = &self.config.spawn;
        let center = self.terrain.center();
        let origin = self.config.terrain.spawn_center(Team::A);
        let cols = spawn.columns.max(1) as usize;
        let rows = per_side.div_ceil(cols);
        let mut layout = Vec::with_capacity(per_side);
        for i in 0..per_side {
            let (row, col) = (i / cols, i % cols);
            // Rows go west (away from the enemy), columns along z.
            let grid = Vec2::new(
                -(row as f32 - (rows - 1) as f32 * 0.5),
                col as f32 - (cols - 1) as f32 * 0.5,
            ) * spawn.spacing;
            let j = spawn.jitter;
            let jitter = if j > 0.0 {
                Vec2::new(self.rng.random_range(-j..=j), self.rng.random_range(-j..=j))
            } else {
                Vec2::ZERO
            };
            layout.push(origin + grid + jitter);
        }

        let facing_a = facing_of(Vec2::X);
        for (team, facing) in [
            (Team::A, facing_a),
            (Team::B, wrap_angle(facing_a + std::f32::consts::PI)),
        ] {
            for &pos in &layout {
                let pos = match team {
                    Team::A => pos,
                    Team::B => rotate_half_turn(pos, center),
                };
                let id = UnitId::new(self.units.len() as u32, 0);
                self.units.push(Unit {
                    id,
                    owner: team.player(),
                    pos,
                    facing,
                    order: Order::Idle,
                });
            }
        }
    }

    pub fn tick(&self) -> u32 {
        self.tick
    }

    /// The seed the match (and its terrain) was generated from.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn config(&self) -> &SimConfig {
        &self.config
    }

    pub fn terrain(&self) -> &Terrain {
        &self.terrain
    }

    pub fn units(&self) -> &[Unit] {
        &self.units
    }

    pub fn unit(&self, id: UnitId) -> Option<&Unit> {
        self.index_of(id).map(|i| &self.units[i])
    }

    fn index_of(&self, id: UnitId) -> Option<usize> {
        match self.units.get(id.index as usize) {
            Some(u) if u.id == id => Some(id.index as usize),
            _ => self.units.iter().position(|u| u.id == id),
        }
    }

    /// Indices of the listed units that exist and belong to `player`, in
    /// order, without duplicates. Others are dropped and logged.
    fn owned_indices(&self, player: PlayerId, ids: &[UnitId]) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::with_capacity(ids.len());
        for &id in ids {
            match self.index_of(id) {
                Some(i) if self.units[i].owner == player => {
                    if !out.contains(&i) {
                        out.push(i);
                    }
                }
                Some(_) => log::debug!("{player:?} commanded unit {id:?} it doesn't own; dropped"),
                None => log::debug!("{player:?} commanded unknown unit {id:?}; dropped"),
            }
        }
        out
    }

    /// Applies a player's command. Takes effect on the next [`Sim::step`].
    ///
    /// Unknown or unowned unit ids are dropped silently (logged at debug
    /// level), as are commands with non-finite targets.
    pub fn apply(&mut self, player: PlayerId, command: &Command) {
        match command {
            Command::Move { units, target } => {
                if !target.is_finite() {
                    log::debug!("{player:?} sent a non-finite move target; dropped");
                    return;
                }
                let idx = self.owned_indices(player, units);
                if idx.is_empty() {
                    return;
                }
                let n = idx.len() as f32;
                let centroid = idx.iter().map(|&i| self.units[i].pos).sum::<Vec2>() / n;
                let max_offset = idx
                    .iter()
                    .map(|&i| (self.units[i].pos - centroid).length())
                    .fold(0.0, f32::max);
                let limit = self.config.movement.group_spacing * n.sqrt();
                let scale = if max_offset > limit {
                    limit / max_offset
                } else {
                    1.0
                };
                let margin = self.config.unit.radius;
                for i in idx {
                    let offset = (self.units[i].pos - centroid) * scale;
                    let goal = self.terrain.clamp(*target + offset, margin);
                    self.units[i].order = Order::MoveTo(goal);
                }
            }
            Command::Stop { units } => {
                for i in self.owned_indices(player, units) {
                    self.units[i].order = Order::Idle;
                }
            }
        }
    }

    /// Advances the simulation by one tick ([`TICK_DT`] seconds).
    pub fn step(&mut self) {
        let mv = &self.config.movement;
        let flat_step = self.config.unit.move_speed * TICK_DT;

        // 1. Walk toward targets, at a speed set by the slope along the way.
        //    Remember the distance left and the step taken, for the stall
        //    check after separation.
        let mut walked = vec![None; self.units.len()];
        for (u, walked) in self.units.iter_mut().zip(&mut walked) {
            let Order::MoveTo(target) = u.order else {
                continue;
            };
            let to = target - u.pos;
            let dist = to.length();
            if dist <= mv.arrive_radius {
                u.order = Order::Idle;
                continue;
            }
            let dir = to / dist;
            let step = slope_step(
                &self.terrain,
                &self.config.slope,
                u.pos,
                dir,
                flat_step,
                dist,
            );
            u.pos += dir * step;
            u.facing = facing_of(dir);
            if dist - step <= mv.arrive_radius {
                u.order = Order::Idle;
            } else {
                *walked = Some((dist, step));
            }
        }

        // 2. Push overlapping units apart, then keep everyone on the map.
        self.separate();
        let margin = self.config.unit.radius;
        for u in &mut self.units {
            u.pos = self.terrain.clamp(u.pos, margin);
        }

        // 3. A unit near its goal that the crowd stopped from making progress
        //    has arrived as well as it can.
        let mv = &self.config.movement;
        for (u, walked) in self.units.iter_mut().zip(&walked) {
            let (Order::MoveTo(target), Some((before, step))) = (u.order, *walked) else {
                continue;
            };
            let after = target.distance(u.pos);
            if after < mv.crowd_arrive_radius && before - after < mv.stall_fraction * step {
                u.order = Order::Idle;
            }
        }

        self.tick += 1;
    }

    /// Pairwise separation: each overlapping pair is pushed apart along the
    /// line between them. Pushes within a pass are computed from the same
    /// positions, so the result doesn't depend on unit order.
    fn separate(&mut self) {
        let mv = &self.config.movement;
        let min_dist = 2.0 * self.config.unit.radius;
        let n = self.units.len();
        let mut push = vec![Vec2::ZERO; n];
        for _ in 0..mv.separation_iterations {
            push.fill(Vec2::ZERO);
            for i in 0..n {
                for j in i + 1..n {
                    let d = self.units[j].pos - self.units[i].pos;
                    let dist_sq = d.length_squared();
                    if dist_sq >= min_dist * min_dist {
                        continue;
                    }
                    let dist = dist_sq.sqrt();
                    let dir = if dist > 1e-4 {
                        d / dist
                    } else {
                        // Exactly stacked: pick a stable direction per pair.
                        Vec2::from_angle((i * n + j) as f32 * 2.399_963)
                    };
                    let half = 0.5 * mv.separation_strength * (min_dist - dist);
                    push[i] -= dir * half;
                    push[j] += dir * half;
                }
            }
            for (u, p) in self.units.iter_mut().zip(&push) {
                u.pos += *p;
            }
        }
    }
}

/// How far a unit at `pos` walks this tick in direction `dir`: the flat
/// step scaled by the slope multiplier, never past `dist`. The grade is
/// sampled at the middle of the step.
fn slope_step(
    terrain: &Terrain,
    slope: &SlopeTuning,
    pos: Vec2,
    dir: Vec2,
    flat_step: f32,
    dist: f32,
) -> f32 {
    let mid = pos + dir * (0.5 * flat_step.min(dist));
    let grade = terrain.gradient_at(mid).dot(dir);
    (flat_step * slope_speed_multiplier(grade, slope)).min(dist)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::SpawnParams;

    fn deathmatch() -> Sim {
        Sim::new_deathmatch(1)
    }

    fn team_ids(sim: &Sim, player: PlayerId) -> Vec<UnitId> {
        sim.units()
            .iter()
            .filter(|u| u.owner == player)
            .map(|u| u.id)
            .collect()
    }

    fn run(sim: &mut Sim, ticks: u32) {
        for _ in 0..ticks {
            sim.step();
        }
    }

    #[test]
    fn spawns_twenty_per_side_symmetrically() {
        let sim = deathmatch();
        assert_eq!(sim.units().len(), 2 * crate::UNITS_PER_SIDE);
        let c = sim.terrain().center();
        let (a, b) = sim.units().split_at(crate::UNITS_PER_SIDE);
        for (ua, ub) in a.iter().zip(b) {
            assert_eq!(ua.owner, PlayerId(0));
            assert_eq!(ub.owner, PlayerId(1));
            assert!(ub.pos.distance(rotate_half_turn(ua.pos, c)) < 1e-4);
            assert!(
                (sim.terrain().height_at(ua.pos) - sim.terrain().height_at(ub.pos)).abs() < 1e-3
            );
            // Facing the enemy.
            let to_enemy = sim.config().terrain.spawn_center(Team::B) - ua.pos;
            assert!(crate::unit::facing_dir(ua.facing).dot(to_enemy) > 0.0);
            let to_enemy = sim.config().terrain.spawn_center(Team::A) - ub.pos;
            assert!(crate::unit::facing_dir(ub.facing).dot(to_enemy) > 0.0);
        }
        let ids: std::collections::HashSet<_> = sim.units().iter().map(|u| u.id).collect();
        assert_eq!(ids.len(), sim.units().len());
    }

    #[test]
    fn unit_reaches_target_in_expected_ticks() {
        let mut config = SimConfig::default();
        config.spawn = SpawnParams {
            jitter: 0.0,
            ..config.spawn
        };
        let mut sim = Sim::new(5, config);
        let unit = sim.units()[0].clone();
        let target = unit.pos + Vec2::new(0.0, -30.0);
        // Move away from the rest of the army so separation doesn't interfere:
        // unit 0 is on the edge of its grid.
        sim.apply(
            unit.owner,
            &Command::Move {
                units: vec![unit.id],
                target,
            },
        );
        let speed = sim.config().unit.move_speed * TICK_DT;
        let expected = ((30.0 - sim.config().movement.arrive_radius) / speed).ceil() as u32;
        let mut ticks: u32 = 0;
        while sim.unit(unit.id).unwrap().order != Order::Idle {
            sim.step();
            ticks += 1;
            assert!(ticks < 1000, "never arrived");
        }
        assert!(ticks.abs_diff(expected) <= 1, "{ticks} vs {expected}");
        let u = sim.unit(unit.id).unwrap();
        assert!(u.pos.distance(target) <= sim.config().movement.arrive_radius + 1e-3);
        // Facing the direction of travel (-z), kept after stopping.
        assert!((crate::unit::facing_dir(u.facing) - Vec2::NEG_Y).length() < 1e-3);
    }

    #[test]
    fn cannot_command_enemy_or_unknown_units() {
        let mut sim = deathmatch();
        let enemy = team_ids(&sim, PlayerId(1));
        let target = sim.terrain().center();
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: enemy.clone(),
                target,
            },
        );
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: vec![UnitId::new(999, 0), UnitId::new(0, 7)],
                target,
            },
        );
        sim.apply(
            PlayerId(5),
            &Command::Move {
                units: enemy.clone(),
                target,
            },
        );
        assert!(sim.units().iter().all(|u| u.order == Order::Idle));

        // A mixed list moves only the issuer's own units.
        let mut mixed = enemy;
        mixed.push(sim.units()[0].id);
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: mixed,
                target,
            },
        );
        let moving: Vec<_> = sim
            .units()
            .iter()
            .filter(|u| u.order != Order::Idle)
            .collect();
        assert_eq!(moving.len(), 1);
        assert_eq!(moving[0].id, sim.units()[0].id);

        sim.apply(
            PlayerId(1),
            &Command::Stop {
                units: vec![sim.units()[0].id],
            },
        );
        assert_ne!(sim.units()[0].order, Order::Idle);
        sim.apply(
            PlayerId(0),
            &Command::Stop {
                units: vec![sim.units()[0].id],
            },
        );
        assert_eq!(sim.units()[0].order, Order::Idle);

        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: vec![sim.units()[0].id],
                target: Vec2::new(f32::NAN, 1.0),
            },
        );
        assert_eq!(sim.units()[0].order, Order::Idle);
    }

    #[test]
    fn group_move_keeps_offsets_and_arrives() {
        let mut sim = deathmatch();
        let ids = team_ids(&sim, PlayerId(0));
        let before: Vec<Vec2> = sim.units()[..ids.len()].iter().map(|u| u.pos).collect();
        let centroid = before.iter().sum::<Vec2>() / before.len() as f32;
        let target = sim.terrain().center();
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: ids.clone(),
                target,
            },
        );
        run(&mut sim, 600);
        let after: Vec<Vec2> = sim.units()[..ids.len()].iter().map(|u| u.pos).collect();
        let new_centroid = after.iter().sum::<Vec2>() / after.len() as f32;
        assert!(new_centroid.distance(target) < 0.5, "{new_centroid}");
        for (b, a) in before.iter().zip(&after) {
            // Spawn grid is small enough not to be compressed.
            assert!(((b - centroid) - (a - new_centroid)).length() < 0.5);
        }
        assert!(sim.units().iter().all(|u| u.order == Order::Idle));
    }

    #[test]
    fn big_groups_are_compressed() {
        let mut sim = deathmatch();
        // Both armies' spread is huge; command team A's 20 to two far points
        // first so their spread is ~ the map width, then regroup them.
        let ids = team_ids(&sim, PlayerId(0));
        let (left, right) = ids.split_at(10);
        let e = sim.terrain().extent();
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: left.to_vec(),
                target: Vec2::new(30.0, 30.0),
            },
        );
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: right.to_vec(),
                target: Vec2::new(30.0, e - 30.0),
            },
        );
        run(&mut sim, 800);
        let target = sim.terrain().center();
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: ids.clone(),
                target,
            },
        );
        let limit = sim.config().movement.group_spacing * (ids.len() as f32).sqrt();
        for u in &sim.units()[..ids.len()] {
            let Order::MoveTo(goal) = u.order else {
                panic!("not moving")
            };
            assert!(goal.distance(target) <= limit + 1e-3);
        }
    }

    #[test]
    fn units_do_not_overlap_after_settling() {
        let mut sim = deathmatch();
        // Everyone (both teams) to nearly the same spot.
        let c = sim.terrain().center();
        for p in [PlayerId(0), PlayerId(1)] {
            let ids = team_ids(&sim, p);
            for id in ids {
                sim.apply(
                    p,
                    &Command::Move {
                        units: vec![id],
                        target: c,
                    },
                );
            }
        }
        run(&mut sim, 1000);
        assert!(sim.units().iter().all(|u| u.order == Order::Idle));
        let min = 2.0 * sim.config().unit.radius;
        let units = sim.units();
        for i in 0..units.len() {
            for j in i + 1..units.len() {
                let d = units[i].pos.distance(units[j].pos);
                assert!(d >= min * 0.95, "units {i} and {j} are {d} m apart");
            }
        }
    }

    #[test]
    fn units_never_leave_the_map() {
        let mut sim = deathmatch();
        let e = sim.terrain().extent();
        let r = sim.config().unit.radius;
        for (p, target) in [
            (PlayerId(0), Vec2::new(-50.0, -50.0)),
            (PlayerId(1), Vec2::new(e + 50.0, e * 0.5)),
        ] {
            let ids = team_ids(&sim, p);
            sim.apply(p, &Command::Move { units: ids, target });
        }
        for _ in 0..1000 {
            sim.step();
            for u in sim.units() {
                assert!(
                    u.pos.cmpge(Vec2::splat(r - 1e-4)).all()
                        && u.pos.cmple(Vec2::splat(e - r + 1e-4)).all(),
                    "{}",
                    u.pos
                );
            }
        }
        assert!(sim.units().iter().all(|u| u.order == Order::Idle));
    }

    #[test]
    fn same_seed_and_commands_give_identical_state() {
        let script = |sim: &mut Sim| {
            let a = team_ids(sim, PlayerId(0));
            let b = team_ids(sim, PlayerId(1));
            for t in 0..300 {
                if t == 0 {
                    sim.apply(
                        PlayerId(0),
                        &Command::Move {
                            units: a.clone(),
                            target: Vec2::new(120.0, 100.0),
                        },
                    );
                }
                if t == 40 {
                    sim.apply(
                        PlayerId(1),
                        &Command::Move {
                            units: b[..7].to_vec(),
                            target: Vec2::new(125.0, 110.0),
                        },
                    );
                }
                if t == 90 {
                    sim.apply(
                        PlayerId(0),
                        &Command::Stop {
                            units: a[3..9].to_vec(),
                        },
                    );
                }
                sim.step();
            }
        };
        let mut s1 = Sim::new_deathmatch(99);
        let mut s2 = Sim::new_deathmatch(99);
        script(&mut s1);
        script(&mut s2);
        assert_eq!(s1.tick(), 300);
        assert_eq!(s1.tick(), s2.tick());
        assert_eq!(s1.units(), s2.units());
        assert_eq!(s1.terrain().content_hash(), s2.terrain().content_hash());

        let s3 = Sim::new_deathmatch(100);
        assert_ne!(Sim::new_deathmatch(99).units(), s3.units());
    }

    /// One unit of team A alone on a 128 m map, with `h` as the terrain.
    pub(crate) fn lone_unit(h: impl Fn(Vec2) -> f32, pos: Vec2) -> Sim {
        let config = SimConfig::default();
        let unit = Unit {
            id: UnitId::new(0, 0),
            owner: PlayerId(0),
            pos,
            facing: 0.0,
            order: Order::Idle,
        };
        Sim::from_units(0, config, Terrain::from_fn(128, 1.0, h), vec![unit])
    }

    /// Ticks for the lone unit to walk to `target`.
    fn ticks_to_walk(sim: &mut Sim, target: Vec2) -> u32 {
        let id = sim.units()[0].id;
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: vec![id],
                target,
            },
        );
        let mut ticks = 0;
        while sim.unit(id).unwrap().order != Order::Idle {
            sim.step();
            ticks += 1;
            assert!(ticks < 2000, "never arrived");
        }
        ticks
    }

    fn expected_ticks(sim: &Sim, dist: f32, mult: f32) -> u32 {
        let step = sim.config().unit.move_speed * mult * TICK_DT;
        ((dist - sim.config().movement.arrive_radius) / step).ceil() as u32
    }

    #[test]
    fn uphill_downhill_and_contour_speeds_follow_the_formula() {
        let slope = |p: Vec2| 0.2 * p.x;
        let start = Vec2::new(40.0, 64.0);
        let t = SlopeTuning::default();
        for (target, grade) in [
            (start + Vec2::new(30.0, 0.0), 0.2),  // straight uphill
            (start - Vec2::new(30.0, 0.0), -0.2), // straight downhill
            (start + Vec2::new(0.0, 30.0), 0.0),  // along the contour
        ] {
            let mut sim = lone_unit(slope, start);
            let ticks = ticks_to_walk(&mut sim, target);
            let expected = expected_ticks(&sim, 30.0, slope_speed_multiplier(grade, &t));
            assert!(
                ticks.abs_diff(expected) <= 1,
                "grade {grade}: {ticks} vs {expected}"
            );
        }
    }

    #[test]
    fn steep_climb_is_clamped_to_the_minimum_speed() {
        let mut sim = lone_unit(|p| 2.0 * p.x, Vec2::new(20.0, 64.0));
        let ticks = ticks_to_walk(&mut sim, Vec2::new(40.0, 64.0));
        let expected = expected_ticks(&sim, 20.0, sim.config().slope.min_speed_mult);
        assert!(ticks.abs_diff(expected) <= 1, "{ticks} vs {expected}");
    }
}
