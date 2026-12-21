//! `hills-ai`: the computer opponent.
//!
//! An [`Ai`] reads the [`Sim`] and returns ordinary [`Command`]s for its
//! team, the same ones a player sends; the server applies them with the same
//! validation (M3 decisions 7 and 8). It never touches sim state.
//!
//! The plan, in order:
//!
//! 1. **Gather** on a piece of high ground on its own side that it can reach
//!    before the enemy (attack-moving, so it fights if caught on the way).
//! 2. **Hold** there. Units shoot what comes into range.
//! 3. **Engage** (attack-move at the enemy) when it is clearly stronger,
//!    when the enemy comes close without being below it, or when it has
//!    waited [`AiConfig::patience_ticks`].
//!
//! Throughout, each unit focuses the weakest enemy in its range, badly
//! damaged units step back away from the fight, and (with
//! [`AiConfig::kite`]) units step back while reloading if an enemy is too
//! close.
//!
//! ## Mirror fairness
//!
//! Two AIs with the same seed on a mirrored map play exact mirror images
//! (done-when M3a.1 extended to the AI). Each AI works in its own *view*:
//! world positions times `+1` for team A and `-1` for team B, so both see
//! their army starting on the `-x` side. Negation is exact in floating
//! point, the sim's map lookups are mirror-exact, and the RNG is seeded by
//! the seed alone (not the team), so both AIs compute the same numbers and
//! issue mirrored commands.

use hills_sim::{Command, Ground, Order, Sim, TICK_DT, Team, Unit, UnitId, Vec2, rules};
use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;

/// Every AI threshold. Distances in meters, times in ticks unless noted.
#[derive(Clone, Debug, PartialEq)]
pub struct AiConfig {
    /// The server calls [`Ai::think`] every this many ticks.
    pub think_ticks: u32,

    // --- Choosing where to gather ---
    /// Rally candidates lie this far or more from the center line, on the
    /// AI's own side...
    pub rally_min_x: f32,
    /// ...and at most this far.
    pub rally_max_x: f32,
    /// Candidates span `-rally_max_z..=rally_max_z` across the map.
    pub rally_max_z: f32,
    /// Spacing of the candidate grid.
    pub rally_step: f32,
    /// A candidate needs open ground (no water, no obstacles) within this
    /// radius, room for the army to stand. Its height is the mean over that
    /// disk, so plateaus beat spikes.
    pub rally_clear_radius: f32,
    /// Score per meter of height.
    pub height_weight: f32,
    /// Score lost per meter of distance from the army.
    pub distance_weight: f32,
    /// A candidate counts as reachable first if the army's distance to it is
    /// at most this fraction of the enemy's.
    pub reach_ratio: f32,
    /// The rally point is picked at random (seeded) among candidates whose
    /// score is within this much of the best.
    pub rally_choice_slack: f32,

    // --- When to move on ---
    /// Gathering is done when the army's centroid is this close to the
    /// rally point...
    pub gather_radius: f32,
    /// ...or after this many ticks.
    pub gather_timeout_ticks: u32,
    /// Engage after holding this many ticks, whatever the enemy does.
    pub patience_ticks: u32,
    /// Engage when the enemy's centroid is this close to ours...
    pub engage_distance: f32,
    /// ...unless we stand at least this many meters higher on average (then
    /// keep holding and let them climb).
    pub hold_height_advantage: f32,
    /// Engage when our total HP is more than this times the enemy's.
    pub advantage_ratio: f32,
    /// While engaging, re-aim the attack-move when the enemy's centroid has
    /// moved this far.
    pub reissue_distance: f32,

    // --- Micro ---
    /// Each unit attacks the weakest enemy in its range that the shots
    /// already flying at it won't kill (instead of leaving it to the sim's
    /// nearest-enemy auto-targeting).
    pub focus_fire: bool,
    /// Units below this fraction of max HP stop advancing...
    pub retreat_hp: f32,
    /// ...as long as at least this fraction of the army is above it (to
    /// cover them; otherwise everyone fights)...
    pub retreat_cover: f32,
    /// ...and step back when an enemy is within attack range plus this.
    pub retreat_margin: f32,
    /// A retreating unit goes this far behind the army's centroid (away from
    /// the enemy's).
    pub retreat_distance: f32,
    /// Step back while reloading when an enemy is closer than
    /// `kite_distance`. Off by default: units engage at full range, so it
    /// rarely triggers (19 of 20 matches against the same AI without it
    /// played out identically).
    pub kite: bool,
    pub kite_distance: f32,
    pub kite_step: f32,
    /// "Reloading" means at least this many seconds of cooldown left.
    pub kite_min_cooldown: f32,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            think_ticks: 5,
            rally_min_x: 10.0,
            rally_max_x: 70.0,
            rally_max_z: 90.0,
            rally_step: 6.0,
            rally_clear_radius: 5.0,
            height_weight: 1.0,
            distance_weight: 0.08,
            reach_ratio: 0.8,
            rally_choice_slack: 0.5,
            gather_radius: 6.0,
            gather_timeout_ticks: 900,
            patience_ticks: 600,
            engage_distance: 36.0,
            hold_height_advantage: 1.0,
            advantage_ratio: 1.3,
            reissue_distance: 5.0,
            focus_fire: true,
            retreat_hp: 0.3,
            retreat_cover: 0.4,
            retreat_margin: 3.0,
            retreat_distance: 8.0,
            kite: false,
            kite_distance: 12.0,
            kite_step: 3.0,
            kite_min_cooldown: 0.5,
        }
    }
}

/// Where the AI is in its plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// Hasn't thought yet.
    Start,
    /// Walking to the rally point, since this tick.
    Gather { since: u32 },
    /// At the rally point, since this tick.
    Hold { since: u32 },
    /// Attack-moving at the enemy.
    Engage,
}

/// One army's summary, in the AI's view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Army {
    pub count: usize,
    pub centroid: Vec2,
    /// Mean distance from the centroid.
    pub spread: f32,
    pub hp: f32,
    /// Mean terrain height under the units.
    pub height: f32,
}

impl Army {
    fn of(units: &[&Unit], view: f32, sim: &Sim) -> Self {
        let n = units.len().max(1) as f32;
        let mut sum = Vec2::ZERO;
        let (mut hp, mut height) = (0.0, 0.0);
        for u in units {
            sum += u.pos * view;
            hp += u.hp;
            height += sim.terrain().height_at(u.pos);
        }
        let centroid = sum / n;
        let spread = units
            .iter()
            .map(|u| (u.pos * view).distance(centroid))
            .sum::<f32>()
            / n;
        Self {
            count: units.len(),
            centroid,
            spread,
            hp,
            height: height / n,
        }
    }
}

/// The computer player for one team.
pub struct Ai {
    team: Team,
    seed: u64,
    config: AiConfig,
    rng: ChaCha8Rng,
    /// `+1` for team A, `-1` for team B: world = view × this, and back.
    view: f32,
    phase: Phase,
    /// The rally point, in view coordinates.
    rally: Vec2,
    /// Where the last engage attack-move was aimed (view coordinates).
    advance: Option<Vec2>,
}

impl Ai {
    /// An AI for `team`. Two AIs with the same `seed` and config on a
    /// mirrored map play mirror images of each other.
    pub fn new(team: Team, seed: u64, config: AiConfig) -> Self {
        Self {
            team,
            seed,
            rng: ChaCha8Rng::seed_from_u64(seed ^ 0x6169_u64.rotate_left(48)),
            view: match team {
                Team::A => 1.0,
                Team::B => -1.0,
            },
            config,
            phase: Phase::Start,
            rally: Vec2::ZERO,
            advance: None,
        }
    }

    /// The seed its random choices come from.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn team(&self) -> Team {
        self.team
    }

    pub fn config(&self) -> &AiConfig {
        &self.config
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The rally point in world coordinates (meaningless before the first
    /// [`think`](Self::think)).
    pub fn rally(&self) -> Vec2 {
        self.rally * self.view
    }

    /// Whether the server should call [`think`](Self::think) this tick.
    pub fn due(&self, tick: u32) -> bool {
        tick.is_multiple_of(self.config.think_ticks.max(1))
    }

    /// Looks at the sim and returns this team's commands. Commands that
    /// wouldn't change anything are left out.
    pub fn think(&mut self, sim: &Sim) -> Vec<Command> {
        let me = self.team.player();
        let ours: Vec<&Unit> = sim.units().iter().filter(|u| u.owner == me).collect();
        let theirs: Vec<&Unit> = sim.units().iter().filter(|u| u.owner != me).collect();
        if ours.is_empty() || theirs.is_empty() {
            return Vec::new();
        }
        let own = Army::of(&ours, self.view, sim);
        let enemy = Army::of(&theirs, self.view, sim);
        let tick = sim.tick();
        let mut out = Vec::new();

        // Strategy.
        match self.phase {
            Phase::Start => {
                self.rally = self.choose_rally(sim, &own, &enemy);
                self.phase = Phase::Gather { since: tick };
                out.push(Command::AttackMove {
                    units: ours.iter().map(|u| u.id).collect(),
                    target: self.rally * self.view,
                });
            }
            Phase::Gather { since } => {
                if own.centroid.distance(self.rally) <= self.config.gather_radius
                    || tick.saturating_sub(since) >= self.config.gather_timeout_ticks
                {
                    self.phase = Phase::Hold { since: tick };
                }
            }
            Phase::Hold { since } => {
                if self.should_engage(&own, &enemy, tick.saturating_sub(since)) {
                    self.phase = Phase::Engage;
                }
            }
            Phase::Engage => {}
        }
        let started = matches!(out.first(), Some(Command::AttackMove { .. }));

        // Tactics, unit by unit.
        let max_hp = sim.config().unit.max_hp;
        let range = sim.config().unit.attack_range;
        let mut advance = Vec::new();
        let mut gather = Vec::new();
        let mut stop = Vec::new();
        let mut attacks: Vec<(UnitId, Vec<UnitId>)> = Vec::new();
        let mut moves = Vec::new();
        let retarget = match (self.phase, self.advance) {
            (Phase::Engage, Some(prev)) => {
                prev.distance(enemy.centroid) > self.config.reissue_distance
            }
            (Phase::Engage, None) => true,
            _ => false,
        };
        // Damage already flying at each enemy, then also shots our units
        // will fire before the next think, as they are assigned.
        let mut pending = vec![0.0_f32; theirs.len()];
        for p in sim.projectiles().iter().filter(|p| p.owner == me) {
            if let Some(i) = theirs.iter().position(|e| e.id == p.target) {
                pending[i] += p.damage;
            }
        }
        let window = self.config.think_ticks as f32 * TICK_DT;
        let base_damage = sim.config().unit.base_damage;
        let low_hp = self.config.retreat_hp * max_hp;
        let healthy = ours.iter().filter(|u| u.hp >= low_hp).count();
        let may_retreat = healthy as f32 >= self.config.retreat_cover * ours.len() as f32;
        for u in &ours {
            let pos = u.pos * self.view;
            let nearest = theirs
                .iter()
                .map(|e| (e, (e.pos * self.view).distance(pos)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let Some((threat, threat_dist)) = nearest else {
                continue;
            };
            let away = (pos - threat.pos * self.view).normalize_or_zero();
            let low = may_retreat && u.hp < low_hp;
            let moving = matches!(u.order, Order::MoveTo(_));

            if low && threat_dist <= range + self.config.retreat_margin {
                // Behind the group: past our centroid, on the side away from
                // the enemy's.
                if !moving {
                    let back = (own.centroid - enemy.centroid).normalize_or_zero();
                    moves.push((u.id, own.centroid + back * self.config.retreat_distance));
                }
                continue;
            }
            if self.config.kite
                && threat_dist < self.config.kite_distance
                && u.cooldown >= self.config.kite_min_cooldown
            {
                if !moving {
                    moves.push((u.id, pos + away * self.config.kite_step));
                }
                continue;
            }
            if self.config.focus_fire
                && let Some(t) = focus_target(sim, u, &theirs, &pending, range)
            {
                let target = theirs[t].id;
                if u.cooldown <= window {
                    let dh =
                        sim.terrain().height_at(u.pos) - sim.terrain().height_at(theirs[t].pos);
                    pending[t] += rules::elevation_damage(base_damage, dh, &sim.config().combat);
                }
                if u.order != Order::Attack(target) {
                    match attacks.iter_mut().find(|(t, _)| *t == target) {
                        Some((_, units)) => units.push(u.id),
                        None => attacks.push((target, vec![u.id])),
                    }
                }
                continue;
            }
            if started {
                continue;
            }
            match self.phase {
                Phase::Engage if !low => {
                    if retarget || !matches!(u.order, Order::AttackMove(_)) {
                        advance.push(u.id);
                    }
                }
                Phase::Gather { .. } if matches!(u.order, Order::Idle | Order::Attack(_)) => {
                    gather.push(u.id);
                }
                Phase::Hold { .. } | Phase::Engage if matches!(u.order, Order::Attack(_)) => {
                    // Its target ran out of range: don't chase it off the
                    // hill (or, if low, into the fight).
                    stop.push(u.id);
                }
                _ => {}
            }
        }

        for (target, units) in attacks {
            out.push(Command::Attack { units, target });
        }
        for (id, to) in moves {
            out.push(Command::Move {
                units: vec![id],
                target: to * self.view,
            });
        }
        if !stop.is_empty() {
            out.push(Command::Stop { units: stop });
        }
        if !gather.is_empty() {
            out.push(Command::AttackMove {
                units: gather,
                target: self.rally * self.view,
            });
        }
        if !advance.is_empty() {
            self.advance = Some(enemy.centroid);
            out.push(Command::AttackMove {
                units: advance,
                target: enemy.centroid * self.view,
            });
        }
        out
    }

    fn should_engage(&self, own: &Army, enemy: &Army, held: u32) -> bool {
        let c = &self.config;
        own.hp > enemy.hp * c.advantage_ratio
            || held >= c.patience_ticks
            || (own.centroid.distance(enemy.centroid) <= c.engage_distance
                && own.height - enemy.height < c.hold_height_advantage)
    }

    /// The best-scoring open, high spot on our side that we reach first.
    /// Falls back to where the army stands.
    fn choose_rally(&mut self, sim: &Sim, own: &Army, enemy: &Army) -> Vec2 {
        let c = &self.config;
        let map = sim.map();
        let r = c.rally_clear_radius;
        // Offsets in a disk, 1 m apart.
        let steps = r.floor() as i32;
        let disk: Vec<Vec2> = (-steps..=steps)
            .flat_map(|dz| (-steps..=steps).map(move |dx| Vec2::new(dx as f32, dz as f32)))
            .filter(|o| o.length() <= r)
            .collect();
        let mut scored = Vec::new();
        let nx = ((c.rally_max_x - c.rally_min_x) / c.rally_step).floor() as i32;
        let nz = (2.0 * c.rally_max_z / c.rally_step).floor() as i32;
        for ix in 0..=nx {
            for iz in 0..=nz {
                let q = Vec2::new(
                    -(c.rally_min_x + ix as f32 * c.rally_step),
                    -c.rally_max_z + iz as f32 * c.rally_step,
                );
                let d_own = own.centroid.distance(q);
                if d_own > enemy.centroid.distance(q) * c.reach_ratio {
                    continue;
                }
                let mut height = 0.0;
                let mut open = true;
                for o in &disk {
                    let w = (q + *o) * self.view;
                    if map.ground_at(w) != Ground::Open {
                        open = false;
                        break;
                    }
                    height += map.terrain().height_at(w);
                }
                if !open {
                    continue;
                }
                let height = height / disk.len() as f32;
                scored.push((q, height * c.height_weight - d_own * c.distance_weight));
            }
        }
        let Some(best) = scored.iter().map(|s| s.1).reduce(f32::max) else {
            return own.centroid;
        };
        let near: Vec<Vec2> = scored
            .iter()
            .filter(|s| s.1 >= best - c.rally_choice_slack)
            .map(|s| s.0)
            .collect();
        near[self.rng.random_range(0..near.len())]
    }
}

/// The enemy in `u`'s range, with a clear line of fire, to focus.
///
/// Enemies that the damage already flying at them (`pending`, by index in
/// `theirs`) will kill are skipped: piling more shots on them is overkill.
/// Among the rest, standing enemies come first (a walking target, such as
/// one retreating, often dodges: shots fly to where it was), then the least
/// HP left after pending damage, then the nearer, then the earlier in the
/// sim's unit order. Returns the index in `theirs`.
fn focus_target(
    sim: &Sim,
    u: &Unit,
    theirs: &[&Unit],
    pending: &[f32],
    range: f32,
) -> Option<usize> {
    let range_sq = range * range;
    theirs
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let left = e.hp - pending[i];
            let d = e.pos.distance_squared(u.pos);
            (left > 0.0 && d <= range_sq && !sim.map().shot_blocked(u.pos, e.pos)).then_some((
                i,
                left,
                d,
                matches!(e.order, Order::MoveTo(_)),
            ))
        })
        .min_by(|a, b| {
            a.3.cmp(&b.3)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.total_cmp(&b.2))
        })
        .map(|(i, ..)| i)
}
