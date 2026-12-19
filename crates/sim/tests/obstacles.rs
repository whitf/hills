//! Obstacles, shallow water and line of fire (M3a phase 3).

use hills_sim::{
    Command, Event, Feature, FeatureKind, Ground, Map, MapParams, Order, PlayerId, Shape, Sim,
    SimConfig, TICK_DT, Terrain, Unit, UnitId, Vec2,
};

const A: PlayerId = PlayerId(0);
const B: PlayerId = PlayerId(1);

fn house(center: Vec2, half: Vec2) -> Feature {
    Feature {
        kind: FeatureKind::House,
        shape: Shape::Box {
            center,
            half,
            angle: 0.0,
        },
    }
}

/// A wall across the whole 128 m map at `x = 10`, so nothing can get round.
fn full_wall() -> Feature {
    Feature {
        kind: FeatureKind::Ruin,
        shape: Shape::Box {
            center: Vec2::new(10.0, 0.0),
            half: Vec2::new(0.35, 64.0),
            angle: 0.0,
        },
    }
}

/// A sim on a flat 128 m map with the given features and units
/// `(owner, pos)`. Unit `i` gets id `(i, 0)`.
fn sim_on(features: Vec<Feature>, params: &MapParams, units: &[(PlayerId, Vec2)]) -> Sim {
    let config = SimConfig::default();
    let map = Map::from_parts(Terrain::flat(128, 1.0, 1.0), features, params);
    let units = units
        .iter()
        .enumerate()
        .map(|(i, &(owner, pos))| {
            Unit::new(UnitId::new(i as u32, 0), owner, pos, 0.0, &config.unit)
        })
        .collect();
    Sim::from_map(0, config, map, units)
}

fn id(i: u32) -> UnitId {
    UnitId::new(i, 0)
}

/// An enemy parked in a far corner so the match isn't over.
fn far_enemy() -> (PlayerId, Vec2) {
    (B, Vec2::new(-60.0, -60.0))
}

#[test]
fn a_unit_walking_into_a_wall_stops_at_it() {
    let mut sim = sim_on(
        vec![full_wall()],
        &MapParams::default(),
        &[(A, Vec2::ZERO), far_enemy()],
    );
    sim.apply(
        A,
        &Command::Move {
            units: vec![id(0)],
            target: Vec2::new(20.0, 0.0),
        },
    );
    for _ in 0..200 {
        sim.step();
    }
    let u = sim.unit(id(0)).unwrap();
    let r = sim.config().unit.radius;
    // The wall (9.65..10.35) blocks cells 9 and 10 (x = 9..11). The goal is
    // unreachable, so the unit walks to the reachable cell nearest it (the
    // last one a unit fits in, centered at 7.5) and stops there.
    assert!(u.pos.x > 7.0 && u.pos.x <= 9.0 - r, "{}", u.pos);
    assert_eq!(u.order, Order::Idle);
    assert_eq!(sim.map().penetration(u.pos, r), 0.0);
}

#[test]
fn a_crowd_pressed_against_a_wall_stays_out_of_it() {
    let mut units: Vec<(PlayerId, Vec2)> = (0..12)
        .map(|k| {
            (
                A,
                Vec2::new(-4.0 + (k % 4) as f32 * 1.3, (k / 4) as f32 * 1.3 - 1.3),
            )
        })
        .collect();
    units.push(far_enemy());
    let mut sim = sim_on(vec![full_wall()], &MapParams::default(), &units);
    sim.apply(
        A,
        &Command::Move {
            units: (0..12).map(id).collect(),
            target: Vec2::new(30.0, 0.0),
        },
    );
    let r = sim.config().unit.radius;
    for _ in 0..300 {
        sim.step();
        for u in sim.units() {
            assert!(
                sim.map().penetration(u.pos, r) < 0.02,
                "{:?} at {} is {} m into the wall",
                u.id,
                u.pos,
                sim.map().penetration(u.pos, r)
            );
        }
    }
}

#[test]
fn shallow_water_halves_the_speed() {
    // Flat ground at 1 m, under a water surface at 1.5 m: all shallow.
    let wet = MapParams {
        water_level: 1.5,
        ..MapParams::default()
    };
    let time = |params: &MapParams| {
        let mut sim = sim_on(Vec::new(), params, &[(A, Vec2::ZERO), far_enemy()]);
        sim.apply(
            A,
            &Command::Move {
                units: vec![id(0)],
                target: Vec2::new(20.0, 0.0),
            },
        );
        let mut ticks: u32 = 0;
        while sim.unit(id(0)).unwrap().order != Order::Idle {
            sim.step();
            ticks += 1;
            assert!(ticks < 1000);
        }
        ticks
    };
    let sim = sim_on(Vec::new(), &wet, &[]);
    assert_eq!(sim.map().ground_at(Vec2::ZERO), Ground::Shallow);
    let dry = time(&MapParams::default());
    let slow = time(&wet);
    let speed = SimConfig::default().unit.move_speed * TICK_DT;
    assert!(dry.abs_diff((20.0 / speed).ceil() as u32) <= 1, "{dry}");
    assert!(slow.abs_diff(2 * dry) <= 2, "{slow} vs {dry}");
}

#[test]
fn deep_water_blocks() {
    let deep = MapParams {
        water_level: 3.0,
        ..MapParams::default()
    };
    let sim = sim_on(Vec::new(), &deep, &[]);
    assert_eq!(sim.map().ground_at(Vec2::ZERO), Ground::Blocked);
}

#[test]
fn units_do_not_shoot_through_buildings() {
    let wall = house(Vec2::ZERO, Vec2::new(2.0, 4.0));
    let mut sim = sim_on(
        vec![wall],
        &MapParams::default(),
        &[(A, Vec2::new(-8.0, 0.0)), (B, Vec2::new(8.0, 0.0))],
    );
    for _ in 0..100 {
        sim.step();
        assert!(
            !sim.events()
                .iter()
                .any(|e| matches!(e, Event::Fired { .. })),
            "fired through a house at tick {}",
            sim.tick()
        );
    }
    // Hold doesn't help either.
    sim.apply(A, &Command::Hold { units: vec![id(0)] });
    for _ in 0..40 {
        sim.step();
        assert!(
            !sim.events()
                .iter()
                .any(|e| matches!(e, Event::Fired { .. }))
        );
    }
}

#[test]
fn trees_and_ruins_do_not_block_shots() {
    let tree = Feature {
        kind: FeatureKind::Tree,
        shape: Shape::Circle {
            center: Vec2::new(-2.0, 0.0),
            radius: 1.2,
        },
    };
    let ruin = Feature {
        kind: FeatureKind::Ruin,
        shape: Shape::Box {
            center: Vec2::new(2.0, 0.0),
            half: Vec2::new(0.35, 3.0),
            angle: 0.0,
        },
    };
    let mut sim = sim_on(
        vec![tree, ruin],
        &MapParams::default(),
        &[(A, Vec2::new(-8.0, 0.0)), (B, Vec2::new(8.0, 0.0))],
    );
    sim.step();
    let fired = sim
        .events()
        .iter()
        .filter(|e| matches!(e, Event::Fired { .. }))
        .count();
    assert_eq!(fired, 2);
}

#[test]
fn an_attack_order_does_not_fire_without_a_clear_line() {
    let wall = house(Vec2::ZERO, Vec2::new(2.0, 4.0));
    let mut sim = sim_on(
        vec![wall],
        &MapParams::default(),
        &[(A, Vec2::new(-8.0, 0.0)), (B, Vec2::new(8.0, 0.0))],
    );
    sim.apply(
        A,
        &Command::Attack {
            units: vec![id(0)],
            target: id(1),
        },
    );
    let start = sim.unit(id(0)).unwrap().pos;
    sim.step();
    assert!(
        !sim.events()
            .iter()
            .any(|e| matches!(e, Event::Fired { .. }))
    );
    // It tries to get closer instead of standing and firing.
    assert_ne!(sim.unit(id(0)).unwrap().pos, start);
}
