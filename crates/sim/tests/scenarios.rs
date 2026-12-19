//! Small battles that check the tuning numbers do what DESIGN.md wants:
//! holding high ground should win an otherwise even fight.

use hills_sim::{Command, Outcome, PlayerId, Sim, SimConfig, Team, Terrain, Unit, UnitId, Vec2};

/// A point on the 128 m test map, given in corner coordinates (`0..128`) for
/// readability. The world origin is the map center.
fn at(x: f32, z: f32) -> Vec2 {
    Vec2::new(x, z) - Vec2::splat(64.0)
}

const PER_SIDE: u32 = 5;

/// A plateau (in corner coordinates) 8 m high for `x <= 50`, a smooth ramp down to flat ground at
/// `x >= 62`.
fn plateau(p: Vec2) -> f32 {
    let t = ((p.x - 50.0) / 12.0).clamp(0.0, 1.0);
    8.0 * (1.0 - t * t * (3.0 - 2.0 * t))
}

/// Team A in a line at `x = 40`, team B in a line at `x = 70`, both
/// attack-moving to the other's starting line. Returns the outcome and the
/// surviving units per team.
fn battle(h: impl Fn(Vec2) -> f32) -> (Outcome, usize, usize) {
    let config = SimConfig::default();
    let mut units = Vec::new();
    for (team, x) in [(Team::A, 40.0), (Team::B, 70.0)] {
        for k in 0..PER_SIDE {
            let id = UnitId::new(units.len() as u32, 0);
            let pos = at(x, 58.0 + 3.0 * k as f32);
            units.push(Unit::new(id, team.player(), pos, 0.0, &config.unit));
        }
    }
    let mut sim = Sim::from_units(
        0,
        config,
        Terrain::from_fn(128, 1.0, |p| h(p + Vec2::splat(64.0))),
        units,
    );
    for (player, x) in [(PlayerId(0), 70.0), (PlayerId(1), 40.0)] {
        let ids = sim
            .units()
            .iter()
            .filter(|u| u.owner == player)
            .map(|u| u.id)
            .collect();
        sim.apply(
            player,
            &Command::AttackMove {
                units: ids,
                target: at(x, 64.0),
            },
        );
    }
    while sim.outcome() == Outcome::Ongoing {
        sim.step();
        assert!(sim.tick() < 20 * 120, "the battle never ended");
    }
    let alive = |p: PlayerId| sim.units().iter().filter(|u| u.owner == p).count();
    (sim.outcome(), alive(PlayerId(0)), alive(PlayerId(1)))
}

#[test]
fn high_ground_wins_an_even_fight() {
    let (outcome, a, b) = battle(plateau);
    eprintln!("plateau: {outcome:?}, survivors A {a} B {b}");
    assert_eq!(outcome, Outcome::Won(Team::A));
    assert!(a >= 2, "won, but with only {a} of {PER_SIDE} left");
    assert_eq!(b, 0);
}

#[test]
fn flat_ground_is_close_to_even() {
    let (outcome, a, b) = battle(|_| 0.0);
    eprintln!("flat: {outcome:?}, survivors A {a} B {b}");
    assert!(a.abs_diff(b) <= 2, "{outcome:?}: A {a} vs B {b}");
}
