//! The server over real UDP sockets on this machine, played by headless
//! clients that know only what the network tells them.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use hills_net::{BadLink, ConnState, LinkParams, NetClient};
use hills_proto::{ClientMsg, MatchState, PROTOCOL_VERSION, ServerMsg, Snapshot};
use hills_server::{
    AiConfig, HostTransport, LocalTransport, MatchRules, NetConfig, NetServer, NetTransport, Seat,
    Server, ServerConfig,
};
use hills_sim::{Command, Event, Map, Outcome, PlayerId, SimConfig, TICK_HZ, Team, UnitId, Vec2};

const BOTH: [PlayerId; 2] = [PlayerId(0), PlayerId(1)];

fn net_config() -> NetConfig {
    NetConfig {
        timeout: Duration::from_millis(700),
        kick_grace: Duration::from_millis(200),
        ..NetConfig::default()
    }
}

fn rules() -> MatchRules {
    MatchRules {
        countdown_ticks: 4,
        ..MatchRules::networked()
    }
}

fn listen(config: ServerConfig, seats: &[PlayerId]) -> Server<NetTransport> {
    let net = NetServer::bind((Ipv4Addr::LOCALHOST, 0).into(), net_config()).unwrap();
    Server::new(config, NetTransport::new(net, seats))
}

fn server(seed: u64) -> Server<NetTransport> {
    listen(
        ServerConfig {
            seed,
            rules: rules(),
            ..ServerConfig::default()
        },
        &BOTH,
    )
}

fn addr(server: &Server<NetTransport>) -> SocketAddr {
    server.transport().local_addr()
}

/// A headless player. It sees the match only through the messages it
/// receives, and plays by sending its army at the enemy's.
struct Bot {
    client: NetClient,
    team: Option<Team>,
    map_seed: Option<u64>,
    states: Vec<MatchState>,
    refused: Option<String>,
    latest: Option<Snapshot>,
    snapshots: u32,
    /// Units seen dying, from events.
    deaths: Vec<UnitId>,
    last_order: u32,
    /// Sends orders when set.
    plays: bool,
}

impl Bot {
    fn join(server: SocketAddr) -> Self {
        Self::join_as(server, PROTOCOL_VERSION)
    }

    fn join_as(server: SocketAddr, protocol_version: u32) -> Self {
        let mut client = NetClient::connect(server, net_config()).unwrap();
        client.send(&ClientMsg::Hello {
            protocol_version,
            name: "bot".into(),
        });
        Self {
            client,
            team: None,
            map_seed: None,
            states: Vec::new(),
            refused: None,
            latest: None,
            snapshots: 0,
            deaths: Vec::new(),
            last_order: 0,
            plays: true,
        }
    }

    fn pump(&mut self) {
        for msg in self.client.poll() {
            match msg {
                ServerMsg::Welcome {
                    team,
                    map_seed,
                    map_hash,
                    config,
                    ..
                } => {
                    // The same check the game makes: we can rebuild the map.
                    let map = Map::generate(map_seed, &config.terrain, &config.map);
                    assert_eq!(map.content_hash(), map_hash);
                    self.team = Some(team);
                    self.map_seed = Some(map_seed);
                }
                ServerMsg::Match(state) => self.states.push(state),
                ServerMsg::Refused { reason } => self.refused = Some(reason),
                ServerMsg::Snapshot(s) => {
                    assert!(self.team.is_some(), "a snapshot before the welcome");
                    self.snapshots += 1;
                    for e in &s.events {
                        if let Event::Died { unit } = e.event
                            && !self.deaths.contains(&unit)
                        {
                            self.deaths.push(unit);
                        }
                    }
                    if self.latest.as_ref().is_none_or(|l| s.tick > l.tick) {
                        self.latest = Some(s);
                    }
                }
                ServerMsg::DebugPaths { .. } => {}
            }
        }
        self.play();
    }

    /// Once a second of game time, attack-move everything at the middle of
    /// the enemy army.
    fn play(&mut self) {
        let (Some(team), Some(s)) = (self.team, &self.latest) else {
            return;
        };
        if !self.plays || self.state() != Some(MatchState::Playing) {
            return;
        }
        if s.tick < self.last_order + TICK_HZ && self.last_order != 0 {
            return;
        }
        let me = team.player();
        let units: Vec<UnitId> = s
            .units
            .iter()
            .filter(|u| u.owner == me)
            .map(|u| u.id)
            .collect();
        let enemies: Vec<Vec2> = s
            .units
            .iter()
            .filter(|u| u.owner != me)
            .map(|u| u.pos)
            .collect();
        if units.is_empty() || enemies.is_empty() {
            return;
        }
        let target = enemies.iter().sum::<Vec2>() / enemies.len() as f32;
        self.last_order = s.tick.max(1);
        self.client
            .send(&ClientMsg::Command(Command::AttackMove { units, target }));
    }

    fn state(&self) -> Option<MatchState> {
        self.states.last().copied()
    }

    fn over(&self) -> Option<(Outcome, bool)> {
        match self.state() {
            Some(MatchState::Over { outcome, forfeit }) => Some((outcome, forfeit)),
            _ => None,
        }
    }

    fn disconnected(&self) -> bool {
        matches!(self.client.state(), ConnState::Disconnected(_))
    }
}

/// Ticks the server and pumps the bots until `done`, at `tick_every` per
/// tick (zero: as fast as the loopback allows).
fn run<T: hills_server::Transport>(
    server: &mut Server<T>,
    bots: &mut [&mut Bot],
    tick_every: Duration,
    limit: Duration,
    what: &str,
    mut done: impl FnMut(&Server<T>, &[&mut Bot]) -> bool,
) {
    let start = Instant::now();
    let mut next = start;
    while !done(server, bots) {
        assert!(start.elapsed() < limit, "timed out waiting for {what}");
        if Instant::now() >= next {
            server.tick();
            next += tick_every;
        }
        for bot in bots.iter_mut() {
            bot.pump();
        }
        std::thread::sleep(Duration::from_micros(500));
    }
}

const FAST: Duration = Duration::ZERO;
const SECONDS: Duration = Duration::from_secs(1);

#[test]
fn two_clients_play_a_whole_match_over_udp() {
    let mut server = server(3);
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        120 * SECONDS,
        "the match to end",
        |_, bots| bots.iter().all(|b| b.over().is_some()),
    );

    let dead = 40 - server.sim().units().len();
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "the last snapshots",
        |_, bots| bots.iter().all(|b| b.deaths.len() >= dead),
    );

    let outcome = server.sim().outcome();
    assert_ne!(outcome, Outcome::Ongoing);
    assert_eq!(a.over(), Some((outcome, false)));
    assert_eq!(b.over(), Some((outcome, false)));
    // First to arrive is blue.
    assert_eq!((a.team, b.team), (Some(Team::A), Some(Team::B)));
    // Each saw the whole sequence.
    for bot in [&a, &b] {
        assert_eq!(bot.states[0], MatchState::Waiting);
        assert!(bot.states.contains(&MatchState::Playing));
        // Every death the server knows of, each client saw happen.
        assert_eq!(bot.deaths.len(), dead);
    }
    println!(
        "match over at tick {}: {outcome:?}; snapshots seen {} and {}",
        server.sim().tick(),
        a.snapshots,
        b.snapshots
    );
}

#[test]
fn a_match_survives_a_bad_link() {
    // A quick fight, so the test can run at the real 20 Hz (the link's
    // delay is real time) without taking minutes.
    let mut sim = SimConfig::default();
    sim.unit.base_damage *= 4.0;
    let mut server = listen(
        ServerConfig {
            seed: 5,
            sim,
            rules: rules(),
            ..ServerConfig::default()
        },
        &BOTH,
    );
    let params = LinkParams {
        delay: Duration::from_millis(100),
        jitter: Duration::from_millis(30),
        loss: 0.05,
    };
    let links = [
        BadLink::spawn(addr(&server), params, 11).unwrap(),
        BadLink::spawn(addr(&server), params, 12).unwrap(),
    ];
    let mut a = Bot::join(links[0].addr());
    // Let the first settle into its seat before the second connects.
    run(
        &mut server,
        &mut [&mut a],
        FAST,
        10 * SECONDS,
        "the first client",
        |_, bots| bots[0].team.is_some(),
    );
    let mut b = Bot::join(links[1].addr());
    let tick = Duration::from_secs(1) / TICK_HZ;
    run(
        &mut server,
        &mut [&mut a, &mut b],
        tick,
        180 * SECONDS,
        "the match to end",
        |_, bots| bots.iter().all(|b| b.over().is_some()),
    );

    // "Over" travels reliably and can beat the last snapshots; let those
    // land too before counting.
    let dead = 40 - server.sim().units().len();
    run(
        &mut server,
        &mut [&mut a, &mut b],
        tick,
        10 * SECONDS,
        "the last snapshots",
        |_, bots| bots.iter().all(|b| b.deaths.len() >= dead),
    );

    let outcome = server.sim().outcome();
    assert_ne!(outcome, Outcome::Ongoing);
    let ticks = server.sim().tick();
    for bot in [&a, &b] {
        assert_eq!(bot.over(), Some((outcome, false)));
        // About 5% of snapshots are lost.
        assert!(
            bot.snapshots > ticks * 85 / 100 && bot.snapshots < ticks,
            "{} of {ticks} snapshots arrived",
            bot.snapshots
        );
        // Events ride in four snapshots each, so none went missing.
        assert_eq!(bot.deaths.len(), dead);
        let stats = bot.client.stats();
        assert!(
            stats.ping > Duration::from_millis(150),
            "ping {:?}",
            stats.ping
        );
    }
    println!(
        "bad link: over at tick {ticks}: {outcome:?}; snapshots {} and {}; ping {:?}, loss {:.1}%, \
         {:.0} B/s in, {:.0} B/s out",
        a.snapshots,
        b.snapshots,
        a.client.stats().ping,
        a.client.stats().loss * 100.0,
        a.client.stats().bytes_in_per_sec,
        a.client.stats().bytes_out_per_sec,
    );
}

#[test]
fn nothing_moves_until_both_are_here_and_a_countdown_has_run() {
    let mut server = listen(
        ServerConfig {
            rules: MatchRules {
                countdown_ticks: 30,
                ..rules()
            },
            ..ServerConfig::default()
        },
        &BOTH,
    );
    let mut a = Bot::join(addr(&server));
    run(
        &mut server,
        &mut [&mut a],
        FAST,
        10 * SECONDS,
        "the field",
        |_, bots| bots[0].latest.is_some(),
    );
    for _ in 0..20 {
        server.tick();
    }
    a.pump();
    // Waiting: one look at the field, and time stands still.
    assert_eq!(a.states, [MatchState::Waiting]);
    assert_eq!((a.snapshots, server.sim().tick()), (1, 0));

    // The second player arrives: a countdown, visible to both.
    let mut b = Bot::join(addr(&server));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "the countdown",
        |_, bots| {
            bots.iter()
                .all(|b| matches!(b.state(), Some(MatchState::Starting { .. })))
        },
    );
    assert_eq!(a.state(), Some(MatchState::Starting { ticks: 30 }));
    assert_eq!(server.sim().tick(), 0);

    // They leave during the countdown: back to waiting.
    b.client.disconnect();
    run(
        &mut server,
        &mut [&mut a],
        FAST,
        10 * SECONDS,
        "waiting again",
        |_, bots| bots[0].state() == Some(MatchState::Waiting),
    );
    assert_eq!(server.sim().tick(), 0);

    // Someone else takes the seat, and this time it starts.
    let mut c = Bot::join(addr(&server));
    run(
        &mut server,
        &mut [&mut a, &mut c],
        FAST,
        10 * SECONDS,
        "the start",
        |server, _| server.sim().tick() > 5,
    );
    assert_eq!(c.team, Some(Team::B));
    assert_eq!(a.state(), Some(MatchState::Playing));
}

#[test]
fn a_third_client_is_told_the_match_is_full() {
    let mut server = server(0);
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "two players",
        |_, bots| bots.iter().all(|b| b.team.is_some()),
    );
    let mut c = Bot::join(addr(&server));
    run(
        &mut server,
        &mut [&mut a, &mut b, &mut c],
        FAST,
        10 * SECONDS,
        "the refusal",
        |_, bots| bots[2].disconnected(),
    );
    assert_eq!(c.refused.as_deref(), Some("the match is full"));
    assert_eq!(c.team, None);
    // The match goes on for the other two.
    assert!(!a.disconnected() && !b.disconnected());
    assert!(a.over().is_none());
}

#[test]
fn a_client_with_another_version_is_refused_and_its_seat_freed() {
    let mut server = server(0);
    let mut old = Bot::join_as(addr(&server), PROTOCOL_VERSION - 1);
    run(
        &mut server,
        &mut [&mut old],
        FAST,
        10 * SECONDS,
        "the refusal",
        |_, bots| bots[0].disconnected(),
    );
    let reason = old.refused.clone().expect("no reason given");
    assert!(reason.contains("older than the server"), "{reason}");
    assert_eq!(old.team, None);

    // Both seats are still there for players who can use them.
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "two players",
        |_, bots| bots.iter().all(|b| b.team.is_some()),
    );
    assert_eq!((a.team, b.team), (Some(Team::A), Some(Team::B)));
}

#[test]
fn one_client_plays_the_servers_ai() {
    let mut server = listen(
        ServerConfig {
            seed: 2,
            seats: [Seat::Human, Seat::Ai(AiConfig::default())],
            rules: rules(),
            ..ServerConfig::default()
        },
        &[PlayerId(0)],
    );
    let mut a = Bot::join(addr(&server));
    // A passive player: the AI comes over and wins.
    a.plays = false;
    run(
        &mut server,
        &mut [&mut a],
        FAST,
        120 * SECONDS,
        "the match to end",
        |_, bots| bots[0].over().is_some(),
    );
    assert_eq!(a.team, Some(Team::A));
    assert_eq!(a.over(), Some((Outcome::Won(Team::B), false)));
    // The only seat is taken: a second client is turned away.
    let mut b = Bot::join(addr(&server));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "the refusal",
        |_, bots| bots[1].disconnected(),
    );
    assert_eq!(b.refused.as_deref(), Some("the match is full"));
}

/// Two bots in a running match.
fn playing() -> (Server<NetTransport>, Bot, Bot) {
    let mut server = server(1);
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "the start",
        |server, bots| server.sim().tick() > 20 && bots.iter().all(|b| b.snapshots > 10),
    );
    (server, a, b)
}

#[test]
fn leaving_mid_match_forfeits_it() {
    let (mut server, mut a, mut b) = playing();
    a.client.disconnect();
    run(
        &mut server,
        &mut [&mut b],
        FAST,
        10 * SECONDS,
        "the forfeit",
        |_, bots| bots[0].over().is_some(),
    );
    assert_eq!(b.over(), Some((Outcome::Won(Team::B), true)));
    assert_eq!(
        server.match_state(),
        MatchState::Over {
            outcome: Outcome::Won(Team::B),
            forfeit: true
        }
    );
    // The winner stays connected, and the sim itself is undecided.
    assert!(!b.disconnected());
    assert_eq!(server.sim().outcome(), Outcome::Ongoing);
}

#[test]
fn going_silent_mid_match_forfeits_it_after_the_timeout() {
    let (mut server, mut a, b) = playing();
    let silent = Instant::now();
    // `b` is never pumped again: a frozen or unplugged machine.
    run(
        &mut server,
        &mut [&mut a],
        FAST,
        10 * SECONDS,
        "the forfeit",
        |_, bots| bots[0].over().is_some(),
    );
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), true)));
    assert!(silent.elapsed() >= net_config().timeout);
    drop(b);
}

#[test]
fn a_dedicated_server_sets_up_a_new_match_when_the_players_are_gone() {
    let mut server = listen(
        ServerConfig {
            seed: 8,
            rules: MatchRules {
                rematch: true,
                linger_ticks: 40,
                ..rules()
            },
            ..ServerConfig::default()
        },
        &BOTH,
    );
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    run(
        &mut server,
        &mut [&mut a, &mut b],
        FAST,
        10 * SECONDS,
        "the start",
        |server, _| server.sim().tick() > 10,
    );
    assert_eq!(a.map_seed, Some(8));

    // One leaves (the other wins) and the winner dawdles: after the linger
    // time they are sent away with a reason.
    b.client.disconnect();
    run(
        &mut server,
        &mut [&mut a],
        FAST,
        10 * SECONDS,
        "the winner to be sent away",
        |_, bots| bots[0].disconnected(),
    );
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), true)));
    assert!(
        a.refused
            .as_deref()
            .is_some_and(|r| r.contains("join again"))
    );
    assert_eq!(server.match_state(), MatchState::Waiting);
    assert_eq!((server.sim().seed(), server.sim().tick()), (9, 0));

    // New players get the new match.
    let (mut c, mut d) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    run(
        &mut server,
        &mut [&mut c, &mut d],
        FAST,
        10 * SECONDS,
        "the next match",
        |server, bots| server.sim().tick() > 10 && bots.iter().all(|b| b.snapshots > 5),
    );
    assert_eq!((c.map_seed, d.map_seed), (Some(9), Some(9)));
    assert_eq!((c.team, d.team), (Some(Team::A), Some(Team::B)));
}

#[test]
fn a_host_plays_in_process_against_a_client_over_udp() {
    let (local, mut conns) = LocalTransport::new(&[PlayerId(0)]);
    let net = NetServer::bind((Ipv4Addr::LOCALHOST, 0).into(), net_config()).unwrap();
    let remote = NetTransport::new(net, &[PlayerId(1)]);
    let join_at = remote.local_addr();
    let mut server = Server::new(
        ServerConfig {
            rules: rules(),
            ..ServerConfig::default()
        },
        HostTransport::new(local, remote),
    );
    let host = conns.remove(0);
    host.send(ClientMsg::Hello {
        protocol_version: PROTOCOL_VERSION,
        name: "host".into(),
    })
    .unwrap();
    server.tick();
    let mut seen: Vec<ServerMsg> = std::iter::from_fn(|| host.try_recv()).collect();
    assert!(matches!(seen[0], ServerMsg::Welcome { team: Team::A, .. }));
    assert_eq!(seen[1], ServerMsg::Match(MatchState::Waiting));

    let mut joiner = Bot::join(join_at);
    run(
        &mut server,
        &mut [&mut joiner],
        FAST,
        10 * SECONDS,
        "the start",
        |server, bots| server.sim().tick() > 10 && bots[0].snapshots > 5,
    );
    assert_eq!(joiner.team, Some(Team::B));
    seen.extend(std::iter::from_fn(|| host.try_recv()));
    assert!(seen.contains(&ServerMsg::Match(MatchState::Playing)));
    let snapshots = seen
        .iter()
        .filter(|m| matches!(m, ServerMsg::Snapshot(_)))
        .count();
    assert!(snapshots > 10);

    // The joiner leaves: the host wins by forfeit.
    joiner.client.disconnect();
    for _ in 0..200 {
        server.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    seen.extend(std::iter::from_fn(|| host.try_recv()));
    assert!(seen.contains(&ServerMsg::Match(MatchState::Over {
        outcome: Outcome::Won(Team::A),
        forfeit: true
    })));
}
