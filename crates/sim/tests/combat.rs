//! Orders, targeting, firing, projectiles, damage, death and the outcome.

use hills_sim::{
    Command, Event, Order, Outcome, PlayerId, ProjectileId, Sim, SimConfig, TICK_DT, Team, Terrain,
    Unit, UnitId, Vec2,
};

/// A point on the 128 m test map, given in corner coordinates (`0..128`) for
/// readability. The world origin is the map center.
fn at(x: f32, z: f32) -> Vec2 {
    Vec2::new(x, z) - Vec2::splat(64.0)
}

const A: PlayerId = PlayerId(0);
const B: PlayerId = PlayerId(1);

/// A sim on a 128 m map with terrain `h` and the given units
/// `(owner, x, z, hp)`. Unit `i` gets id `(i, 0)`.
fn sim_with(h: impl Fn(Vec2) -> f32, units: &[(PlayerId, f32, f32, f32)]) -> Sim {
    let config = SimConfig::default();
    let units = units
        .iter()
        .enumerate()
        .map(|(i, &(owner, x, z, hp))| {
            let mut u = Unit::new(UnitId::new(i as u32, 0), owner, at(x, z), 0.0, &config.unit);
            u.hp = hp;
            u
        })
        .collect();
    Sim::from_units(
        0,
        config,
        Terrain::from_fn(128, 1.0, |p| h(p + Vec2::splat(64.0))),
        units,
    )
}

fn flat(_: Vec2) -> f32 {
    0.0
}

fn id(i: u32) -> UnitId {
    UnitId::new(i, 0)
}

/// Steps once and returns the events.
fn step(sim: &mut Sim) -> Vec<Event> {
    sim.step();
    sim.events().to_vec()
}

/// The projectile unit `shooter` fired in `events`, if any.
fn fired_by(events: &[Event], shooter: UnitId) -> Option<ProjectileId> {
    events.iter().find_map(|e| match *e {
        Event::Fired { unit, projectile } if unit == shooter => Some(projectile),
        _ => None,
    })
}

/// Steps until projectile `p` lands. Returns the landing event and the
/// number of steps taken.
fn until_lands(sim: &mut Sim, p: ProjectileId) -> (Event, u32) {
    for n in 1..200 {
        for e in step(sim) {
            match e {
                Event::Hit { projectile, .. } | Event::Missed { projectile } if projectile == p => {
                    return (e, n);
                }
                _ => {}
            }
        }
    }
    panic!("projectile {p:?} never landed");
}

#[test]
fn idle_units_shoot_the_nearest_enemy_in_range_and_do_not_chase() {
    // Two enemies in range at 15 m and 10 m, one out of range.
    let mut sim = sim_with(
        flat,
        &[
            (A, 40.0, 64.0, 100.0),
            (B, 55.0, 64.0, 100.0),
            (B, 50.0, 64.0, 100.0),
        ],
    );
    let p = fired_by(&step(&mut sim), id(0)).expect("idle unit fired");
    let shot = sim.projectiles().iter().find(|q| q.id == p).unwrap();
    assert_eq!(shot.target, id(2), "aimed at the nearer enemy");

    // Out of range: an idle unit doesn't walk toward it.
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 100.0), (B, 70.0, 64.0, 100.0)]);
    for _ in 0..100 {
        assert!(step(&mut sim).is_empty());
    }
    assert_eq!(sim.unit(id(0)).unwrap().pos, at(40.0, 64.0));
}

#[test]
fn hold_never_walks_but_shoots() {
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 100.0), (B, 70.0, 64.0, 100.0)]);
    sim.apply(A, &Command::Hold { units: vec![id(0)] });
    // The enemy walks into range.
    sim.apply(
        B,
        &Command::Move {
            units: vec![id(1)],
            target: at(50.0, 64.0),
        },
    );
    let mut fired = false;
    for _ in 0..200 {
        fired |= fired_by(&step(&mut sim), id(0)).is_some();
    }
    assert!(fired);
    let u = sim.unit(id(0)).unwrap();
    assert_eq!(u.pos, at(40.0, 64.0));
    assert_eq!(u.order, Order::Hold);
}

#[test]
fn attack_chases_into_range_and_goes_idle_when_the_target_dies() {
    let mut sim = sim_with(flat, &[(A, 20.0, 64.0, 100.0), (B, 60.0, 64.0, 5.0)]);
    sim.apply(
        A,
        &Command::Attack {
            units: vec![id(0)],
            target: id(1),
        },
    );
    let range = sim.config().unit.attack_range;
    let mut first_shot = None;
    for _ in 0..400 {
        let events = step(&mut sim);
        if first_shot.is_none() && fired_by(&events, id(0)).is_some() {
            first_shot = Some(sim.unit(id(0)).unwrap().pos);
        }
        if sim.unit(id(1)).is_none() {
            break;
        }
    }
    let shot_from = first_shot.expect("attacker fired");
    let gap = shot_from.distance(at(60.0, 64.0));
    assert!(gap <= range && gap > range - 1.0, "fired from {gap} m");
    assert!(sim.unit(id(1)).is_none(), "target died");
    // The match is over now; check the order logic on a fresh pair instead.
    let mut sim = sim_with(
        flat,
        &[
            (A, 20.0, 64.0, 100.0),
            (B, 30.0, 64.0, 5.0),
            (B, 2.0, 2.0, 100.0),
        ],
    );
    sim.apply(
        A,
        &Command::Attack {
            units: vec![id(0)],
            target: id(1),
        },
    );
    while sim.unit(id(1)).is_some() {
        step(&mut sim);
        assert!(sim.tick() < 400);
    }
    step(&mut sim);
    assert_eq!(sim.unit(id(0)).unwrap().order, Order::Idle);
}

#[test]
fn attack_move_stops_to_fight_then_carries_on() {
    // A weak enemy holds the road; another one far away keeps the match on.
    let mut sim = sim_with(
        flat,
        &[
            (A, 20.0, 64.0, 100.0),
            (B, 50.0, 64.0, 5.0),
            (B, 120.0, 4.0, 100.0),
        ],
    );
    sim.apply(B, &Command::Hold { units: vec![id(1)] });
    sim.apply(
        A,
        &Command::AttackMove {
            units: vec![id(0)],
            target: at(100.0, 64.0),
        },
    );
    let mut prev = sim.unit(id(0)).unwrap().pos;
    let mut fired = false;
    for _ in 0..600 {
        let events = step(&mut sim);
        let pos = sim.unit(id(0)).unwrap().pos;
        if fired_by(&events, id(0)).is_some() {
            fired = true;
            assert_eq!(pos, prev, "a unit never fires in a tick it walked");
        }
        prev = pos;
        if sim.unit(id(0)).unwrap().order == Order::Idle {
            break;
        }
    }
    assert!(fired);
    assert!(sim.unit(id(1)).is_none());
    let u = sim.unit(id(0)).unwrap();
    assert_eq!(u.order, Order::Idle);
    assert!(
        u.pos.distance(at(100.0, 64.0)) < 0.2,
        "carried on to {:?}",
        u.pos
    );
}

#[test]
fn moving_units_ignore_enemies_and_cooldown_runs_while_moving() {
    let mut sim = sim_with(flat, &[(A, 20.0, 60.0, 100.0), (B, 40.0, 50.0, 100.0)]);
    sim.apply(B, &Command::Hold { units: vec![id(1)] });
    // Walk past the enemy, passing within 10 m of it.
    sim.apply(
        A,
        &Command::Move {
            units: vec![id(0)],
            target: at(100.0, 60.0),
        },
    );
    let mut shot_at = false;
    for _ in 0..60 {
        let events = step(&mut sim);
        assert!(fired_by(&events, id(0)).is_none(), "moving unit fired");
        shot_at |= fired_by(&events, id(1)).is_some();
    }
    assert!(shot_at, "the holding enemy shot at it");
    assert!(
        sim.unit(id(0)).unwrap().order != Order::Idle,
        "still walking"
    );

    // A fresh unit starts ready; give it a full cooldown by firing once.
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 100.0), (B, 55.0, 64.0, 100.0)]);
    assert!(fired_by(&step(&mut sim), id(0)).is_some());
    let cooldown = sim.config().unit.attack_cooldown;
    assert!((sim.unit(id(0)).unwrap().cooldown - cooldown).abs() < 1e-5);
    sim.apply(
        A,
        &Command::Move {
            units: vec![id(0)],
            target: at(10.0, 64.0),
        },
    );
    let ticks = (cooldown / TICK_DT).ceil() as u32;
    for _ in 0..ticks {
        step(&mut sim);
    }
    assert!(sim.unit(id(0)).unwrap().cooldown <= 0.0);
    assert!(
        sim.unit(id(0)).unwrap().pos.x < 40.0 - 5.0,
        "it was walking"
    );
}

#[test]
fn a_still_target_is_hit_after_the_flight_time() {
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 100.0), (B, 55.0, 64.0, 1000.0)]);
    let p = fired_by(&step(&mut sim), id(0)).unwrap();
    let (event, n) = until_lands(&mut sim, p);
    assert!(matches!(event, Event::Hit { target, .. } if target == id(1)));
    // 15 m at 30 m/s is 0.5 s; the shot already flew one step in the tick it
    // was fired.
    let flight = 15.0 / sim.config().unit.projectile_speed / TICK_DT;
    let expected = flight.ceil() as u32 - 1;
    assert!(n.abs_diff(expected) <= 1, "{n} vs {expected}");
}

#[test]
fn a_target_that_walks_away_sideways_is_missed() {
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 100.0), (B, 55.0, 64.0, 100.0)]);
    sim.apply(
        B,
        &Command::Move {
            units: vec![id(1)],
            target: at(55.0, 120.0),
        },
    );
    let p = fired_by(&step(&mut sim), id(0)).unwrap();
    let (event, _) = until_lands(&mut sim, p);
    assert_eq!(event, Event::Missed { projectile: p });
    assert_eq!(sim.unit(id(1)).unwrap().hp, 100.0);
}

#[test]
fn damage_has_the_elevation_bonus_from_launch() {
    // Downhill toward +x at 0.2: A stands 2 m above B.
    let slope = |p: Vec2| 20.0 - 0.2 * p.x;
    let mut sim = sim_with(slope, &[(A, 40.0, 64.0, 100.0), (B, 50.0, 64.0, 100.0)]);
    let events = step(&mut sim);
    let pa = fired_by(&events, id(0)).unwrap();
    let pb = fired_by(&events, id(1)).unwrap();
    let damage = |p| sim.projectiles().iter().find(|q| q.id == p).unwrap().damage;
    assert!((damage(pa) - 11.25).abs() < 1e-3, "{}", damage(pa));
    assert!((damage(pb) - 8.75).abs() < 1e-3, "{}", damage(pb));
    let (event, _) = until_lands(&mut sim, pa);
    assert!(matches!(event, Event::Hit { damage, .. } if (damage - 11.25).abs() < 1e-3));
    assert!((sim.unit(id(1)).unwrap().hp - 88.75).abs() < 1e-3);
}

#[test]
fn dead_units_are_removed_and_their_ids_rejected() {
    let mut sim = sim_with(
        flat,
        &[
            (A, 40.0, 64.0, 100.0),
            (B, 55.0, 64.0, 5.0),
            (B, 120.0, 4.0, 100.0),
        ],
    );
    let p = fired_by(&step(&mut sim), id(0)).unwrap();
    until_lands(&mut sim, p);
    assert!(sim.events().contains(&Event::Died { unit: id(1) }));
    assert!(sim.unit(id(1)).is_none());
    assert_eq!(sim.outcome(), Outcome::Ongoing);
    // Stale ids: attacking or commanding the dead unit does nothing.
    sim.apply(
        A,
        &Command::Attack {
            units: vec![id(0)],
            target: id(1),
        },
    );
    assert_eq!(sim.unit(id(0)).unwrap().order, Order::Idle);
    sim.apply(
        B,
        &Command::Move {
            units: vec![id(1)],
            target: Vec2::ZERO,
        },
    );
    // Can't attack your own units either.
    sim.apply(
        A,
        &Command::Attack {
            units: vec![id(0)],
            target: id(0),
        },
    );
    assert_eq!(sim.unit(id(0)).unwrap().order, Order::Idle);
}

#[test]
fn outcome_win_draw_and_freeze() {
    // The last enemy dies: A wins.
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 100.0), (B, 55.0, 64.0, 5.0)]);
    while sim.outcome() == Outcome::Ongoing {
        step(&mut sim);
        assert!(sim.tick() < 200);
    }
    assert_eq!(sim.outcome(), Outcome::Won(Team::A));

    // Both fire on the first tick and both die when the shots land.
    let mut sim = sim_with(flat, &[(A, 40.0, 64.0, 5.0), (B, 55.0, 64.0, 5.0)]);
    while sim.outcome() == Outcome::Ongoing {
        step(&mut sim);
        assert!(sim.tick() < 200);
    }
    assert_eq!(sim.outcome(), Outcome::Draw);

    // Once decided, nothing but the tick changes.
    let mut sim = sim_with(
        flat,
        &[
            (A, 40.0, 64.0, 100.0),
            (A, 10.0, 10.0, 100.0),
            (B, 55.0, 64.0, 5.0),
        ],
    );
    sim.apply(
        A,
        &Command::Move {
            units: vec![id(1)],
            target: at(100.0, 100.0),
        },
    );
    while sim.outcome() == Outcome::Ongoing {
        step(&mut sim);
    }
    let units = sim.units().to_vec();
    let tick = sim.tick();
    assert!(step(&mut sim).is_empty());
    assert_eq!(sim.units(), units.as_slice());
    assert_eq!(sim.tick(), tick + 1);
}

#[test]
fn set_config_validates_and_keeps_the_terrain() {
    let mut sim = Sim::new_deathmatch(3);
    let mut config = sim.config().clone();
    config.unit.base_damage = 20.0;
    config.terrain.max_height = 999.0;
    config.unit.max_hp = 50.0;
    sim.set_config(config).unwrap();
    assert_eq!(sim.config().unit.base_damage, 20.0);
    assert_eq!(sim.config().terrain, SimConfig::default().terrain);
    assert!(
        sim.units().iter().all(|u| u.hp == 50.0),
        "hp capped at the new max"
    );

    let mut bad = sim.config().clone();
    bad.unit.attack_range = -1.0;
    assert!(sim.set_config(bad).is_err());
    assert_eq!(sim.config().unit.attack_range, 18.0);
}

#[test]
fn restart_respawns_with_new_ids_and_keeps_the_tick() {
    let mut sim = Sim::new_deathmatch(3);
    for _ in 0..10 {
        sim.step();
    }
    let old: Vec<UnitId> = sim.units().iter().map(|u| u.id).collect();
    sim.restart();
    assert_eq!(sim.tick(), 10);
    assert_eq!(sim.units().len(), old.len());
    assert!(sim.units().iter().all(|u| !old.contains(&u.id)));
    assert!(old.iter().all(|&id| sim.unit(id).is_none()));
    assert_eq!(sim.outcome(), Outcome::Ongoing);
}
