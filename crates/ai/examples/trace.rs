//! Prints an AI-vs-AI match's progress: `cargo run -p hills-ai --example trace -- <seed> [m2]`.
use hills_ai::{Ai, AiConfig};
use hills_sim::{Command, Outcome, Sim, Team, Vec2};

fn main() {
    let mut args = std::env::args().skip(1);
    let seed: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let m2 = args.next().is_some_and(|a| a == "m2");
    let mut sim = Sim::new_deathmatch(seed);
    let mut a = Ai::new(Team::A, seed, AiConfig::default());
    let mut b = Ai::new(Team::B, seed, AiConfig::default());
    if m2 {
        let units = sim
            .units()
            .iter()
            .filter(|u| u.owner == Team::B.player())
            .map(|u| u.id)
            .collect();
        sim.apply(
            Team::B.player(),
            &Command::AttackMove {
                units,
                target: Vec2::ZERO,
            },
        );
    }
    while sim.tick() < 6000 && sim.outcome() == Outcome::Ongoing {
        if a.due(sim.tick()) {
            let ca = a.think(&sim);
            let cb = if m2 { Vec::new() } else { b.think(&sim) };
            for c in &ca {
                sim.apply(Team::A.player(), c);
            }
            for c in &cb {
                sim.apply(Team::B.player(), c);
            }
        }
        sim.step();
        if sim.tick().is_multiple_of(200) {
            let s = |t: Team| {
                let us: Vec<_> = sim
                    .units()
                    .iter()
                    .filter(|u| u.owner == t.player())
                    .collect();
                let n = us.len().max(1) as f32;
                let c = us.iter().map(|u| u.pos).sum::<Vec2>() / n;
                let hp: f32 = us.iter().map(|u| u.hp).sum();
                let mut kinds = std::collections::BTreeMap::new();
                for u in &us {
                    *kinds.entry(format!("{:?}", u.order.kind())).or_insert(0) += 1;
                }
                format!(
                    "n{} c({:.0},{:.0}) hp{:.0} {:?}",
                    us.len(),
                    c.x,
                    c.y,
                    hp,
                    kinds
                )
            };
            println!(
                "t{} A[{:?} rally {:.0?}] {} | B {}",
                sim.tick(),
                a.phase(),
                a.rally(),
                s(Team::A),
                s(Team::B)
            );
        }
    }
    println!("{:?} at {}", sim.outcome(), sim.tick());
}
