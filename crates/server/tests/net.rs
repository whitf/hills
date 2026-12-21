//! The server over real UDP sockets on this machine, played by headless
//! clients that know only what the network tells them.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use hills_net::{BadLink, ConnState, LinkParams, NetClient, PlayerKey};
use hills_proto::{
    ClientMsg, EndReason, MatchState, PROTOCOL_VERSION, Roster, SeatStatus, ServerMsg, Snapshot,
};
use hills_server::{
    AiConfig, HostTransport, LocalTransport, MatchRules, NetConfig, NetServer, NetTransport, Seat,
    Server, ServerConfig,
};
use hills_sim::{
    Command, Event, Map, OrderKind, Outcome, PlayerId, SimConfig, TICK_HZ, Team, UnitId, Vec2,
};

const BOTH: [PlayerId; 2] = [PlayerId(0), PlayerId(1)];

fn net_config() -> NetConfig {
    NetConfig {
        timeout: Duration::from_millis(700),
        kick_grace: Duration::from_millis(200),
        ..NetConfig::default()
    }
}

/// A short countdown, and no second chance for a dropped player (the
/// grace period has its own tests).
fn rules() -> MatchRules {
    MatchRules {
        countdown_ticks: 4,
        grace_ticks: 0,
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

/// A key no other bot of this test run has.
fn new_key() -> PlayerKey {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    PlayerKey::new(NEXT.fetch_add(1, Ordering::Relaxed)).unwrap()
}

/// A headless player. It sees the match only through the messages it
/// receives, and plays by sending its army at the enemy's.
struct Bot {
    client: NetClient,
    key: PlayerKey,
    team: Option<Team>,
    map_seed: Option<u64>,
    /// Welcomes received: one per match set up while connected.
    welcomes: u32,
    roster: Option<Roster>,
    /// Some roster showed a player away.
    saw_away: bool,
    /// Says "ready" as soon as it is welcomed.
    auto_ready: bool,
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
        Self::connect(server, new_key(), protocol_version)
    }

    /// Joins as the player with `key`: the same game as another bot with
    /// that key, started again.
    fn join_with(key: PlayerKey, server: SocketAddr) -> Self {
        Self::connect(server, key, PROTOCOL_VERSION)
    }

    fn connect(server: SocketAddr, key: PlayerKey, protocol_version: u32) -> Self {
        let client = NetClient::connect(server, key, net_config()).unwrap();
        Self::with(client, key, protocol_version)
    }

    fn with(mut client: NetClient, key: PlayerKey, protocol_version: u32) -> Self {
        client.send(&ClientMsg::Hello {
            protocol_version,
            name: "bot".into(),
        });
        Self {
            client,
            key,
            team: None,
            map_seed: None,
            welcomes: 0,
            roster: None,
            saw_away: false,
            auto_ready: true,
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
                    self.welcomes += 1;
                    // A new match: the clock starts over.
                    self.latest = None;
                    self.last_order = 0;
                    if self.auto_ready && self.welcomes == 1 {
                        self.client.send(&ClientMsg::Ready(true));
                    }
                }
                ServerMsg::Roster(roster) => {
                    self.saw_away |= roster
                        .seats
                        .iter()
                        .any(|s| matches!(s.status, SeatStatus::Away { .. }));
                    self.roster = Some(roster);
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

    fn over(&self) -> Option<(Outcome, EndReason)> {
        match self.state() {
            Some(MatchState::Over { outcome, reason }) => Some((outcome, reason)),
            _ => None,
        }
    }

    /// The status of a team's seat, as last told.
    fn status(&self, team: Team) -> Option<SeatStatus> {
        self.roster.as_ref().map(|r| r.seat(team).status)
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
    assert_eq!(a.over(), Some((outcome, EndReason::WipedOut)));
    assert_eq!(b.over(), Some((outcome, EndReason::WipedOut)));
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
        assert_eq!(bot.over(), Some((outcome, EndReason::WipedOut)));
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
    assert_eq!(a.over(), Some((Outcome::Won(Team::B), EndReason::WipedOut)));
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
    playing_by(rules(), SimConfig::default(), true)
}

/// Two bots in a running match with these rules and tuning. With `plays`
/// off they never give an order.
fn playing_by(rules: MatchRules, sim: SimConfig, plays: bool) -> (Server<NetTransport>, Bot, Bot) {
    let mut server = listen(
        ServerConfig {
            seed: 1,
            sim,
            rules,
            ..ServerConfig::default()
        },
        &BOTH,
    );
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    a.plays = plays;
    b.plays = plays;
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
    assert_eq!(b.over(), Some((Outcome::Won(Team::B), EndReason::Forfeit)));
    assert_eq!(
        server.match_state(),
        MatchState::Over {
            outcome: Outcome::Won(Team::B),
            reason: EndReason::Forfeit,
        }
    );
    // The winner stays connected, and the sim itself is undecided.
    assert!(!b.disconnected());
    assert_eq!(server.sim().outcome(), Outcome::Ongoing);
}

#[test]
fn going_silent_mid_match_forfeits_it_after_the_timeout() {
    let (mut server, mut a, b) = quiet_match(0);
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
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), EndReason::Forfeit)));
    assert!(silent.elapsed() >= net_config().timeout);
    drop(b);
}

#[test]
fn a_dedicated_server_sets_up_a_new_match_when_the_players_are_gone() {
    let mut server = listen(
        ServerConfig {
            seed: 8,
            rules: MatchRules {
                recycle: true,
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
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), EndReason::Forfeit)));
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
    host.send(ClientMsg::Ready(true)).unwrap();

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
        reason: EndReason::Forfeit,
    })));
}

/// [`run`] as fast as it goes, for at most ten seconds.
fn until<T: hills_server::Transport>(
    server: &mut Server<T>,
    bots: &mut [&mut Bot],
    what: &str,
    done: impl FnMut(&Server<T>, &[&mut Bot]) -> bool,
) {
    run(server, bots, FAST, 10 * SECONDS, what, done);
}

/// Two bots that have arrived but not said they are ready.
fn in_the_lobby(config: ServerConfig) -> (Server<NetTransport>, Bot, Bot) {
    let mut server = listen(config, &BOTH);
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    a.auto_ready = false;
    b.auto_ready = false;
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the lobby",
        |_, bots| {
            bots.iter().all(|b| {
                b.state() == Some(MatchState::Lobby)
                    && b.status(Team::A) == Some(SeatStatus::Here)
                    && b.status(Team::B) == Some(SeatStatus::Here)
            })
        },
    );
    (server, a, b)
}

fn ready(bot: &Bot, team: Team) -> bool {
    bot.roster.as_ref().is_some_and(|r| r.seat(team).ready)
}

#[test]
fn the_match_waits_in_the_lobby_until_both_are_ready() {
    let (mut server, mut a, mut b) = in_the_lobby(ServerConfig {
        rules: MatchRules {
            countdown_ticks: 30,
            ..rules()
        },
        ..ServerConfig::default()
    });
    assert_eq!((a.team, b.team), (Some(Team::A), Some(Team::B)));
    let roster = a.roster.clone().unwrap();
    assert_eq!(roster, server.roster());
    for seat in &roster.seats {
        assert_eq!((seat.name.as_str(), seat.ready), ("bot", false));
    }

    // One is ready: the other sees it, and nothing starts.
    a.client.send(&ClientMsg::Ready(true));
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "blue's ready",
        |_, bots| ready(bots[1], Team::A),
    );
    for _ in 0..40 {
        server.tick();
    }
    assert_eq!(server.match_state(), MatchState::Lobby);
    assert_eq!(server.sim().tick(), 0);

    // Both are: the countdown.
    b.client.send(&ClientMsg::Ready(true));
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the countdown",
        |_, bots| {
            bots.iter()
                .all(|b| matches!(b.state(), Some(MatchState::Starting { .. })))
        },
    );

    // Red thinks again: back to the lobby.
    b.client.send(&ClientMsg::Ready(false));
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the lobby again",
        |_, bots| bots.iter().all(|b| b.state() == Some(MatchState::Lobby)),
    );
    assert!(ready(&a, Team::A) && !ready(&a, Team::B));
    assert_eq!(server.sim().tick(), 0);

    b.client.send(&ClientMsg::Ready(true));
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the start",
        |server, bots| server.sim().tick() > 5 && bots.iter().all(|b| b.snapshots > 3),
    );
    assert_eq!(a.state(), Some(MatchState::Playing));
}

#[test]
fn blue_can_draw_another_map_before_the_match() {
    let (mut server, mut a, mut b) = in_the_lobby(ServerConfig {
        seed: 20,
        rules: rules(),
        ..ServerConfig::default()
    });
    // Red may not. Its "ready" follows its request on the same
    // connection, so once that shows, the request has been handled.
    b.client.send(&ClientMsg::Reroll);
    b.client.send(&ClientMsg::Ready(true));
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "red's ready",
        |_, bots| ready(bots[0], Team::B),
    );
    assert_eq!((a.welcomes, b.welcomes), (1, 1));
    assert_eq!(server.sim().seed(), 20);

    // Blue may: a new map for both, and nobody is ready any more.
    a.client.send(&ClientMsg::Reroll);
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the new map",
        |_, bots| bots.iter().all(|b| b.welcomes == 2 && !ready(b, Team::B)),
    );
    assert_eq!((a.map_seed, b.map_seed), (Some(21), Some(21)));
    assert_eq!((a.team, b.team), (Some(Team::A), Some(Team::B)));
    assert_eq!(server.match_state(), MatchState::Lobby);
    // Each got a look at the new field.
    assert!(a.latest.is_some() && b.latest.is_some());

    a.client.send(&ClientMsg::Ready(true));
    b.client.send(&ClientMsg::Ready(true));
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the start",
        |server, bots| server.sim().tick() > 5 && bots.iter().all(|b| b.snapshots > 3),
    );
    assert_eq!(server.sim().seed(), 21);
}

/// A server whose matches end on time after `seconds` of game time.
fn short_matches(seed: u64, seconds: f32) -> ServerConfig {
    let mut sim = SimConfig::default();
    sim.limits.time_limit = seconds;
    ServerConfig {
        seed,
        sim,
        rules: rules(),
        ..ServerConfig::default()
    }
}

fn attack_moving(server: &Server<NetTransport>, team: Team) -> bool {
    server
        .sim()
        .units()
        .iter()
        .any(|u| u.owner == team.player() && u.order.kind() == OrderKind::AttackMove)
}

/// Both ask for a rematch and both get the next match: checks the seed and
/// the sides, and that each commands the army it now has.
fn rematch(server: &mut Server<NetTransport>, a: &mut Bot, b: &mut Bot, tick: Duration) {
    let (welcomes, seed) = (a.welcomes, server.sim().seed());
    let (team_a, team_b) = (a.team.unwrap(), b.team.unwrap());
    let limit = 30 * SECONDS;

    // One asking is not enough.
    a.client.send(&ClientMsg::Rematch(true));
    run(
        server,
        &mut [a, b],
        tick,
        limit,
        "the request",
        |_, bots| {
            bots[1]
                .roster
                .as_ref()
                .is_some_and(|r| r.seat(team_a).rematch)
        },
    );
    assert!(matches!(server.match_state(), MatchState::Over { .. }));
    assert_eq!(b.welcomes, welcomes);

    b.client.send(&ClientMsg::Rematch(true));
    run(
        server,
        &mut [a, b],
        tick,
        limit,
        "the rematch",
        |_, bots| bots.iter().all(|b| b.welcomes == welcomes + 1),
    );
    assert_eq!(server.sim().seed(), seed + 1);
    assert_eq!((a.map_seed, b.map_seed), (Some(seed + 1), Some(seed + 1)));
    assert_eq!((a.team, b.team), (Some(team_b), Some(team_a)));
    // Straight to the countdown: they both just asked.
    assert!(a.states.contains(&MatchState::Starting { ticks: 4 }));

    run(server, &mut [a, b], tick, limit, "orders", |server, _| {
        attack_moving(server, Team::A) && attack_moving(server, Team::B)
    });
    run(server, &mut [a, b], tick, limit, "the end", |_, bots| {
        bots.iter().all(|b| b.over().is_some())
    });
    for bot in [a, b] {
        assert_eq!(bot.over().unwrap().1, EndReason::TimeUp);
        let roster = bot.roster.as_ref().unwrap();
        assert!(roster.seats.iter().all(|s| !s.rematch && !s.ready));
    }
}

#[test]
fn a_rematch_swaps_sides_on_the_next_seed() {
    let mut server = listen(short_matches(30, 3.0), &BOTH);
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    until(&mut server, &mut [&mut a, &mut b], "the end", |_, bots| {
        bots.iter().all(|b| b.over().is_some())
    });
    // Nobody got hurt in three seconds: a draw, on time.
    assert_eq!(a.over(), Some((Outcome::Draw, EndReason::TimeUp)));
    assert_eq!(b.over(), Some((Outcome::Draw, EndReason::TimeUp)));
    assert_eq!((a.team, b.team), (Some(Team::A), Some(Team::B)));
    // The clock ran down in the snapshots.
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the last snapshot",
        |_, bots| {
            bots.iter()
                .all(|b| b.latest.as_ref().is_some_and(|s| s.ticks_left == Some(0)))
        },
    );

    rematch(&mut server, &mut a, &mut b, FAST);
    assert_eq!((a.team, b.team), (Some(Team::B), Some(Team::A)));
    // And back again.
    rematch(&mut server, &mut a, &mut b, FAST);
    assert_eq!((a.team, b.team), (Some(Team::A), Some(Team::B)));
    assert_eq!(server.sim().seed(), 32);
}

#[test]
fn the_whole_flow_survives_a_bad_link() {
    let mut server = listen(short_matches(40, 2.0), &BOTH);
    let params = LinkParams {
        delay: Duration::from_millis(100),
        jitter: Duration::from_millis(30),
        loss: 0.05,
    };
    let links = [
        BadLink::spawn(addr(&server), params, 21).unwrap(),
        BadLink::spawn(addr(&server), params, 22).unwrap(),
    ];
    let tick = Duration::from_secs(1) / TICK_HZ;
    let mut a = Bot::join(links[0].addr());
    run(
        &mut server,
        &mut [&mut a],
        tick,
        10 * SECONDS,
        "the first client",
        |_, bots| bots[0].team.is_some(),
    );
    let mut b = Bot::join(links[1].addr());
    // Lobby, ready, countdown, a match, and its end.
    run(
        &mut server,
        &mut [&mut a, &mut b],
        tick,
        30 * SECONDS,
        "the first match",
        |_, bots| bots.iter().all(|b| b.over().is_some()),
    );
    for bot in [&a, &b] {
        assert!(bot.states.contains(&MatchState::Lobby));
        assert!(bot.states.contains(&MatchState::Playing));
    }
    rematch(&mut server, &mut a, &mut b, tick);
}

/// A running match in which nothing happens (no orders, no clock), so
/// only leaving can end it. The tests tick thousands of times a second,
/// so a connection's timeout is a long time in ticks: a match that played
/// itself could be over before a drop is even noticed.
fn quiet_match(grace_ticks: u32) -> (Server<NetTransport>, Bot, Bot) {
    let mut sim = SimConfig::default();
    sim.limits.time_limit = 0.0;
    playing_by(
        MatchRules {
            grace_ticks,
            ..rules()
        },
        sim,
        false,
    )
}

#[test]
fn a_dropped_player_can_come_back() {
    let (mut server, mut a, b) = quiet_match(u32::MAX / 2);
    // `b` is never pumped again: its machine froze.
    until(&mut server, &mut [&mut a], "the drop to show", |_, bots| {
        matches!(bots[0].status(Team::B), Some(SeatStatus::Away { .. }))
    });
    // Play goes on.
    assert_eq!(server.match_state(), MatchState::Playing);
    assert_eq!(a.over(), None);
    assert_eq!(a.roster.as_ref().unwrap().seat(Team::B).name, "bot");

    // Someone else doesn't get the seat, whatever address they come from.
    let mut stranger = Bot::join(addr(&server));
    until(
        &mut server,
        &mut [&mut a, &mut stranger],
        "the refusal",
        |_, bots| bots[1].refused.is_some(),
    );
    assert!(stranger.refused.as_deref().unwrap().contains("kept"));
    assert!(matches!(a.status(Team::B), Some(SeatStatus::Away { .. })));

    // The same game, started again, does, and walks into the running
    // match.
    let before = server.sim().tick();
    let mut back = Bot::join_with(b.key, addr(&server));
    back.plays = false;
    until(
        &mut server,
        &mut [&mut a, &mut back],
        "the return",
        |_, bots| bots[1].snapshots > 5 && bots[0].status(Team::B) == Some(SeatStatus::Here),
    );
    assert_eq!(back.team, Some(Team::B));
    assert_eq!(back.states, [MatchState::Playing]);
    assert!(back.latest.as_ref().unwrap().tick > before);
    assert_eq!(server.match_state(), MatchState::Playing);
    assert_eq!(server.roster().seat(Team::B).status, SeatStatus::Here);

    // Being back, they can still quit, and that forfeits.
    back.client.disconnect();
    until(&mut server, &mut [&mut a], "the forfeit", |_, bots| {
        bots[0].over().is_some()
    });
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), EndReason::Forfeit)));
    drop(b);
}

#[test]
fn a_dropped_player_who_stays_away_forfeits() {
    let (mut server, mut a, b) = quiet_match(300);
    until(&mut server, &mut [&mut a], "the forfeit", |_, bots| {
        bots[0].over().is_some()
    });
    assert!(a.saw_away, "the grace period never showed");
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), EndReason::Forfeit)));
    until(&mut server, &mut [&mut a], "the roster", |_, bots| {
        bots[0].status(Team::B) == Some(SeatStatus::Empty)
    });
    // The seat is free again: a stranger is let in (to a finished match).
    let mut stranger = Bot::join(addr(&server));
    until(
        &mut server,
        &mut [&mut a, &mut stranger],
        "the stranger",
        |_, bots| bots[1].team.is_some(),
    );
    assert_eq!(stranger.refused, None);
    drop(b);
}

#[test]
fn quitting_forfeits_at_once_whatever_the_grace_period() {
    let (mut server, mut a, mut b) = quiet_match(u32::MAX / 2);
    b.client.disconnect();
    until(&mut server, &mut [&mut a], "the forfeit", |_, bots| {
        bots[0].over().is_some()
    });
    assert_eq!(a.over(), Some((Outcome::Won(Team::A), EndReason::Forfeit)));
    assert!(!a.saw_away);
}

#[test]
fn a_restarted_game_takes_its_seat_back_without_waiting_for_the_timeout() {
    // A long timeout, so the frozen connection is still held when its
    // player comes back.
    let net = NetConfig {
        replace_after: Duration::from_millis(500),
        ..NetConfig::default()
    };
    let mut sim = SimConfig::default();
    sim.limits.time_limit = 0.0;
    let config = ServerConfig {
        seed: 1,
        sim,
        rules: MatchRules {
            grace_ticks: u32::MAX / 2,
            ..rules()
        },
        ..ServerConfig::default()
    };
    let net = NetServer::bind((Ipv4Addr::LOCALHOST, 0).into(), net).unwrap();
    let mut server = Server::new(config, NetTransport::new(net, &BOTH));
    let (mut a, mut b) = (Bot::join(addr(&server)), Bot::join(addr(&server)));
    a.plays = false;
    b.plays = false;
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "the start",
        |s, bots| s.sim().tick() > 20 && bots.iter().all(|b| b.snapshots > 10),
    );

    // A second game with a live player's key doesn't push them out.
    let mut twin = Bot::join_with(b.key, addr(&server));
    until(
        &mut server,
        &mut [&mut a, &mut b, &mut twin],
        "the refusal",
        |_, bots| bots[2].refused.is_some(),
    );
    let seen = b.snapshots;
    until(
        &mut server,
        &mut [&mut a, &mut b],
        "more play",
        |_, bots| bots[1].snapshots > seen + 10,
    );

    // `b` freezes. The server hasn't noticed when the game is started
    // again, and lets it straight back in.
    let frozen = Instant::now();
    until(&mut server, &mut [&mut a], "a while", |_, _| {
        frozen.elapsed() > Duration::from_millis(700)
    });
    assert_eq!(a.status(Team::B), Some(SeatStatus::Here));
    let mut back = Bot::join_with(b.key, addr(&server));
    back.plays = false;
    until(
        &mut server,
        &mut [&mut a, &mut back],
        "the return",
        |_, bots| bots[1].snapshots > 5,
    );
    assert_eq!(back.team, Some(Team::B));
    assert_eq!(back.refused, None);
    assert_eq!(back.states, [MatchState::Playing]);
    assert_eq!(server.match_state(), MatchState::Playing);
    // Nobody was ever shown as away, and the old connection ending
    // changes nothing.
    until(&mut server, &mut [&mut a, &mut back], "a while", |_, _| {
        frozen.elapsed() > Duration::from_millis(1500)
    });
    assert!(!a.saw_away);
    assert_eq!(server.roster().seat(Team::B).status, SeatStatus::Here);
    assert_eq!(server.match_state(), MatchState::Playing);
    drop(b);
}
