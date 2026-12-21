//! The byte encoding: every message survives a round trip, garbage is
//! rejected without panicking, and a snapshot of a real fight fits in one
//! UDP packet.

use glam::{Vec2, Vec3};
use hills_proto::{
    ClientMsg, Command, EVENT_HISTORY_TICKS, EndReason, MatchState, PROTOCOL_VERSION,
    ProjectileSnapshot, Roster, SeatInfo, SeatStatus, ServerMsg, Snapshot, TimedEvent, UnitPath,
    UnitSnapshot,
};
use hills_sim::{Event, OrderKind, Outcome, PlayerId, ProjectileId, Sim, SimConfig, Team, UnitId};

/// The most a snapshot may take, leaving room in a 1200-byte UDP payload
/// for the transport's headers.
const MAX_SNAPSHOT_BYTES: usize = 1100;

fn ids() -> Vec<UnitId> {
    vec![
        UnitId::new(0, 0),
        UnitId::new(19, 3),
        UnitId::new(300, 70_000),
    ]
}

fn client_msgs() -> Vec<ClientMsg> {
    let target = Vec2::new(-12.5, 99.25);
    vec![
        ClientMsg::Hello {
            protocol_version: PROTOCOL_VERSION,
            name: "blue ünit".into(),
        },
        ClientMsg::Command(Command::Move {
            units: ids(),
            target,
        }),
        ClientMsg::Command(Command::Stop { units: ids() }),
        ClientMsg::Command(Command::Attack {
            units: ids(),
            target: UnitId::new(25, 1),
        }),
        ClientMsg::Command(Command::AttackMove {
            units: Vec::new(),
            target,
        }),
        ClientMsg::Command(Command::Hold { units: ids() }),
        ClientMsg::DebugSetConfig(Box::default()),
        ClientMsg::DebugRestart,
        ClientMsg::DebugShowPaths(true),
        ClientMsg::Ready(true),
        ClientMsg::Reroll,
        ClientMsg::Rematch(false),
    ]
}

/// A snapshot whose values are already what the wire can carry exactly.
fn exact_snapshot() -> Snapshot {
    Snapshot {
        tick: 1234,
        units: vec![
            UnitSnapshot {
                id: UnitId::new(3, 0),
                owner: PlayerId(0),
                pos: Vec2::new(-100.25, 64.5),
                facing: std::f32::consts::FRAC_PI_2,
                hp: 87.5,
                order: OrderKind::AttackMove,
            },
            UnitSnapshot {
                id: UnitId::new(27, 1),
                owner: PlayerId(1),
                pos: Vec2::new(127.75, -0.5),
                facing: 0.0,
                hp: 0.5,
                order: OrderKind::Hold,
            },
        ],
        projectiles: vec![ProjectileSnapshot {
            id: ProjectileId(900),
            owner: PlayerId(1),
            pos: Vec3::new(1.5, 12.25, -3.0),
            aim: Vec3::new(-20.0, 8.5, 4.75),
        }],
        events: vec![
            TimedEvent {
                tick: 1231,
                event: Event::Fired {
                    unit: UnitId::new(3, 0),
                    projectile: ProjectileId(900),
                },
            },
            TimedEvent {
                tick: 1233,
                event: Event::Hit {
                    projectile: ProjectileId(880),
                    target: UnitId::new(27, 1),
                    damage: 12.5,
                },
            },
            TimedEvent {
                tick: 1234,
                event: Event::Missed {
                    projectile: ProjectileId(881),
                },
            },
            TimedEvent {
                tick: 1234,
                event: Event::Died {
                    unit: UnitId::new(5, 0),
                },
            },
        ],
        outcome: Outcome::Won(Team::B),
        ticks_left: Some(9599),
    }
}

fn server_msgs() -> Vec<ServerMsg> {
    vec![
        ServerMsg::Welcome {
            player: PlayerId(1),
            team: Team::B,
            map_seed: u64::MAX - 5,
            map_hash: 0xDEAD_BEEF_0123_4567,
            config: Box::<SimConfig>::default(),
        },
        ServerMsg::Snapshot(Snapshot::empty(0)),
        ServerMsg::Snapshot(exact_snapshot()),
        ServerMsg::Refused {
            reason: "the match is full".into(),
        },
        ServerMsg::Match(MatchState::Waiting),
        ServerMsg::Match(MatchState::Lobby),
        ServerMsg::Roster(Roster::default()),
        ServerMsg::Roster(Roster {
            seats: [
                SeatInfo {
                    status: SeatStatus::Away { ticks_left: 600 },
                    name: "blue ünit".into(),
                    ready: true,
                    rematch: false,
                },
                SeatInfo {
                    status: SeatStatus::Ai,
                    name: String::new(),
                    ready: false,
                    rematch: true,
                },
            ],
        }),
        ServerMsg::Match(MatchState::Starting { ticks: 60 }),
        ServerMsg::Match(MatchState::Playing),
        ServerMsg::Match(MatchState::Over {
            outcome: Outcome::Won(Team::A),
            reason: EndReason::TimeUp,
        }),
        ServerMsg::DebugPaths {
            tick: 77,
            paths: vec![UnitPath {
                unit: UnitId::new(4, 0),
                waypoints: vec![Vec2::new(1.0, 2.0), Vec2::new(-3.5, 4.25)],
            }],
        },
    ]
}

/// `ClientMsg::Hello` must stay readable by every later server, so it can
/// refuse an old client with a reason. These bytes must never change.
#[test]
fn hello_keeps_its_layout() {
    let hello = ClientMsg::Hello {
        protocol_version: 7,
        name: "ab".into(),
    };
    assert_eq!(hello.encode(), [0, 7, 2, b'a', b'b']);
}

#[test]
fn every_message_survives_a_round_trip() {
    for msg in client_msgs() {
        let bytes = msg.encode();
        assert_eq!(ClientMsg::decode(&bytes).unwrap(), msg);
    }
    for msg in server_msgs() {
        let bytes = msg.encode();
        assert_eq!(ServerMsg::decode(&bytes).unwrap(), msg);
    }
}

#[test]
fn garbage_is_rejected_without_panicking() {
    // A cheap deterministic byte stream.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    };
    let mut rejected = 0;
    for len in 0..400 {
        let bytes: Vec<u8> = (0..len % 64).map(|_| next()).collect();
        rejected += usize::from(ClientMsg::decode(&bytes).is_err());
        rejected += usize::from(ServerMsg::decode(&bytes).is_err());
    }
    assert!(
        rejected > 600,
        "only {rejected} of 800 random inputs rejected"
    );

    // Every truncation of, and every single-byte change to, real messages:
    // an error or some other message, never a panic.
    let samples: Vec<Vec<u8>> = client_msgs()
        .iter()
        .map(ClientMsg::encode)
        .chain(server_msgs().iter().map(ServerMsg::encode))
        .collect();
    for bytes in &samples {
        for cut in 0..bytes.len() {
            assert!(ClientMsg::decode(&bytes[..cut]).is_err() || cut > 0);
            let _ = ServerMsg::decode(&bytes[..cut]);
        }
        let mut extra = bytes.clone();
        extra.push(0);
        // Trailing bytes are an error for whichever type this was.
        assert!(ClientMsg::decode(&extra).is_err() || ServerMsg::decode(&extra).is_err());
        for i in 0..bytes.len().min(200) {
            let mut flipped = bytes.clone();
            flipped[i] ^= 0xFF;
            let _ = ClientMsg::decode(&flipped);
            let _ = ServerMsg::decode(&flipped);
        }
    }
}

/// Plays a 20v20 fight (both armies attack-move to the middle), building
/// snapshots the way the server does, and hands each one to `f`.
fn fight(seed: u64, mut f: impl FnMut(&Sim, &Snapshot)) {
    let mut sim = Sim::new_deathmatch(seed);
    for player in [PlayerId(0), PlayerId(1)] {
        let units = sim
            .units()
            .iter()
            .filter(|u| u.owner == player)
            .map(|u| u.id)
            .collect();
        sim.apply(
            player,
            &Command::AttackMove {
                units,
                target: Vec2::ZERO,
            },
        );
    }
    let mut recent: Vec<TimedEvent> = Vec::new();
    while sim.outcome() == Outcome::Ongoing && sim.tick() < 6000 {
        sim.step();
        let mut snapshot = Snapshot::from_sim(&sim);
        let oldest = snapshot.tick.saturating_sub(EVENT_HISTORY_TICKS - 1);
        recent.retain(|e| e.tick >= oldest);
        recent.extend_from_slice(&snapshot.events);
        snapshot.events.clone_from(&recent);
        f(&sim, &snapshot);
    }
    assert_ne!(sim.outcome(), Outcome::Ongoing, "seed {seed} never ended");
}

#[test]
fn a_fight_snapshot_fits_one_packet() {
    let (mut largest, mut total, mut count) = (0, 0, 0);
    for seed in 0..5 {
        fight(seed, |_, snapshot| {
            let len = ServerMsg::Snapshot(snapshot.clone()).encode().len();
            largest = largest.max(len);
            total += len;
            count += 1;
        });
    }
    let mean = total / count;
    println!(
        "snapshots: largest {largest} B, mean {mean} B, {:.1} kB/s at 20 Hz",
        mean as f64 * 20.0 / 1000.0
    );
    assert!(
        largest <= MAX_SNAPSHOT_BYTES,
        "largest snapshot is {largest} bytes"
    );
}

#[test]
fn wire_snapshots_stay_close_and_are_stable() {
    let step = std::f32::consts::TAU / 256.0;
    fight(3, |_, snapshot| {
        let bytes = ServerMsg::Snapshot(snapshot.clone()).encode();
        let ServerMsg::Snapshot(back) = ServerMsg::decode(&bytes).unwrap() else {
            panic!("not a snapshot");
        };
        assert_eq!(back.tick, snapshot.tick);
        assert_eq!(back.outcome, snapshot.outcome);
        assert_eq!(back.units.len(), snapshot.units.len());
        for (b, u) in back.units.iter().zip(&snapshot.units) {
            assert_eq!((b.id, b.owner, b.order), (u.id, u.owner, u.order));
            assert!(b.pos.distance(u.pos) < 0.008, "{} vs {}", b.pos, u.pos);
            let turn = hills_sim::unit::wrap_angle(b.facing - u.facing).abs();
            assert!(turn <= step / 2.0 + 1e-4);
            assert!((b.hp - u.hp).abs() <= 0.1 && b.hp > 0.0);
        }
        assert_eq!(back.projectiles.len(), snapshot.projectiles.len());
        for (b, p) in back.projectiles.iter().zip(&snapshot.projectiles) {
            assert_eq!((b.id, b.owner), (p.id, p.owner));
            assert!(b.pos.distance(p.pos) < 0.01 && b.aim.distance(p.aim) < 0.01);
        }
        assert_eq!(back.events.len(), snapshot.events.len());
        for (b, e) in back.events.iter().zip(&snapshot.events) {
            assert_eq!(b.tick, e.tick);
            match (b.event, e.event) {
                (
                    Event::Hit {
                        projectile: bp,
                        target: bt,
                        damage: bd,
                    },
                    Event::Hit {
                        projectile,
                        target,
                        damage,
                    },
                ) => {
                    assert_eq!((bp, bt), (projectile, target));
                    assert!((bd - damage).abs() <= 0.1);
                }
                (b, e) => assert_eq!(b, e),
            }
        }
        // Rounded once, it stays put: the same bytes again.
        assert_eq!(ServerMsg::Snapshot(back).encode(), bytes);
    });
}
