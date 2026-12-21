//! Drives the server through `LocalTransport` without sleeping.

use std::time::{Duration, Instant};

use hills_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg, Snapshot};
use hills_server::{LocalTransport, Server, ServerConfig, spawn_embedded};
use hills_sim::{Command, Event, Map, PlayerId, Team, Vec2};

fn hello(conn: &hills_server::LocalConnection) {
    conn.send(ClientMsg::Hello {
        protocol_version: PROTOCOL_VERSION,
        name: "test".into(),
    })
    .unwrap();
}

fn drain(conn: &hills_server::LocalConnection) -> Vec<ServerMsg> {
    std::iter::from_fn(|| conn.try_recv()).collect()
}

fn last_snapshot(msgs: &[ServerMsg]) -> &Snapshot {
    msgs.iter()
        .rev()
        .find_map(|m| match m {
            ServerMsg::Snapshot(s) => Some(s),
            _ => None,
        })
        .expect("no snapshot")
}

#[test]
fn hello_move_and_arrive() {
    let (transport, conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
    let config = ServerConfig {
        seed: 11,
        ..ServerConfig::default()
    };
    let mut server = Server::new(config, transport);
    let me = &conns[0];

    // No snapshots before the handshake.
    server.tick();
    assert!(drain(me).is_empty());

    hello(me);
    server.tick();
    let msgs = drain(me);
    let ServerMsg::Welcome {
        player,
        team,
        map_seed,
        map_hash,
        config,
    } = &msgs[0]
    else {
        panic!("expected Welcome first, got {:?}", msgs[0]);
    };
    assert_eq!((*player, *team), (PlayerId(0), Team::A));
    let regenerated = Map::generate(*map_seed, &config.terrain, &config.map);
    assert_eq!(regenerated.content_hash(), *map_hash);
    let snap = last_snapshot(&msgs);
    assert_eq!(snap.tick, 2);
    // The other seat never said hello, so it gets nothing.
    assert!(drain(&conns[1]).is_empty());

    let mine: Vec<_> = snap
        .units
        .iter()
        .filter(|u| u.owner == PlayerId(0))
        .map(|u| u.id)
        .collect();
    let theirs: Vec<_> = snap
        .units
        .iter()
        .filter(|u| u.owner == PlayerId(1))
        .map(|u| (u.id, u.pos))
        .collect();
    // Inside the feature-free area around team A's spawn, so nothing on the
    // map is in the way.
    let target = Vec2::new(-66.0, -12.0);
    me.send(ClientMsg::Command(Command::Move {
        units: mine.clone(),
        target,
    }))
    .unwrap();
    // Trying to move the enemy does nothing.
    me.send(ClientMsg::Command(Command::Move {
        units: theirs.iter().map(|&(id, _)| id).collect(),
        target,
    }))
    .unwrap();

    // ~30 m at 6 m/s is ~5 s, i.e. ~100 ticks; leave room for slopes.
    for _ in 0..500 {
        server.tick();
    }
    let msgs = drain(me);
    assert_eq!(msgs.len(), 500);
    let snap = last_snapshot(&msgs);
    assert_eq!(snap.tick, 502);
    let mine: Vec<Vec2> = snap
        .units
        .iter()
        .filter(|u| u.owner == PlayerId(0))
        .map(|u| u.pos)
        .collect();
    let centroid = mine.iter().sum::<Vec2>() / mine.len() as f32;
    assert!(centroid.distance(target) < 1.0, "centroid {centroid}");
    for (id, pos) in theirs {
        let now = snap.units.iter().find(|u| u.id == id).unwrap();
        assert!(now.pos.distance(pos) < 1e-3, "enemy unit moved");
    }
}

#[test]
fn wrong_protocol_version_is_refused_with_a_reason() {
    let (transport, conns) = LocalTransport::new(&[PlayerId(0)]);
    let mut server = Server::new(ServerConfig::default(), transport);
    conns[0]
        .send(ClientMsg::Hello {
            protocol_version: PROTOCOL_VERSION + 1,
            name: "old".into(),
        })
        .unwrap();
    server.tick();
    let msgs = drain(&conns[0]);
    let [ServerMsg::Refused { reason }] = &msgs[..] else {
        panic!("expected one refusal, got {msgs:?}");
    };
    assert!(reason.contains("newer than the server"), "{reason}");
    // And no snapshots follow.
    server.tick();
    assert!(drain(&conns[0]).is_empty());
}

#[test]
fn embedded_server_ticks_and_shuts_down() {
    let mut embedded = spawn_embedded(ServerConfig::default()).unwrap();
    let conns = std::mem::take(&mut embedded.connections);
    assert_eq!(conns.len(), 2);
    hello(&conns[0]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut snapshots = 0;
    while snapshots < 3 {
        assert!(
            Instant::now() < deadline,
            "no snapshots from embedded server"
        );
        match conns[0].try_recv() {
            Some(ServerMsg::Snapshot(_)) => snapshots += 1,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    embedded.shutdown();
    // The server thread is gone, so the connection reports it once drained.
    while let Ok(Some(_)) = conns[0].try_recv_checked() {}
    assert!(conns[0].try_recv_checked().is_err());
}

#[test]
fn a_fight_shows_up_in_snapshots() {
    let (transport, conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
    let mut server = Server::new(ServerConfig::default(), transport);
    for conn in &conns {
        hello(conn);
    }
    server.tick();
    let center = server.sim().terrain().center();
    for conn in &conns {
        let player = conn.player();
        let units = server
            .sim()
            .units()
            .iter()
            .filter(|u| u.owner == player)
            .map(|u| u.id)
            .collect();
        conn.send(ClientMsg::Command(Command::AttackMove {
            units,
            target: center,
        }))
        .unwrap();
    }
    let (mut saw_projectile, mut saw_damage, mut saw_hit) = (false, false, false);
    for _ in 0..2000 {
        server.tick();
        for msg in drain(&conns[0]) {
            let ServerMsg::Snapshot(s) = msg else {
                continue;
            };
            saw_projectile |= !s.projectiles.is_empty();
            saw_damage |= s.units.iter().any(|u| u.hp < 100.0);
            saw_hit |= s
                .events
                .iter()
                .any(|e| matches!(e.event, Event::Hit { .. }));
        }
        drain(&conns[1]);
        if saw_projectile && saw_damage && saw_hit {
            return;
        }
    }
    panic!("projectile {saw_projectile}, damage {saw_damage}, hit {saw_hit}");
}

#[test]
fn debug_messages_need_allow_debug() {
    for allow_debug in [false, true] {
        let (transport, conns) = LocalTransport::new(&[PlayerId(0)]);
        let config = ServerConfig {
            allow_debug,
            ..ServerConfig::default()
        };
        let mut server = Server::new(config, transport);
        hello(&conns[0]);
        server.tick();

        let mut tuning = server.sim().config().clone();
        tuning.unit.base_damage = 42.0;
        conns[0]
            .send(ClientMsg::DebugSetConfig(Box::new(tuning)))
            .unwrap();
        let before: Vec<_> = server.sim().units().iter().map(|u| u.id).collect();
        conns[0].send(ClientMsg::DebugRestart).unwrap();
        server.tick();

        let damage = server.sim().config().unit.base_damage;
        let restarted = server.sim().units().iter().all(|u| !before.contains(&u.id));
        assert_eq!(server.sim().tick(), 2);
        if allow_debug {
            assert_eq!(damage, 42.0);
            assert!(restarted);
        } else {
            assert_eq!(damage, 10.0);
            assert!(!restarted);
        }
    }
}

#[test]
fn invalid_tuning_is_rejected() {
    let (transport, conns) = LocalTransport::new(&[PlayerId(0)]);
    let config = ServerConfig {
        allow_debug: true,
        ..ServerConfig::default()
    };
    let mut server = Server::new(config, transport);
    hello(&conns[0]);
    let mut tuning = server.sim().config().clone();
    tuning.unit.move_speed = -1.0;
    conns[0]
        .send(ClientMsg::DebugSetConfig(Box::new(tuning)))
        .unwrap();
    server.tick();
    assert_eq!(server.sim().config().unit.move_speed, 6.0);
}

#[test]
fn ai_seat_plays_and_cannot_be_joined() {
    use hills_server::{AiConfig, Seat};
    use hills_sim::Outcome;

    let (transport, conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
    let config = ServerConfig {
        seed: 4,
        seats: [Seat::Human, Seat::Ai(AiConfig::default())],
        ..ServerConfig::default()
    };
    let mut server = Server::new(config, transport);

    // The AI's seat refuses a client: no Welcome, no snapshots.
    hello(&conns[1]);
    hello(&conns[0]);
    server.tick();
    assert!(drain(&conns[1]).is_empty());
    assert!(matches!(drain(&conns[0])[0], ServerMsg::Welcome { .. }));

    // The human does nothing; the AI walks out and wins.
    let start: Vec<Vec2> = team_positions(&server, Team::B);
    for _ in 0..6000 {
        server.tick();
        if server.sim().outcome() != Outcome::Ongoing {
            break;
        }
    }
    assert_ne!(team_positions(&server, Team::B), start);
    assert_eq!(server.sim().outcome(), Outcome::Won(Team::B));
}

#[test]
fn restart_resets_the_ai() {
    use hills_server::{AiConfig, Seat};

    let (transport, conns) = LocalTransport::new(&[PlayerId(0)]);
    let config = ServerConfig {
        seed: 4,
        allow_debug: true,
        seats: [Seat::Human, Seat::Ai(AiConfig::default())],
        ..ServerConfig::default()
    };
    let mut server = Server::new(config, transport);
    hello(&conns[0]);
    for _ in 0..100 {
        server.tick();
    }
    let first_run = team_positions(&server, Team::B);
    conns[0].send(ClientMsg::DebugRestart).unwrap();
    server.tick();
    for _ in 0..99 {
        server.tick();
    }
    // A fresh AI replays the same opening from the restart.
    assert_eq!(team_positions(&server, Team::B), first_run);
}

fn team_positions<T: hills_server::Transport>(server: &Server<T>, team: Team) -> Vec<Vec2> {
    server
        .sim()
        .units()
        .iter()
        .filter(|u| u.owner == team.player())
        .map(|u| u.pos)
        .collect()
}

#[test]
fn paths_are_sent_only_when_asked_for_and_allowed() {
    for allow_debug in [true, false] {
        let (transport, conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
        let config = ServerConfig {
            seed: 6,
            allow_debug,
            ..ServerConfig::default()
        };
        let mut server = Server::new(config, transport);
        hello(&conns[0]);
        hello(&conns[1]);
        server.tick();
        let mine: Vec<_> = server
            .sim()
            .units()
            .iter()
            .filter(|u| u.owner == PlayerId(0))
            .map(|u| u.id)
            .collect();
        // Both sides walk, but only player 0 asks for paths.
        for (conn, target) in [
            (&conns[0], Vec2::new(40.0, 30.0)),
            (&conns[1], Vec2::new(-40.0, -30.0)),
        ] {
            let units = server
                .sim()
                .units()
                .iter()
                .filter(|u| u.owner == conn.player())
                .map(|u| u.id)
                .collect();
            conn.send(ClientMsg::Command(Command::Move { units, target }))
                .unwrap();
        }
        conns[0].send(ClientMsg::DebugShowPaths(true)).unwrap();
        for _ in 0..5 {
            server.tick();
        }
        let paths = |conn: &hills_server::LocalConnection| -> Vec<Vec<hills_proto::UnitPath>> {
            drain(conn)
                .into_iter()
                .filter_map(|m| match m {
                    ServerMsg::DebugPaths { paths, .. } => Some(paths),
                    _ => None,
                })
                .collect()
        };
        let got = paths(&conns[0]);
        assert!(paths(&conns[1]).is_empty(), "player 1 didn't ask");
        if !allow_debug {
            assert!(got.is_empty(), "debug is off");
            continue;
        }
        let last = got.last().expect("no paths sent");
        assert_eq!(last.len(), mine.len());
        for p in last {
            assert!(mine.contains(&p.unit), "someone else's path");
            // Group moves keep offsets, so each goal is near the target.
            let goal = *p.waypoints.last().unwrap();
            assert!(goal.distance(Vec2::new(40.0, 30.0)) < 15.0, "{goal}");
        }
        // Turning it off stops the messages.
        conns[0].send(ClientMsg::DebugShowPaths(false)).unwrap();
        server.tick();
        drain(&conns[0]);
        server.tick();
        assert!(paths(&conns[0]).is_empty());
    }
}

#[test]
fn a_rematch_against_the_ai_is_a_new_match_on_the_same_side() {
    use hills_proto::{EndReason, MatchState};
    use hills_server::{AiConfig, Seat};
    use hills_sim::Outcome;

    let (transport, conns) = LocalTransport::new(&[PlayerId(0)]);
    let mut config = ServerConfig {
        seed: 6,
        seats: [Seat::Human, Seat::Ai(AiConfig::default())],
        ..ServerConfig::default()
    };
    config.sim.limits.time_limit = 1.0;
    let mut server = Server::new(config, transport);
    hello(&conns[0]);
    for _ in 0..25 {
        server.tick();
    }
    let over = MatchState::Over {
        outcome: Outcome::Draw,
        reason: EndReason::TimeUp,
    };
    assert_eq!(server.match_state(), over);
    let msgs = drain(&conns[0]);
    assert!(msgs.contains(&ServerMsg::Match(over)));
    assert_eq!(last_snapshot(&msgs).ticks_left, Some(0));

    conns[0].send(ClientMsg::Rematch(true)).unwrap();
    // Asked in tick 1, set up in tick 2, played from then on.
    for _ in 0..4 {
        server.tick();
    }
    let msgs = drain(&conns[0]);
    let welcome = msgs
        .iter()
        .find_map(|m| match m {
            ServerMsg::Welcome { team, map_seed, .. } => Some((*team, *map_seed)),
            _ => None,
        })
        .expect("a welcome to the new match");
    assert_eq!(welcome, (Team::A, 7));
    assert!(msgs.contains(&ServerMsg::Match(MatchState::Playing)));
    assert_eq!(server.sim().seed(), 7);
    assert!(server.sim().tick() < 5);
    assert_eq!(last_snapshot(&msgs).tick, server.sim().tick());
}
