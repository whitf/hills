//! The simulation state and its step function.

use glam::{Vec2, Vec3};
use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::TICK_DT;
use crate::command::Command;
use crate::ids::{PlayerId, Team, UnitId};
use crate::map::{Ground, Map};
use crate::path::{NavGrid, Pathfinder};
use crate::projectile::{Event, Outcome, Projectile, ProjectileId};
use crate::rules::{elevation_damage, slope_speed_multiplier};
use crate::stats::SimConfig;
use crate::terrain::{Terrain, rotate_half_turn};
use crate::unit::{Order, Unit, facing_of, wrap_angle};

/// The authoritative game state.
///
/// Mutated only through [`Sim::apply`] (player commands), [`Sim::step`]
/// (advance one tick), [`Sim::set_config`] and [`Sim::restart`]. Everything
/// else is read-only.
#[derive(Clone, Debug)]
pub struct Sim {
    tick: u32,
    seed: u64,
    config: SimConfig,
    map: Map,
    /// Where units can stand, for pathing. Rebuilt if the unit radius or
    /// shallow-water speed is retuned.
    nav: NavGrid,
    pathfinder: Pathfinder,
    units: Vec<Unit>,
    projectiles: Vec<Projectile>,
    next_projectile: u32,
    /// Events of the last step.
    events: Vec<Event>,
    outcome: Outcome,
    /// The tick the current round began at (restarts keep the tick going).
    round_start: u32,
    /// The outcome was decided by the time limit.
    timed_out: bool,
    /// Number of restarts. Unit ids of a restarted match use it as their
    /// generation, so ids from an earlier round never match.
    round: u32,
    rng: ChaCha8Rng,
}

/// What a unit does this tick, decided from its order before anyone moves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Intent {
    /// Stand still.
    Stay,
    /// Walk toward this point.
    Walk(Vec2),
    /// Stand, face this unit (an index into `units`) and fire when ready.
    Engage(usize),
}

impl Sim {
    /// A deathmatch with default tuning: rolling hills and
    /// [`UNITS_PER_SIDE`](crate::UNITS_PER_SIDE) units per team.
    pub fn new_deathmatch(seed: u64) -> Self {
        Self::new(seed, SimConfig::default())
    }

    /// A deathmatch with the given tuning, on the map generated from the
    /// seed.
    pub fn new(seed: u64, config: SimConfig) -> Self {
        let map = Map::generate(seed, &config.terrain, &config.map);
        Self::deathmatch_on(seed, config, map)
    }

    /// A deathmatch on the given map, which should be symmetric with the
    /// spawns clear, for tests and tools.
    pub fn deathmatch_on(seed: u64, config: SimConfig, map: Map) -> Self {
        let mut sim = Self::from_map(seed, config, map, Vec::new());
        sim.spawn_armies(crate::UNITS_PER_SIDE);
        sim
    }

    /// A sim on bare terrain (no features or water) with the given units,
    /// for tests and tools. Unit ids must be unique.
    pub fn from_units(seed: u64, config: SimConfig, terrain: Terrain, units: Vec<Unit>) -> Self {
        Self::from_map(seed, config, Map::bare(terrain), units)
    }

    /// A sim on the given map with the given units, for tests and tools.
    /// Unit ids must be unique.
    pub fn from_map(seed: u64, config: SimConfig, map: Map, units: Vec<Unit>) -> Self {
        Self {
            tick: 0,
            seed,
            nav: NavGrid::build(&map, &config),
            pathfinder: Pathfinder::default(),
            config,
            map,
            units,
            projectiles: Vec::new(),
            next_projectile: 0,
            events: Vec::new(),
            outcome: Outcome::Ongoing,
            round_start: 0,
            timed_out: false,
            round: 0,
            rng: ChaCha8Rng::seed_from_u64(seed),
        }
    }

    /// Starts the deathmatch over on the same terrain, with the current
    /// tuning. The tick keeps counting, so clients' clocks stay valid.
    pub fn restart(&mut self) {
        self.round += 1;
        self.units.clear();
        self.projectiles.clear();
        self.events.clear();
        self.outcome = Outcome::Ongoing;
        self.round_start = self.tick;
        self.timed_out = false;
        self.rng = ChaCha8Rng::seed_from_u64(self.seed);
        self.spawn_armies(crate::UNITS_PER_SIDE);
    }

    /// Spawns `per_side` units per team. Team A's units are laid out in a
    /// jittered grid facing east; team B's are their 180° rotation.
    fn spawn_armies(&mut self, per_side: usize) {
        let spawn = &self.config.spawn;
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
                    Team::B => rotate_half_turn(pos),
                };
                let id = UnitId::new(self.units.len() as u32, self.round);
                let unit = Unit::new(id, team.player(), pos, facing, &self.config.unit);
                self.units.push(unit);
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
        self.map.terrain()
    }

    pub fn map(&self) -> &Map {
        &self.map
    }

    /// How units' paths have been found so far (a diagnostic).
    pub fn path_stats(&self) -> crate::path::PathStats {
        self.pathfinder.stats()
    }

    /// Living units. Dead units are removed.
    pub fn units(&self) -> &[Unit] {
        &self.units
    }

    pub fn unit(&self, id: UnitId) -> Option<&Unit> {
        self.index_of(id).map(|i| &self.units[i])
    }

    pub fn projectiles(&self) -> &[Projectile] {
        &self.projectiles
    }

    /// What happened during the last [`Sim::step`].
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// Whether the outcome was decided by the time limit (and not by a
    /// wipe-out).
    pub fn timed_out(&self) -> bool {
        self.timed_out
    }

    /// The tick the current round began at.
    pub fn round_start(&self) -> u32 {
        self.round_start
    }

    /// Ticks left on the match clock, if there is a time limit.
    pub fn ticks_left(&self) -> Option<u32> {
        let limit = self.config.limits.time_limit_ticks()?;
        Some(limit.saturating_sub(self.tick - self.round_start))
    }

    /// A team's living units' HP, added up. Decides a match that runs out
    /// of time.
    pub fn total_hp(&self, team: Team) -> f32 {
        self.units
            .iter()
            .filter(|u| u.owner == team.player())
            .map(|u| u.hp)
            .sum()
    }

    /// Replaces the tuning between ticks (the live tuning UI). The terrain
    /// and map sections are ignored: the map can't change mid-match.
    /// Invalid values are rejected and nothing changes.
    pub fn set_config(&mut self, mut config: SimConfig) -> Result<(), String> {
        config.validate()?;
        config.terrain = self.config.terrain.clone();
        config.map = self.config.map.clone();
        for u in &mut self.units {
            u.hp = u.hp.min(config.unit.max_hp);
        }
        self.config = config;
        Ok(())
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

    /// Goals for a group move to `target`: each unit keeps its offset from
    /// the group centroid, compressed if the group is spread out.
    fn group_goals(&self, idx: &[usize], target: Vec2) -> Vec<Vec2> {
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
        idx.iter()
            .map(|&i| {
                let offset = (self.units[i].pos - centroid) * scale;
                self.map.terrain().clamp(target + offset, margin)
            })
            .collect()
    }

    /// Applies a player's command. Takes effect on the next [`Sim::step`].
    ///
    /// Unknown or unowned unit ids are dropped silently (logged at debug
    /// level), as are commands with non-finite targets and attacks on
    /// units that don't exist or aren't enemies.
    pub fn apply(&mut self, player: PlayerId, command: &Command) {
        match command {
            Command::Move { units, target } | Command::AttackMove { units, target } => {
                if !target.is_finite() {
                    log::debug!("{player:?} sent a non-finite move target; dropped");
                    return;
                }
                let idx = self.owned_indices(player, units);
                if idx.is_empty() {
                    return;
                }
                let goals = self.group_goals(&idx, *target);
                let attack = matches!(command, Command::AttackMove { .. });
                for (i, goal) in idx.into_iter().zip(goals) {
                    self.units[i].set_order(if attack {
                        Order::AttackMove(goal)
                    } else {
                        Order::MoveTo(goal)
                    });
                }
            }
            Command::Attack { units, target } => {
                match self.unit(*target) {
                    Some(t) if t.owner != player => {}
                    _ => {
                        log::debug!("{player:?} attacked {target:?}, not an enemy; dropped");
                        return;
                    }
                }
                for i in self.owned_indices(player, units) {
                    self.units[i].set_order(Order::Attack(*target));
                }
            }
            Command::Stop { units } => {
                for i in self.owned_indices(player, units) {
                    self.units[i].set_order(Order::Idle);
                }
            }
            Command::Hold { units } => {
                for i in self.owned_indices(player, units) {
                    self.units[i].set_order(Order::Hold);
                }
            }
        }
    }

    /// Advances the simulation by one tick ([`TICK_DT`] seconds).
    ///
    /// The order of work, which the rules depend on:
    ///
    /// 1. Cooldowns count down.
    /// 2. Every unit picks an intent from its order and the positions at
    ///    the start of the tick: stay, walk, or engage an enemy in range.
    /// 3. Walkers walk (slope-scaled); engaged units stand still and face
    ///    their target.
    /// 4. Separation and map clamping; crowd-stall arrival.
    /// 5. Engaged units with a ready cooldown fire, aimed at where their
    ///    target is now.
    /// 6. Projectiles fly and land, hitting or missing.
    /// 7. The dead are removed.
    /// 8. The outcome is checked: a wipe-out, or the time limit (more total
    ///    HP wins). Once decided, steps only advance the tick.
    pub fn step(&mut self) {
        self.tick += 1;
        self.events.clear();
        if self.outcome != Outcome::Ongoing {
            return;
        }

        // 1. Cooldowns. Snap float dust to zero, so a 1.5 s cooldown is
        //    exactly 30 ticks rather than sometimes 31.
        for u in &mut self.units {
            u.cooldown -= TICK_DT;
            if u.cooldown < 1e-4 {
                u.cooldown = 0.0;
            }
        }

        // 2. Intents, and paths for those who walk.
        let mut intents: Vec<Intent> = (0..self.units.len()).map(|i| self.intent(i)).collect();
        self.plan_paths(&mut intents);

        // 3. Walk or face the target.
        let mv = &self.config.movement;
        let flat_step = self.config.unit.move_speed * TICK_DT;
        let mut walked = vec![None; self.units.len()];
        for i in 0..self.units.len() {
            match intents[i] {
                Intent::Stay => {}
                Intent::Engage(t) => {
                    let to = self.units[t].pos - self.units[i].pos;
                    if to.length_squared() > 1e-8 {
                        self.units[i].facing = facing_of(to);
                    }
                }
                Intent::Walk(_) => {
                    let u = &mut self.units[i];
                    // Waypoints before the last are passed within a radius.
                    while u.path.len() > 1 && u.path[0].distance(u.pos) <= mv.waypoint_radius {
                        u.path.remove(0);
                    }
                    let Some(&target) = u.path.first() else {
                        continue;
                    };
                    let last = u.path.len() == 1;
                    let arrives =
                        last && matches!(u.order, Order::MoveTo(_) | Order::AttackMove(_));
                    let to = target - u.pos;
                    let dist = to.length();
                    if dist <= mv.arrive_radius {
                        if arrives {
                            u.set_order(Order::Idle);
                        } else if last {
                            // A chase that reached the end of its path
                            // plans again from here.
                            u.path.clear();
                            u.path_goal = None;
                        }
                        continue;
                    }
                    let dir = to / dist;
                    let step = walk_step(&self.map, &self.config, u.pos, dir, flat_step, dist);
                    u.pos += dir * step;
                    u.facing = facing_of(dir);
                    if !arrives {
                        walked[i] = Some((target, dist, step, false));
                        continue;
                    }
                    if dist - step <= mv.arrive_radius {
                        u.set_order(Order::Idle);
                    } else {
                        walked[i] = Some((target, dist, step, true));
                    }
                }
            }
        }

        // 4. Push overlapping units apart, then out of obstacles, then keep
        //    everyone on the map. A unit near its goal that the crowd
        //    stopped from making progress has arrived as well as it can.
        self.separate();
        let radius = self.config.unit.radius;
        for u in &mut self.units {
            u.pos = self.map.resolve_circle(u.pos, radius);
            u.pos = self.map.terrain().clamp(u.pos, radius);
        }
        let mv = &self.config.movement;
        for (u, walked) in self.units.iter_mut().zip(&walked) {
            let Some((target, before, step, arrives)) = *walked else {
                continue;
            };
            let after = target.distance(u.pos);
            let stalled = before - after < mv.stall_fraction * step;
            if arrives && after < mv.crowd_arrive_radius && stalled {
                u.set_order(Order::Idle);
                continue;
            }
            // Stuck against something the path didn't expect (a crowd, a
            // corner): count it, and plan again after a while.
            u.stalled = if stalled { u.stalled + 1 } else { 0 };
        }

        // 5. Fire.
        for (i, intent) in intents.iter().enumerate() {
            if let Intent::Engage(t) = *intent
                && self.units[i].cooldown <= 0.0
            {
                self.fire(i, t);
            }
        }

        // 6. Projectiles fly and land.
        self.advance_projectiles();

        // 7. The dead.
        let events = &mut self.events;
        self.units.retain(|u| {
            let alive = u.hp > 0.0;
            if !alive {
                events.push(Event::Died { unit: u.id });
            }
            alive
        });

        // 8. Outcome.
        let alive = |team: Team| self.units.iter().any(|u| u.owner == team.player());
        self.outcome = match (alive(Team::A), alive(Team::B)) {
            (true, true) => Outcome::Ongoing,
            (true, false) => Outcome::Won(Team::A),
            (false, true) => Outcome::Won(Team::B),
            (false, false) => Outcome::Draw,
        };
        if self.outcome == Outcome::Ongoing && self.ticks_left() == Some(0) {
            let (a, b) = (self.total_hp(Team::A), self.total_hp(Team::B));
            self.timed_out = true;
            self.outcome = if a > b {
                Outcome::Won(Team::A)
            } else if b > a {
                Outcome::Won(Team::B)
            } else {
                Outcome::Draw
            };
        }
    }

    /// What unit `i` does this tick (step 2 of [`Sim::step`]). May turn an
    /// attack on a dead target into `Idle`.
    fn intent(&mut self, i: usize) -> Intent {
        let pos = self.units[i].pos;
        match self.units[i].order {
            Order::Idle | Order::Hold => self
                .nearest_enemy_in_range(i)
                .map_or(Intent::Stay, Intent::Engage),
            Order::MoveTo(goal) => Intent::Walk(goal),
            Order::AttackMove(goal) => self
                .nearest_enemy_in_range(i)
                .map_or(Intent::Walk(goal), Intent::Engage),
            Order::Attack(target) => match self.index_of(target) {
                Some(t) => {
                    let range = self.config.unit.attack_range;
                    let to = self.units[t].pos;
                    if to.distance_squared(pos) <= range * range && !self.map.shot_blocked(pos, to)
                    {
                        Intent::Engage(t)
                    } else {
                        Intent::Walk(self.units[t].pos)
                    }
                }
                None => {
                    self.units[i].set_order(Order::Idle);
                    self.intent(i)
                }
            },
        }
    }

    /// Makes sure every walking unit has a path to its goal (step 2 of
    /// [`Sim::step`]). A unit plans again when its goal changed (for a
    /// chase: moved more than `repath_distance`), its path ran out, or it
    /// has been stuck for `stuck_ticks`. Each player plans at most
    /// `path_budget` paths per tick, in unit order; a unit over budget
    /// keeps its old path, or stands still for a tick if it has none.
    fn plan_paths(&mut self, intents: &mut [Intent]) {
        if !self.nav.matches(&self.config) {
            self.nav = NavGrid::build(&self.map, &self.config);
        }
        self.pathfinder.begin_tick();
        let mv = &self.config.movement;
        let mut budget = [mv.path_budget; 2];
        for (i, intent) in intents.iter_mut().enumerate() {
            let Intent::Walk(goal) = *intent else {
                continue;
            };
            let u = &self.units[i];
            let chase = matches!(u.order, Order::Attack(_));
            let fresh = match u.path_goal {
                Some(g) if chase => g.distance(goal) <= mv.repath_distance,
                Some(g) => g == goal,
                None => false,
            };
            if fresh && !u.path.is_empty() && u.stalled < mv.stuck_ticks {
                continue;
            }
            let b = &mut budget[(u.owner.0 as usize).min(1)];
            if *b == 0 {
                if u.path.is_empty() {
                    *intent = Intent::Stay;
                }
                continue;
            }
            *b -= 1;
            let path = self
                .pathfinder
                .find(&self.map, &self.nav, &self.config, u.pos, goal);
            let u = &mut self.units[i];
            u.path = path;
            u.path_goal = Some(goal);
            u.stalled = 0;
            if u.path.is_empty() {
                // Already there (or nowhere to go).
                if matches!(u.order, Order::MoveTo(_) | Order::AttackMove(_)) {
                    u.set_order(Order::Idle);
                }
                *intent = Intent::Stay;
            }
        }
    }

    /// The nearest enemy of unit `i` within attack range (2D) with a clear
    /// line of fire, if any. Ties go to the lowest index.
    fn nearest_enemy_in_range(&self, i: usize) -> Option<usize> {
        let me = &self.units[i];
        let range_sq = self.config.unit.attack_range.powi(2);
        let mut best: Option<(usize, f32)> = None;
        for (j, other) in self.units.iter().enumerate() {
            if other.owner == me.owner {
                continue;
            }
            let d = other.pos.distance_squared(me.pos);
            if d <= range_sq
                && best.is_none_or(|(_, b)| d < b)
                && !self.map.shot_blocked(me.pos, other.pos)
            {
                best = Some((j, d));
            }
        }
        best.map(|(j, _)| j)
    }

    /// Unit `i` fires at unit `t`.
    fn fire(&mut self, i: usize, t: usize) {
        let combat = &self.config.combat;
        let (shooter, target) = (&self.units[i], &self.units[t]);
        let from = self.map.terrain().surface_point(shooter.pos) + Vec3::Y * combat.muzzle_height;
        let aim = self.map.terrain().surface_point(target.pos) + Vec3::Y * combat.aim_height;
        let dh =
            self.map.terrain().height_at(shooter.pos) - self.map.terrain().height_at(target.pos);
        let id = ProjectileId(self.next_projectile);
        self.next_projectile += 1;
        self.projectiles.push(Projectile {
            id,
            owner: shooter.owner,
            target: target.id,
            pos: from,
            aim,
            damage: elevation_damage(self.config.unit.base_damage, dh, combat),
        });
        self.events.push(Event::Fired {
            unit: shooter.id,
            projectile: id,
        });
        self.units[i].cooldown = self.config.unit.attack_cooldown;
    }

    /// Moves projectiles one tick and resolves those that land.
    fn advance_projectiles(&mut self) {
        let step = self.config.unit.projectile_speed * TICK_DT;
        let hit_radius = self.config.unit.radius + self.config.combat.hit_slack;
        let mut projectiles = std::mem::take(&mut self.projectiles);
        projectiles.retain_mut(|p| {
            let to = p.aim - p.pos;
            let dist = to.length();
            if dist > step {
                p.pos += to / dist * step;
                return true;
            }
            p.pos = p.aim;
            let aim = Vec2::new(p.aim.x, p.aim.z);
            let event = match self.index_of(p.target) {
                Some(t) if self.units[t].pos.distance_squared(aim) <= hit_radius * hit_radius => {
                    self.units[t].hp -= p.damage;
                    Event::Hit {
                        projectile: p.id,
                        target: p.target,
                        damage: p.damage,
                    }
                }
                _ => Event::Missed { projectile: p.id },
            };
            self.events.push(event);
            false
        });
        self.projectiles = projectiles;
    }

    /// Pairwise separation: each overlapping pair is pushed apart along the
    /// line between them. Pushes within a pass are computed from the same
    /// positions and summed in fixed point, so the result doesn't depend on
    /// unit order at all, not even through float rounding. That keeps a
    /// mirrored battle an exact mirror.
    fn separate(&mut self) {
        /// Fixed-point steps per meter (about a micrometer each).
        const FIXED: f32 = (1 << 20) as f32;
        let quantize = |v: Vec2| [(v.x * FIXED).round() as i64, (v.y * FIXED).round() as i64];
        let mv = &self.config.movement;
        let min_dist = 2.0 * self.config.unit.radius;
        let n = self.units.len();
        let mut push = vec![[0i64; 2]; n];
        for _ in 0..mv.separation_iterations {
            push.fill([0; 2]);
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
                    let [qx, qz] = quantize(dir * half);
                    push[i][0] -= qx;
                    push[i][1] -= qz;
                    push[j][0] += qx;
                    push[j][1] += qz;
                }
            }
            for (u, p) in self.units.iter_mut().zip(&push) {
                if p[0] != 0 || p[1] != 0 {
                    u.pos += Vec2::new(p[0] as f32, p[1] as f32) / FIXED;
                }
            }
        }
    }
}

/// How far a unit at `pos` walks this tick in direction `dir`: the flat
/// step scaled by the slope multiplier (and the shallow-water multiplier in
/// shallow water), never past `dist`. Both are sampled at the middle of the
/// step.
fn walk_step(
    map: &Map,
    config: &SimConfig,
    pos: Vec2,
    dir: Vec2,
    flat_step: f32,
    dist: f32,
) -> f32 {
    let mid = pos + dir * (0.5 * flat_step.min(dist));
    let grade = map.terrain().gradient_at(mid).dot(dir);
    let mut mult = slope_speed_multiplier(grade, &config.slope);
    if map.ground_at(mid) == Ground::Shallow {
        mult *= config.movement.shallow_speed_mult;
    }
    (flat_step * mult).min(dist)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::SpawnParams;

    /// A deathmatch on bare rolling hills: no features or river, so these
    /// steering tests aren't about obstacles.
    fn deathmatch() -> Sim {
        let config = SimConfig::default();
        let map = Map::bare(Terrain::generate_rolling_hills(1, &config.terrain));
        Sim::deathmatch_on(1, config, map)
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
        let (a, b) = sim.units().split_at(crate::UNITS_PER_SIDE);
        for (ua, ub) in a.iter().zip(b) {
            assert_eq!(ua.owner, PlayerId(0));
            assert_eq!(ub.owner, PlayerId(1));
            assert_eq!(ub.pos, rotate_half_turn(ua.pos));
            assert!(sim.terrain().height_at(ua.pos) == sim.terrain().height_at(ub.pos));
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
        // No noise: only the north–south ridge is left, which is level along
        // the unit's path, so the walk is at full speed.
        config.terrain.noise_amplitude = 0.0;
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
            // Units share one path and fan out to their own goals near the
            // end, so the last to arrive may settle a little off in the
            // crowd.
            let err = ((b - centroid) - (a - new_centroid)).length();
            assert!(err < 1.0, "offset off by {err}");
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
        let h = sim.terrain().half_extent();
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: left.to_vec(),
                target: Vec2::new(30.0 - h, 30.0 - h),
            },
        );
        sim.apply(
            PlayerId(0),
            &Command::Move {
                units: right.to_vec(),
                target: Vec2::new(30.0 - h, h - 30.0),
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
        let h = sim.terrain().half_extent();
        let r = sim.config().unit.radius;
        for (p, target) in [
            (PlayerId(0), Vec2::splat(-h - 50.0)),
            (PlayerId(1), Vec2::new(h + 50.0, 0.0)),
        ] {
            let ids = team_ids(&sim, p);
            sim.apply(p, &Command::Move { units: ids, target });
        }
        for _ in 0..1000 {
            sim.step();
            for u in sim.units() {
                assert!(
                    u.pos.cmpge(Vec2::splat(-h + r - 1e-4)).all()
                        && u.pos.cmple(Vec2::splat(h - r + 1e-4)).all(),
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
                            target: Vec2::new(-8.0, -28.0),
                        },
                    );
                }
                if t == 40 {
                    sim.apply(
                        PlayerId(1),
                        &Command::Move {
                            units: b[..7].to_vec(),
                            target: Vec2::new(-3.0, -18.0),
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

    /// A point on the 128 m test maps, given in corner coordinates
    /// (`0..128`) for readability.
    fn at(x: f32, z: f32) -> Vec2 {
        Vec2::new(x, z) - Vec2::splat(64.0)
    }

    /// One unit of team A on a 128 m map with `h` as the terrain, and one
    /// enemy far away in a corner so the match isn't over.
    fn lone_unit(h: impl Fn(Vec2) -> f32, pos: Vec2) -> Sim {
        let config = SimConfig::default();
        let unit = Unit::new(UnitId::new(0, 0), PlayerId(0), pos, 0.0, &config.unit);
        let enemy = Unit::new(
            UnitId::new(1, 0),
            PlayerId(1),
            at(2.0, 2.0),
            0.0,
            &config.unit,
        );
        Sim::from_units(0, config, Terrain::from_fn(128, 1.0, h), vec![unit, enemy])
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
        let start = at(40.0, 64.0);
        let t = crate::stats::SlopeTuning::default();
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
        let mut sim = lone_unit(|p| 2.0 * p.x, at(20.0, 64.0));
        let ticks = ticks_to_walk(&mut sim, at(40.0, 64.0));
        let expected = expected_ticks(&sim, 20.0, sim.config().slope.min_speed_mult);
        assert!(ticks.abs_diff(expected) <= 1, "{ticks} vs {expected}");
    }
}
