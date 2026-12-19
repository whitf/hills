//! A mirrored battle is an exact mirror (M3 decision 1).
//!
//! Both armies get the same orders, rotated 180°. Because the world origin
//! is the map center, the rotation is plain negation, and every rule is
//! written so that negating the inputs negates the result bit for bit. So
//! at every tick, team B's units are exactly team A's, rotated, and the
//! match can only end in a draw.

use glam::Vec2;
use hills_sim::{Command, Outcome, Sim, Team, Unit};

fn team(sim: &Sim, team: Team) -> Vec<&Unit> {
    sim.units()
        .iter()
        .filter(|u| u.owner == team.player())
        .collect()
}

fn order_both(sim: &mut Sim, target_a: Vec2) {
    for (t, target) in [(Team::A, target_a), (Team::B, -target_a)] {
        let units = team(sim, t).iter().map(|u| u.id).collect();
        sim.apply(t.player(), &Command::AttackMove { units, target });
    }
}

/// Checks the mirror and returns how many units each side has.
fn assert_mirrored(sim: &Sim, seed: u64) -> usize {
    let (a, b) = (team(sim, Team::A), team(sim, Team::B));
    assert_eq!(a.len(), b.len(), "seed {seed} tick {}", sim.tick());
    for (ua, ub) in a.iter().zip(&b) {
        assert_eq!(ua.pos, -ub.pos, "seed {seed} tick {}", sim.tick());
        assert_eq!(ua.hp, ub.hp, "seed {seed} tick {}", sim.tick());
        assert_eq!(
            ua.order.kind(),
            ub.order.kind(),
            "seed {seed} tick {}",
            sim.tick()
        );
    }
    a.len()
}

#[test]
fn mirrored_battles_stay_exact_mirrors() {
    let mut draws = 0;
    for seed in 0..40 {
        let mut sim = Sim::new_deathmatch(seed);
        // Off-center targets, so the armies meet at an angle and not on a
        // line through the center.
        order_both(&mut sim, Vec2::new(3.0, 4.0));
        for tick in 0..3000 {
            if tick == 400 {
                order_both(&mut sim, Vec2::new(-2.0, -5.0));
            }
            sim.step();
            assert_mirrored(&sim, seed);
            if sim.outcome() != Outcome::Ongoing {
                break;
            }
        }
        match sim.outcome() {
            Outcome::Draw => draws += 1,
            Outcome::Ongoing => {}
            Outcome::Won(t) => panic!("seed {seed}: {t:?} won a mirrored battle"),
        }
    }
    assert!(draws > 0, "no battle finished");
    eprintln!(
        "{draws}/40 mirrored battles ended in a draw; the rest were still mirrored at the limit"
    );
}

#[test]
fn spawns_are_exact_mirrors() {
    let sim = Sim::new_deathmatch(9);
    assert_eq!(assert_mirrored(&sim, 9), hills_sim::UNITS_PER_SIDE);
    assert!(sim.terrain().is_symmetric());
}
