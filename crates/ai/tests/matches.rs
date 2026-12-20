//! Whole matches with the AI (done-when M3b.4).

use hills_ai::{Ai, AiConfig};
use hills_sim::{Command, Outcome, Sim, Team, Unit, Vec2};

/// Tick limit for a match: five minutes of game time.
const LIMIT: u32 = 6000;

/// What controls team B.
#[derive(Clone, Copy)]
enum Opponent {
    /// Never ordered; idle units still shoot what comes into range.
    Passive,
    /// The M2 behavior: one attack-move to the map center.
    AttackMoveCenter,
    /// Another AI with the same seed.
    Ai,
}

struct Result {
    outcome: Outcome,
    ticks: u32,
    survivors: usize,
}

fn team(sim: &Sim, team: Team) -> Vec<&Unit> {
    sim.units()
        .iter()
        .filter(|u| u.owner == team.player())
        .collect()
}

/// Plays a match with the AI as team A, calling `each_tick` after every
/// step.
fn play_with(seed: u64, opponent: Opponent, mut each_tick: impl FnMut(&Sim)) -> Result {
    let mut sim = Sim::new_deathmatch(seed);
    let mut a = Ai::new(Team::A, seed, AiConfig::default());
    let mut b = Ai::new(Team::B, seed, AiConfig::default());
    if let Opponent::AttackMoveCenter = opponent {
        let units = team(&sim, Team::B).iter().map(|u| u.id).collect();
        sim.apply(
            Team::B.player(),
            &Command::AttackMove {
                units,
                target: Vec2::ZERO,
            },
        );
    }
    while sim.tick() < LIMIT && sim.outcome() == Outcome::Ongoing {
        if a.due(sim.tick()) {
            let ca = a.think(&sim);
            let cb = match opponent {
                Opponent::Ai => b.think(&sim),
                _ => Vec::new(),
            };
            apply(&mut sim, Team::A, ca);
            apply(&mut sim, Team::B, cb);
        }
        sim.step();
        each_tick(&sim);
    }
    let survivors = sim.units().len();
    Result {
        outcome: sim.outcome(),
        ticks: sim.tick(),
        survivors,
    }
}

fn apply(sim: &mut Sim, team: Team, commands: Vec<Command>) {
    for c in &commands {
        sim.apply(team.player(), c);
    }
}

/// Both AIs think about the same state, then their commands apply (as in
/// the server).
fn think_all(sim: &mut Sim, ais: &mut [Ai; 2]) {
    if !ais[0].due(sim.tick()) {
        return;
    }
    let commands = ais.each_mut().map(|ai| ai.think(sim));
    for (ai, c) in ais.iter().zip(commands) {
        apply(sim, ai.team(), c);
    }
}

fn play(seed: u64, opponent: Opponent) -> Result {
    play_with(seed, opponent, |_| {})
}

#[test]
fn ai_beats_a_passive_army() {
    for seed in 0..10 {
        let r = play(seed, Opponent::Passive);
        assert_eq!(
            r.outcome,
            Outcome::Won(Team::A),
            "seed {seed}: {:?} after {} ticks",
            r.outcome,
            r.ticks
        );
        eprintln!(
            "seed {seed}: beat passive at tick {} with {} left",
            r.ticks, r.survivors
        );
    }
}

#[test]
fn ai_beats_the_m2_behavior_on_most_seeds() {
    let mut wins = 0;
    for seed in 0..20 {
        let r = play(seed, Opponent::AttackMoveCenter);
        eprintln!(
            "seed {seed}: {:?} at tick {}, {} left",
            r.outcome, r.ticks, r.survivors
        );
        if r.outcome == Outcome::Won(Team::A) {
            wins += 1;
        }
    }
    eprintln!("AI beat attack-move-to-center on {wins}/20 seeds");
    assert!(wins >= 15, "AI won only {wins}/20");
}

#[test]
fn mirrored_ai_battles_end_and_stay_exact_mirrors() {
    let mut draws = 0;
    for seed in 0..10 {
        let r = play_with(seed, Opponent::Ai, |sim| {
            let (a, b) = (team(sim, Team::A), team(sim, Team::B));
            assert_eq!(a.len(), b.len(), "seed {seed} tick {}", sim.tick());
            for (ua, ub) in a.iter().zip(&b) {
                assert_eq!(ua.pos, -ub.pos, "seed {seed} tick {}", sim.tick());
                assert_eq!(ua.hp, ub.hp, "seed {seed} tick {}", sim.tick());
            }
        });
        eprintln!("seed {seed}: AI vs AI {:?} at tick {}", r.outcome, r.ticks);
        assert_ne!(r.outcome, Outcome::Ongoing, "seed {seed}: no result");
        if r.outcome == Outcome::Draw {
            draws += 1;
        }
    }
    assert_eq!(draws, 10);
}

#[test]
fn ai_battles_with_different_seeds_end() {
    for seed in 0..10 {
        let mut sim = Sim::new_deathmatch(seed);
        let mut ais = [
            Ai::new(Team::A, seed, AiConfig::default()),
            Ai::new(Team::B, seed + 1000, AiConfig::default()),
        ];
        while sim.tick() < LIMIT && sim.outcome() == Outcome::Ongoing {
            think_all(&mut sim, &mut ais);
            sim.step();
        }
        eprintln!("seed {seed}: {:?} at tick {}", sim.outcome(), sim.tick());
        assert_ne!(sim.outcome(), Outcome::Ongoing, "seed {seed}: no result");
    }
}

#[test]
fn rally_is_on_our_side_and_higher_than_the_spawn() {
    for seed in 0..10 {
        let sim = Sim::new_deathmatch(seed);
        for t in [Team::A, Team::B] {
            let mut ai = Ai::new(t, seed, AiConfig::default());
            ai.think(&sim);
            let rally = ai.rally();
            let spawn = sim.config().terrain.spawn_center(t);
            assert!(
                rally.x * spawn.x > 0.0,
                "seed {seed} {t:?}: rally {rally} not on the spawn's side"
            );
            let h = |p| sim.terrain().height_at(p);
            assert!(
                h(rally) >= h(spawn),
                "seed {seed} {t:?}: rally {rally} lower than the spawn"
            );
        }
    }
}

/// Win rates of the default AI (team A) against copies with one feature
/// turned off, recorded in the M3 plan. `cargo test -p hills-ai --release
/// -- --ignored --nocapture micro_ablation`
#[test]
#[ignore]
fn micro_ablation() {
    type Change = fn(&mut AiConfig);
    let variants: [(&str, Change); 4] = [
        ("no focus fire", |c| c.focus_fire = false),
        ("kiting on", |c| c.kite = true),
        ("no retreat", |c| c.retreat_hp = 0.0),
        ("no high ground", |c| c.height_weight = 0.0),
    ];
    for (name, change) in variants {
        let mut weak = AiConfig::default();
        change(&mut weak);
        let (mut wins, mut losses, mut ticks) = (0, 0, 0);
        for seed in 0..20 {
            let mut sim = Sim::new_deathmatch(seed);
            let mut ais = [
                Ai::new(Team::A, seed, AiConfig::default()),
                Ai::new(Team::B, seed, weak.clone()),
            ];
            while sim.tick() < LIMIT && sim.outcome() == Outcome::Ongoing {
                think_all(&mut sim, &mut ais);
                sim.step();
            }
            match sim.outcome() {
                Outcome::Won(Team::A) => wins += 1,
                Outcome::Won(Team::B) => losses += 1,
                _ => {}
            }
            ticks += sim.tick();
        }
        eprintln!(
            "default vs {name}: won {wins}, lost {losses}, other {}, mean {:.0} s",
            20 - wins - losses,
            ticks as f32 / 20.0 / hills_sim::TICK_HZ as f32
        );
    }
}
