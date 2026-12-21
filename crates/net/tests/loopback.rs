//! Both ends over real UDP sockets on this machine.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use hills_net::{
    BadLink, ConnState, LeaveReason, LinkParams, NetClient, NetConfig, NetEvent, NetServer,
    PlayerKey,
};
use hills_proto::{ClientMsg, Command, PROTOCOL_VERSION, ServerMsg, Snapshot};
use hills_sim::{PlayerId, SimConfig, Team, UnitId};

fn localhost() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 0).into()
}

fn quick() -> NetConfig {
    NetConfig {
        timeout: Duration::from_millis(600),
        kick_grace: Duration::from_millis(200),
        ..NetConfig::default()
    }
}

fn key() -> PlayerKey {
    PlayerKey::new(0x5eed).unwrap()
}

fn hello() -> ClientMsg {
    ClientMsg::Hello {
        protocol_version: PROTOCOL_VERSION,
        name: "test".into(),
    }
}

fn welcome() -> ServerMsg {
    ServerMsg::Welcome {
        player: PlayerId(0),
        team: Team::A,
        map_seed: 7,
        map_hash: 9,
        config: Box::<SimConfig>::default(),
    }
}

/// Both ends and everything they have seen.
struct Pair {
    server: NetServer,
    client: NetClient,
    events: Vec<NetEvent>,
    msgs: Vec<ServerMsg>,
}

impl Pair {
    /// A server and a client connecting to it, or to `via` in its place.
    fn new(config: &NetConfig, via: Option<&BadLink>) -> Self {
        let server = NetServer::bind(localhost(), config.clone()).unwrap();
        let target = via.map_or(server.local_addr(), BadLink::addr);
        Self {
            client: NetClient::connect(target, key(), config.clone()).unwrap(),
            server,
            events: Vec::new(),
            msgs: Vec::new(),
        }
    }

    fn step(&mut self) {
        self.events.extend(self.server.update());
        self.server.flush();
        self.msgs.extend(self.client.poll());
        std::thread::sleep(Duration::from_millis(2));
    }

    /// Runs both ends until `done`, or panics after `limit`.
    fn run_until(&mut self, limit: Duration, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + limit;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.step();
        }
    }

    fn connected_id(&mut self) -> u64 {
        self.run_until(Duration::from_secs(5), "the connection", |p| {
            p.events.iter().any(|e| matches!(e, NetEvent::Connected(_)))
                && *p.client.state() == ConnState::Connected
        });
        self.events
            .iter()
            .find_map(|e| match e {
                NetEvent::Connected(id) => Some(*id),
                _ => None,
            })
            .unwrap()
    }

    fn left(&self) -> Option<LeaveReason> {
        self.events.iter().find_map(|e| match e {
            NetEvent::Disconnected(_, why) => Some(*why),
            _ => None,
        })
    }
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn messages_cross_both_ways_and_the_welcome_comes_first() {
    let mut p = Pair::new(&quick(), None);
    // Queued before the handshake finishes; still delivered.
    p.client.send(&hello());
    let id = p.connected_id();
    p.run_until(5 * SECOND, "the hello", |p| {
        p.events
            .iter()
            .any(|e| matches!(e, NetEvent::Message(from, m) if *from == id && *m == hello()))
    });

    // Snapshots sent before the welcome must not be seen before it.
    for tick in 0..5 {
        p.server
            .send(id, &ServerMsg::Snapshot(Snapshot::empty(tick)));
        p.step();
    }
    p.server.send(id, &welcome());
    p.server.send(id, &ServerMsg::Snapshot(Snapshot::empty(99)));
    p.run_until(5 * SECOND, "snapshot 99", |p| {
        p.msgs.contains(&ServerMsg::Snapshot(Snapshot::empty(99)))
    });
    assert_eq!(p.msgs[0], welcome());
    assert!(p.client.stats().bytes_in_per_sec > 0.0);
}

#[test]
fn the_server_learns_the_clients_key() {
    let mut p = Pair::new(&quick(), None);
    let id = p.connected_id();
    assert_eq!(p.server.client_key(id), Some(key()));
    assert!(p.server.silence(id).unwrap() < SECOND);
    assert_eq!(p.server.client_key(id + 1), None);
}

#[test]
fn closing_the_client_is_noticed_at_once() {
    let mut p = Pair::new(&quick(), None);
    p.connected_id();
    let closed = Instant::now();
    p.client.disconnect();
    p.run_until(5 * SECOND, "the server to notice", |p| p.left().is_some());
    assert_eq!(p.left(), Some(LeaveReason::Left));
    // Told, not timed out.
    assert!(closed.elapsed() < quick().timeout);
    assert!(matches!(p.client.state(), ConnState::Disconnected(_)));
}

#[test]
fn a_silent_client_times_out() {
    let config = quick();
    let mut p = Pair::new(&config, None);
    p.connected_id();
    // The client stops polling (a frozen or unplugged machine).
    let silent = Instant::now();
    let deadline = silent + 5 * SECOND;
    while p.left().is_none() {
        assert!(Instant::now() < deadline, "the server never gave up");
        p.events.extend(p.server.update());
        p.server.flush();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(p.left(), Some(LeaveReason::TimedOut));
    assert!(silent.elapsed() >= config.timeout);
}

#[test]
fn a_silent_or_missing_server_ends_the_connection_with_a_reason() {
    let config = quick();
    let mut p = Pair::new(&config, None);
    p.connected_id();
    // The server stops updating.
    let deadline = Instant::now() + 5 * SECOND;
    while !matches!(p.client.state(), ConnState::Disconnected(_)) {
        assert!(Instant::now() < deadline, "the client never gave up");
        p.client.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        *p.client.state(),
        ConnState::Disconnected("the server stopped responding".into())
    );

    // Nobody is listening at all.
    let nobody = UdpSocket::bind(localhost()).unwrap();
    let mut client = NetClient::connect(nobody.local_addr().unwrap(), key(), config).unwrap();
    let deadline = Instant::now() + 5 * SECOND;
    while !matches!(client.state(), ConnState::Disconnected(_)) {
        assert!(Instant::now() < deadline, "the client never gave up");
        client.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        *client.state(),
        ConnState::Disconnected("no answer from the server".into())
    );
}

#[test]
fn a_dropped_server_tells_its_clients() {
    let mut p = Pair::new(&quick(), None);
    p.connected_id();
    let Pair {
        server, mut client, ..
    } = p;
    let dropped = Instant::now();
    drop(server);
    while !matches!(client.state(), ConnState::Disconnected(_)) {
        assert!(dropped.elapsed() < 5 * SECOND, "the client never noticed");
        client.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(dropped.elapsed() < quick().timeout);
    assert_eq!(
        *client.state(),
        ConnState::Disconnected("the server closed the connection".into())
    );
}

#[test]
fn a_kicked_client_still_gets_the_reason() {
    let mut p = Pair::new(&quick(), None);
    let id = p.connected_id();
    p.server.send(
        id,
        &ServerMsg::DebugPaths {
            tick: 1,
            paths: Vec::new(),
        },
    );
    p.server.kick(id);
    // Ignored from now on.
    p.client.send(&hello());
    p.run_until(5 * SECOND, "the kick", |p| {
        p.left().is_some() && matches!(p.client.state(), ConnState::Disconnected(_))
    });
    assert_eq!(p.left(), Some(LeaveReason::Kicked));
    assert_eq!(p.msgs.len(), 1, "the message sent before the kick");
    assert!(!p.events.iter().any(|e| matches!(e, NetEvent::Message(..))));
}

#[test]
fn stray_packets_are_ignored() {
    let mut p = Pair::new(&quick(), None);
    let stray = UdpSocket::bind(localhost()).unwrap();
    for len in [0usize, 1, 7, 64, 1200] {
        let junk: Vec<u8> = (0..len).map(|i| (i * 37 + len) as u8).collect();
        stray.send_to(&junk, p.server.local_addr()).unwrap();
    }
    p.connected_id();
    assert_eq!(p.events.len(), 1, "{:?}", p.events);
}

#[test]
fn a_bad_link_delays_and_drops_but_reliable_messages_all_arrive_in_order() {
    let config = NetConfig::default();
    let server = NetServer::bind(localhost(), config.clone()).unwrap();
    let params = LinkParams {
        delay: Duration::from_millis(50),
        jitter: Duration::from_millis(20),
        loss: 0.10,
    };
    let link = BadLink::spawn(server.local_addr(), params, 42).unwrap();
    let mut p = Pair {
        client: NetClient::connect(link.addr(), key(), config).unwrap(),
        server,
        events: Vec::new(),
        msgs: Vec::new(),
    };
    let id = p.connected_id();
    p.server.send(id, &welcome());

    // 100 numbered commands up, 200 snapshots down, at 20 Hz.
    let command = |n: u32| {
        ClientMsg::Command(Command::Stop {
            units: vec![UnitId::new(n, 0)],
        })
    };
    for n in 0..200u32 {
        if n % 2 == 0 {
            p.client.send(&command(n / 2));
        }
        p.server.send(id, &ServerMsg::Snapshot(Snapshot::empty(n)));
        let next = Instant::now() + Duration::from_millis(10);
        while Instant::now() < next {
            p.step();
        }
    }
    let commands = |p: &Pair| {
        p.events
            .iter()
            .filter_map(|e| match e {
                NetEvent::Message(_, m) => Some(m.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    p.run_until(10 * SECOND, "every command", |p| commands(p).len() >= 100);
    assert_eq!(commands(&p), (0..100).map(command).collect::<Vec<_>>());

    assert_eq!(p.msgs[0], welcome());
    let snapshots = p.msgs.len() - 1;
    // 10% of 200 are lost, give or take.
    assert!(
        (150..200).contains(&snapshots),
        "{snapshots} snapshots arrived"
    );
    let ping = p.client.stats().ping;
    assert!(
        ping > Duration::from_millis(80) && ping < Duration::from_millis(400),
        "ping {ping:?} over a link with a 100 ms round trip"
    );
    assert!(
        p.client.stats().loss > 0.02,
        "loss {}",
        p.client.stats().loss
    );
}
