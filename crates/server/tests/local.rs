//! Drives the server through `LocalTransport` without sleeping.

use std::time::{Duration, Instant};

use hills_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg, Snapshot};
use hills_server::{LocalTransport, Server, ServerConfig, spawn_embedded};
use hills_sim::{Command, PlayerId, Team, Terrain, Vec2};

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
        terrain_seed,
        terrain_params,
        terrain_hash,
    } = &msgs[0]
    else {
        panic!("expected Welcome first, got {:?}", msgs[0]);
    };
    assert_eq!((*player, *team), (PlayerId(0), Team::A));
    let regenerated = Terrain::generate_rolling_hills(*terrain_seed, terrain_params);
    assert_eq!(regenerated.content_hash(), *terrain_hash);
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
    let target = Vec2::new(128.0, 90.0);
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

    // ~100 m at 6 m/s is ~17 s, i.e. ~340 ticks.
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
fn wrong_protocol_version_is_ignored() {
    let (transport, conns) = LocalTransport::new(&[PlayerId(0)]);
    let mut server = Server::new(ServerConfig::default(), transport);
    conns[0]
        .send(ClientMsg::Hello {
            protocol_version: PROTOCOL_VERSION + 1,
            name: "old".into(),
        })
        .unwrap();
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
