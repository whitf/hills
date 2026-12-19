//! Pathfinding (M3a phase 4): units find their way around obstacles and
//! pick routes that are fast under the slope rule.

use hills_sim::path::{NavGrid, Pathfinder};
use hills_sim::{
    Command, Event, Feature, FeatureKind, Ground, Map, MapParams, Order, PlayerId, Shape, Sim,
    SimConfig, Terrain, Unit, UnitId, Vec2,
};

const A: PlayerId = PlayerId(0);
const B: PlayerId = PlayerId(1);

fn id(i: u32) -> UnitId {
    UnitId::new(i, 0)
}

fn wall(center: Vec2, half: Vec2) -> Feature {
    Feature {
        kind: FeatureKind::Ruin,
        shape: Shape::Box {
            center,
            half,
            angle: 0.0,
        },
    }
}

/// A 128 m map with terrain `h`, the given features, and units
/// `(owner, pos)`. Unit `i` gets id `(i, 0)`.
fn sim_on(h: impl Fn(Vec2) -> f32, features: Vec<Feature>, units: &[(PlayerId, Vec2)]) -> Sim {
    let config = SimConfig::default();
    let map = Map::from_parts(
        Terrain::from_fn(128, 1.0, h),
        features,
        &MapParams::default(),
    );
    let units = units
        .iter()
        .enumerate()
        .map(|(i, &(owner, pos))| Unit::new(id(i as u32), owner, pos, 0.0, &config.unit))
        .collect();
    Sim::from_map(0, config, map, units)
}

fn flat(_: Vec2) -> f32 {
    0.5
}

/// An enemy parked in a far corner so the match isn't over.
const FAR: (PlayerId, Vec2) = (B, Vec2::new(-60.0, -60.0));

/// Orders unit 0 to `target` and steps until it goes idle. Returns the
/// ticks taken and every position it passed through.
fn walk(sim: &mut Sim, target: Vec2) -> (u32, Vec<Vec2>) {
    sim.apply(
        A,
        &Command::Move {
            units: vec![id(0)],
            target,
        },
    );
    let mut trail = Vec::new();
    for tick in 1..3000 {
        sim.step();
        let u = sim.unit(id(0)).unwrap();
        trail.push(u.pos);
        if u.order == Order::Idle {
            return (tick, trail);
        }
    }
    panic!("never arrived; stuck at {}", trail.last().unwrap());
}

/// The path the sim's pathfinder plans for one unit on this map.
fn plan(sim: &Sim, from: Vec2, to: Vec2) -> Vec<Vec2> {
    let nav = NavGrid::build(sim.map(), sim.config());
    Pathfinder::default().find(sim.map(), &nav, sim.config(), from, to)
}

#[test]
fn walks_around_a_wall_through_its_gap() {
    // A wall across the map at x = 0 with a 6 m gap at z = 30..36.
    let features = vec![
        wall(Vec2::new(0.0, -17.0), Vec2::new(0.5, 47.0)),
        wall(Vec2::new(0.0, 50.0), Vec2::new(0.5, 14.0)),
    ];
    let mut sim = sim_on(flat, features, &[(A, Vec2::new(-20.0, 0.0)), FAR]);
    let goal = Vec2::new(20.0, 0.0);
    let (ticks, trail) = walk(&mut sim, goal);
    assert!(sim.unit(id(0)).unwrap().pos.distance(goal) < 0.5);
    // It went through the gap, not through the wall.
    let crossing = trail
        .windows(2)
        .find(|w| w[0].x < 0.0 && w[1].x >= 0.0)
        .unwrap()[1];
    assert!((30.0..36.0).contains(&crossing.y), "crossed at {crossing}");
    let r = sim.config().unit.radius;
    assert!(trail.iter().all(|&p| sim.map().penetration(p, r) < 0.02));
    // About 2 × hypot(20, 33) ≈ 77 m at 0.3 m per tick, plus slack.
    assert!(ticks < 300, "{ticks} ticks");
}

/// A steep, round hill at the origin: `height` m high, `width` m wide.
fn hill(height: f32, width: f32) -> impl Fn(Vec2) -> f32 {
    move |p: Vec2| 0.5 + height * (-(p.length_squared()) / (width * width)).exp()
}

#[test]
fn goes_around_a_steep_hill_but_over_a_gentle_one() {
    let (from, to) = (Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0));
    let peak = |path: &[Vec2], sim: &Sim| {
        let mut pts = vec![from];
        pts.extend_from_slice(path);
        pts.windows(2)
            .flat_map(|w| (0..=20).map(move |k| w[0].lerp(w[1], k as f32 / 20.0)))
            .map(|p| sim.terrain().height_at(p))
            .fold(0.0, f32::max)
    };

    // 12 m high over a few meters: climbing is at the minimum speed, so
    // the way round is faster.
    let steep = sim_on(hill(12.0, 10.0), Vec::new(), &[]);
    let path = plan(&steep, from, to);
    assert!(path.len() > 1, "went straight over: {path:?}");
    assert!(
        peak(&path, &steep) < 4.0,
        "climbed to {}",
        peak(&path, &steep)
    );

    // 1.5 m spread over 30 m: barely slower to cross, much shorter.
    let gentle = sim_on(hill(1.5, 30.0), Vec::new(), &[]);
    let path = plan(&gentle, from, to);
    assert_eq!(path, vec![to], "detoured round a gentle hill");
}

/// A river along `x = 0`, 6 m wide: deep, except a shallow ford at
/// `z = -4..4` and, if `gap`, a dry crossing at `z = 50..58`.
fn river(gap: bool) -> impl Fn(Vec2) -> f32 {
    move |p: Vec2| {
        if p.x.abs() > 3.0 || (gap && (50.0..=58.0).contains(&p.y)) {
            0.5
        } else if p.y.abs() <= 4.0 {
            -0.4
        } else {
            -2.0
        }
    }
}

#[test]
fn takes_the_ford_rather_than_the_long_way_round() {
    let sim = sim_on(river(true), Vec::new(), &[]);
    assert_eq!(sim.map().ground_at(Vec2::new(0.0, 0.0)), Ground::Shallow);
    assert_eq!(sim.map().ground_at(Vec2::new(0.0, 20.0)), Ground::Blocked);
    assert_eq!(sim.map().ground_at(Vec2::new(0.0, 54.0)), Ground::Open);
    let path = plan(&sim, Vec2::new(-20.0, 0.0), Vec2::new(20.0, 0.0));
    assert!(
        path.iter().all(|p| p.y.abs() < 10.0),
        "went the long way: {path:?}"
    );

    // From far up the bank, the dry crossing is nearer.
    let path = plan(&sim, Vec2::new(-20.0, 54.0), Vec2::new(20.0, 54.0));
    assert!(path.iter().all(|p| p.y > 40.0), "{path:?}");
}

#[test]
fn deep_water_with_no_crossing_stops_a_unit_at_the_bank() {
    let no_ford = |p: Vec2| if p.x.abs() > 3.0 { 0.5 } else { -2.0 };
    let mut sim = sim_on(no_ford, Vec::new(), &[(A, Vec2::new(-20.0, 0.0)), FAR]);
    walk(&mut sim, Vec2::new(20.0, 0.0));
    let p = sim.unit(id(0)).unwrap().pos;
    assert!((-6.0..-3.0).contains(&p.x), "{p}");
}

#[test]
fn a_goal_inside_a_building_moves_outside_it() {
    let house = Feature {
        kind: FeatureKind::House,
        shape: Shape::Box {
            center: Vec2::new(10.0, 0.0),
            half: Vec2::new(4.0, 3.0),
            angle: 0.0,
        },
    };
    let mut sim = sim_on(flat, vec![house], &[(A, Vec2::new(-10.0, 0.0)), FAR]);
    walk(&mut sim, Vec2::new(10.0, 0.0));
    let p = sim.unit(id(0)).unwrap().pos;
    let r = sim.config().unit.radius;
    assert_eq!(sim.map().penetration(p, r), 0.0);
    // At the nearest open spot: beside the long wall (3 m from the
    // center, plus the cell it touches, plus room for the unit).
    assert!(p.distance(Vec2::new(10.0, 0.0)) < 6.0, "{p}");
}

#[test]
fn an_attack_goes_around_a_building_for_a_clear_shot() {
    let house = Feature {
        kind: FeatureKind::House,
        shape: Shape::Box {
            center: Vec2::ZERO,
            half: Vec2::new(2.0, 6.0),
            angle: 0.0,
        },
    };
    let mut sim = sim_on(
        flat,
        vec![house],
        &[(A, Vec2::new(-8.0, 0.0)), (B, Vec2::new(8.0, 0.0))],
    );
    // Team B holds still and can't see A either.
    sim.apply(B, &Command::Hold { units: vec![id(1)] });
    sim.apply(
        A,
        &Command::Attack {
            units: vec![id(0)],
            target: id(1),
        },
    );
    let mut fired = None;
    for tick in 1..400 {
        sim.step();
        if sim
            .events()
            .iter()
            .any(|e| matches!(e, Event::Fired { unit, .. } if *unit == id(0)))
        {
            fired = Some(tick);
            break;
        }
    }
    let tick = fired.expect("never got a clear shot");
    let p = sim.unit(id(0)).unwrap().pos;
    assert!(p.y.abs() > 2.0, "fired from {p}");
    assert!(tick < 150, "took {tick} ticks");
}

#[test]
fn same_inputs_same_path() {
    let features = vec![wall(Vec2::new(0.0, -17.0), Vec2::new(0.5, 47.0))];
    let a = sim_on(flat, features.clone(), &[]);
    let b = sim_on(flat, features, &[]);
    let (from, to) = (Vec2::new(-20.0, 3.0), Vec2::new(25.0, -7.0));
    let pa = plan(&a, from, to);
    assert_eq!(pa, plan(&b, from, to));
    assert!(pa.len() > 1);
    // The same search on the mirrored map is the mirror.
    let sym = sim_on(flat, Vec::new(), &[]);
    let p = plan(&sym, from, to);
    let q = plan(&sym, -from, -to);
    assert_eq!(p.iter().map(|v| -*v).collect::<Vec<_>>(), q);
}

#[test]
fn group_orders_share_one_search() {
    // Twenty units cross the gap in the wall together.
    let features = vec![
        wall(Vec2::new(0.0, -17.0), Vec2::new(0.5, 47.0)),
        wall(Vec2::new(0.0, 50.0), Vec2::new(0.5, 14.0)),
    ];
    let mut units: Vec<(PlayerId, Vec2)> = (0..20)
        .map(|k| {
            (
                A,
                Vec2::new(-30.0 - (k / 5) as f32 * 2.5, (k % 5) as f32 * 2.5 - 5.0),
            )
        })
        .collect();
    units.push(FAR);
    let mut sim = sim_on(flat, features, &units);
    sim.apply(
        A,
        &Command::Move {
            units: (0..20).map(id).collect(),
            target: Vec2::new(30.0, 0.0),
        },
    );
    // The per-player path budget spreads the planning over two ticks.
    sim.step();
    sim.step();
    let stats = sim.path_stats();
    assert!(stats.searched <= 3, "{stats:?}");
    assert!(stats.joined >= 15, "{stats:?}");
    for _ in 0..800 {
        sim.step();
    }
    let arrived = sim
        .units()
        .iter()
        .filter(|u| u.owner == A && u.pos.x > 20.0)
        .count();
    assert_eq!(arrived, 20);
}

/// Planning cost: both armies ordered across the map in the same tick.
/// Timing, so not run by default: `cargo test --release -p hills-sim
/// --test pathing -- --ignored --nocapture`.
#[test]
#[ignore]
fn planning_cost() {
    use hills_sim::{Team, TerrainParams};
    let c = SimConfig::default();
    for seed in 1..=5u64 {
        let map = Map::generate(seed, &TerrainParams::default(), &MapParams::default());
        let nav = NavGrid::build(&map, &c);
        let mut pf = Pathfinder::default();
        let a = c.terrain.spawn_center(Team::A);
        // Warm up the buffers.
        pf.find(&map, &nav, &c, a, a + Vec2::new(0.0, 5.0));
        pf.begin_tick();
        let before = pf.stats();
        let t0 = std::time::Instant::now();
        for side in [1.0f32, -1.0] {
            for k in 0..20 {
                let off = Vec2::new(-((k / 5) as f32) * 2.5, (k % 5) as f32 * 2.5 - 5.0);
                let from = (a + off) * side;
                let to = (-a + Vec2::new(5.0, 0.0) + off * Vec2::new(-1.0, 1.0)) * side;
                pf.find(&map, &nav, &c, from, to);
            }
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let s = pf.stats();
        println!(
            "seed {seed}: 40 cross-map paths in {ms:.2} ms ({} searched, {} joined, {} straight)",
            s.searched - before.searched,
            s.joined - before.joined,
            s.straight - before.straight
        );
    }
}
