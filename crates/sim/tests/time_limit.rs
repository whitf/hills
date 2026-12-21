//! The match clock: when time runs out, the side with more total HP wins.

use hills_sim::{Outcome, Sim, SimConfig, TICK_HZ, Team, Terrain, Unit, UnitId, Vec2};

/// Two units per side, far out of range of each other, with a time limit
/// in seconds. `hurt` takes HP off team B's first unit.
fn standoff(time_limit: f32, hurt_a: f32, hurt_b: f32) -> Sim {
    let mut config = SimConfig::default();
    config.limits.time_limit = time_limit;
    let mut units = Vec::new();
    for (team, x, hurt) in [(Team::A, -40.0, hurt_a), (Team::B, 40.0, hurt_b)] {
        for k in 0..2 {
            let id = UnitId::new(units.len() as u32, 0);
            let pos = Vec2::new(x, 3.0 * k as f32);
            let mut unit = Unit::new(id, team.player(), pos, 0.0, &config.unit);
            if k == 0 {
                unit.hp -= hurt;
            }
            units.push(unit);
        }
    }
    Sim::from_units(0, config, Terrain::from_fn(128, 1.0, |_| 0.0), units)
}

fn run(sim: &mut Sim, ticks: u32) {
    for _ in 0..ticks {
        sim.step();
    }
}

#[test]
fn the_side_with_more_hp_wins_when_time_is_up() {
    for (hurt_a, hurt_b, expected) in [
        (0.0, 5.0, Outcome::Won(Team::A)),
        (5.0, 0.0, Outcome::Won(Team::B)),
        (5.0, 5.0, Outcome::Draw),
    ] {
        let mut sim = standoff(2.0, hurt_a, hurt_b);
        assert_eq!(sim.ticks_left(), Some(2 * TICK_HZ));
        run(&mut sim, 2 * TICK_HZ - 1);
        assert_eq!(sim.outcome(), Outcome::Ongoing);
        assert_eq!(sim.ticks_left(), Some(1));
        sim.step();
        assert_eq!(sim.outcome(), expected, "hurt {hurt_a} / {hurt_b}");
        assert!(sim.timed_out());
        assert_eq!(sim.ticks_left(), Some(0));
        // Decided is decided.
        run(&mut sim, 10);
        assert_eq!(sim.outcome(), expected);
    }
}

#[test]
fn no_limit_means_no_clock() {
    let mut sim = standoff(0.0, 0.0, 5.0);
    assert_eq!(sim.ticks_left(), None);
    run(&mut sim, 20 * TICK_HZ);
    assert_eq!(sim.outcome(), Outcome::Ongoing);
    assert!(!sim.timed_out());
}

#[test]
fn a_wipe_out_is_not_a_time_out() {
    let mut sim = Sim::new_deathmatch(1);
    assert_eq!(sim.ticks_left(), Some(480 * TICK_HZ));
    assert!(!sim.timed_out());
    sim.step();
    assert_eq!(sim.ticks_left(), Some(480 * TICK_HZ - 1));
}

#[test]
fn a_restart_restarts_the_clock() {
    let mut config = SimConfig::default();
    config.limits.time_limit = 1.0;
    let mut sim = Sim::new(3, config);
    run(&mut sim, TICK_HZ);
    assert!(sim.timed_out());
    // Untouched armies: equal HP.
    assert_eq!(sim.outcome(), Outcome::Draw);
    sim.restart();
    assert_eq!(sim.outcome(), Outcome::Ongoing);
    assert!(!sim.timed_out());
    assert_eq!(sim.ticks_left(), Some(TICK_HZ));
    run(&mut sim, TICK_HZ - 1);
    assert_eq!(sim.outcome(), Outcome::Ongoing);
    sim.step();
    assert_eq!(sim.outcome(), Outcome::Draw);
}

#[test]
fn a_negative_time_limit_is_invalid() {
    let mut config = SimConfig::default();
    config.limits.time_limit = -1.0;
    assert!(config.validate().is_err());
}
