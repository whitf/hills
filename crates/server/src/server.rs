//! The authoritative server: owns the [`Sim`] and runs the tick loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hills_ai::{Ai, AiConfig};
use hills_proto::{
    ClientMsg, Command, EVENT_HISTORY_TICKS, MatchState, PROTOCOL_VERSION, ServerMsg, Snapshot,
    TimedEvent, UnitPath,
};
use hills_sim::{Outcome, PlayerId, Sim, SimConfig, TICK_HZ, Team};

use crate::transport::Transport;

/// Who plays a team.
#[derive(Clone, Debug, PartialEq)]
pub enum Seat {
    /// A client connects and plays it (or nobody does).
    Human,
    /// The server's built-in AI plays it. A client can't join this seat.
    Ai(AiConfig),
}

/// How a match starts, and what happens when players leave. Everything
/// about disconnects that is a rule (and not plumbing) is here; how long a
/// silent connection counts as alive is `hills_net::NetConfig::timeout`.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchRules {
    /// Hold the match until every human seat has a player. Off for offline
    /// play, which starts at once.
    pub wait_for_players: bool,
    /// Ticks between the last player arriving and the start.
    pub countdown_ticks: u32,
    /// A player who leaves mid-match loses it. Without this, their units
    /// just stand there.
    pub forfeit_on_leave: bool,
    /// When a match is over and the players are gone, set up a new one (on
    /// the next seed). For the dedicated server.
    pub rematch: bool,
    /// With `rematch`: how long players may stay after a match ends before
    /// they are disconnected to make room, in ticks.
    pub linger_ticks: u32,
}

impl MatchRules {
    /// Offline play: start at once, nobody can leave.
    pub fn offline() -> Self {
        Self {
            wait_for_players: false,
            countdown_ticks: 0,
            forfeit_on_leave: false,
            rematch: false,
            linger_ticks: 0,
        }
    }

    /// A match between two players over the network: wait for both, count
    /// down three seconds, and a player who leaves forfeits.
    pub fn networked() -> Self {
        Self {
            wait_for_players: true,
            countdown_ticks: 3 * TICK_HZ,
            forfeit_on_leave: true,
            rematch: false,
            linger_ticks: 30 * TICK_HZ,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// Seeds the match: terrain, spawns and the sim's RNG.
    pub seed: u64,
    pub sim: SimConfig,
    /// When the loop falls behind, it runs at most this many ticks back to
    /// back before giving up on the missed time.
    pub max_catch_up_ticks: u32,
    /// Honor debug messages (live tuning, restart). On for the embedded
    /// offline server, off for the dedicated server.
    pub allow_debug: bool,
    /// Who plays team A and team B.
    pub seats: [Seat; 2],
    pub rules: MatchRules,
}

impl ServerConfig {
    /// The seat of `team`.
    pub fn seat(&self, team: Team) -> &Seat {
        &self.seats[team.player().0 as usize]
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            seed: 0,
            sim: SimConfig::default(),
            max_catch_up_ticks: 5,
            allow_debug: false,
            seats: [Seat::Human, Seat::Human],
            rules: MatchRules::offline(),
        }
    }
}

/// Timing of a [`Server::run`] call.
#[derive(Clone, Copy, Debug)]
pub struct RunStats {
    pub ticks: u64,
    pub elapsed: Duration,
}

impl RunStats {
    /// Achieved ticks per second.
    pub fn tick_rate(&self) -> f64 {
        self.ticks as f64 / self.elapsed.as_secs_f64().max(f64::EPSILON)
    }
}

pub struct Server<T: Transport> {
    config: ServerConfig,
    sim: Sim,
    transport: T,
    /// Seats that completed the handshake, in handshake order.
    clients: Vec<PlayerId>,
    /// One per AI seat, in team order.
    ais: Vec<Ai>,
    /// Players that asked for their units' paths (debug only).
    path_watchers: Vec<PlayerId>,
    /// Events of the last [`EVENT_HISTORY_TICKS`] ticks, oldest first.
    recent_events: Vec<TimedEvent>,
    state: MatchState,
    /// Ticks since the match was decided.
    over_ticks: u32,
    /// Matches played before this one; each is on the next seed.
    matches_played: u64,
}

impl<T: Transport> Server<T> {
    pub fn new(config: ServerConfig, transport: T) -> Self {
        let sim = Sim::new(config.seed, config.sim.clone());
        let ais = make_ais(&config);
        let state = if config.rules.wait_for_players {
            MatchState::Waiting
        } else {
            MatchState::Playing
        };
        Self {
            config,
            sim,
            transport,
            clients: Vec::new(),
            ais,
            path_watchers: Vec::new(),
            recent_events: Vec::new(),
            state,
            over_ticks: 0,
            matches_played: 0,
        }
    }

    pub fn sim(&self) -> &Sim {
        &self.sim
    }

    /// Applies a command as `player`, with the same validation as one that
    /// arrived over the transport. For tools and tests (the `--battle` flag).
    pub fn apply_as(&mut self, player: PlayerId, command: &Command) {
        self.sim.apply(player, command);
    }

    /// One tick's work: handle messages, let AI seats think, step the sim,
    /// send snapshots.
    ///
    /// AI commands go through [`Sim::apply`], the same validation as a
    /// client's.
    pub fn tick(&mut self) {
        for (player, msg) in self.transport.poll_incoming() {
            self.handle(player, msg);
        }
        for player in self.transport.poll_left() {
            self.on_leave(player);
        }
        self.advance_match();
        if matches!(self.state, MatchState::Playing | MatchState::Over { .. }) {
            self.step_sim();
        }
        self.transport.flush();
    }

    /// The server's connections, for asking a network transport its
    /// address.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Where the match stands.
    pub fn match_state(&self) -> MatchState {
        self.state
    }

    /// Moves the match between its stages: waiting for players, counting
    /// down, and tidying up after it ends.
    fn advance_match(&mut self) {
        match self.state {
            MatchState::Waiting => {
                if self.everyone_is_here() {
                    self.set_state(match self.config.rules.countdown_ticks {
                        0 => MatchState::Playing,
                        ticks => MatchState::Starting { ticks },
                    });
                }
            }
            // Counted without telling clients each tick: they count down
            // themselves from the first message.
            MatchState::Starting { ticks } if ticks > 1 => {
                self.state = MatchState::Starting { ticks: ticks - 1 };
            }
            MatchState::Starting { .. } => self.set_state(MatchState::Playing),
            MatchState::Playing => {}
            MatchState::Over { .. } => {
                self.over_ticks += 1;
                let rules = &self.config.rules;
                if rules.rematch
                    && (self.clients.is_empty() || self.over_ticks > rules.linger_ticks)
                {
                    self.next_match();
                }
            }
        }
    }

    /// Every human seat has said hello.
    fn everyone_is_here(&self) -> bool {
        [Team::A, Team::B].into_iter().all(|team| {
            *self.config.seat(team) != Seat::Human || self.clients.contains(&team.player())
        })
    }

    fn set_state(&mut self, state: MatchState) {
        self.state = state;
        log::info!("match: {state:?}");
        for &player in &self.clients {
            self.transport.send(player, ServerMsg::Match(state));
        }
    }

    /// A seat's client went away.
    fn on_leave(&mut self, player: PlayerId) {
        if !self.clients.contains(&player) {
            return;
        }
        self.clients.retain(|p| *p != player);
        self.path_watchers.retain(|p| *p != player);
        match self.state {
            MatchState::Starting { .. } => self.set_state(MatchState::Waiting),
            MatchState::Playing if self.config.rules.forfeit_on_leave => {
                // The match may have been decided this very tick.
                let outcome = match (self.sim.outcome(), player.team()) {
                    (Outcome::Ongoing, Some(team)) => Outcome::Won(team.opponent()),
                    (outcome, _) => outcome,
                };
                log::info!("{player:?} left the match and forfeits");
                self.over_ticks = 0;
                self.set_state(MatchState::Over {
                    outcome,
                    forfeit: self.sim.outcome() == Outcome::Ongoing,
                });
            }
            _ => {}
        }
    }

    /// Sends the remaining players away and sets up a fresh match on the
    /// next seed.
    fn next_match(&mut self) {
        for player in std::mem::take(&mut self.clients) {
            self.transport.send(
                player,
                ServerMsg::Refused {
                    reason: "the match is over; join again for a new one".into(),
                },
            );
            self.transport.close(player);
        }
        self.matches_played += 1;
        let seed = self.config.seed.wrapping_add(self.matches_played);
        log::info!("new match on seed {seed}");
        self.sim = Sim::new(seed, self.config.sim.clone());
        self.ais = make_ais(&self.config);
        self.path_watchers.clear();
        self.recent_events.clear();
        self.over_ticks = 0;
        self.state = MatchState::Waiting;
    }

    /// One tick of play: AI seats think, the sim steps, snapshots go out.
    fn step_sim(&mut self) {
        // Every AI thinks about the same state before any of their commands
        // apply, so neither sees the other's fresh orders (that would break
        // mirror fairness).
        let mut ai_commands = Vec::new();
        for ai in &mut self.ais {
            if ai.due(self.sim.tick()) {
                ai_commands.push((ai.team().player(), ai.think(&self.sim)));
            }
        }
        for (player, commands) in ai_commands {
            for command in &commands {
                self.sim.apply(player, command);
            }
        }
        self.sim.step();
        if self.state == MatchState::Playing && self.sim.outcome() != Outcome::Ongoing {
            self.over_ticks = 0;
            self.set_state(MatchState::Over {
                outcome: self.sim.outcome(),
                forfeit: false,
            });
        }
        let mut snapshot = Snapshot::from_sim(&self.sim);
        // Each snapshot repeats the last few ticks' events, so they survive
        // lost packets.
        let oldest = snapshot.tick.saturating_sub(EVENT_HISTORY_TICKS - 1);
        self.recent_events.retain(|e| e.tick >= oldest);
        self.recent_events.extend_from_slice(&snapshot.events);
        snapshot.events.clone_from(&self.recent_events);
        for &player in &self.clients {
            self.transport
                .send(player, ServerMsg::Snapshot(snapshot.clone()));
        }
        for &player in &self.path_watchers {
            let paths = self
                .sim
                .units()
                .iter()
                .filter(|u| u.owner == player && !u.path.is_empty())
                .map(|u| UnitPath {
                    unit: u.id,
                    waypoints: u.path.clone(),
                })
                .collect();
            self.transport.send(
                player,
                ServerMsg::DebugPaths {
                    tick: self.sim.tick(),
                    paths,
                },
            );
        }
    }

    fn handle(&mut self, player: PlayerId, msg: ClientMsg) {
        match msg {
            ClientMsg::Hello {
                protocol_version,
                name,
            } => {
                if protocol_version != PROTOCOL_VERSION {
                    log::warn!(
                        "{player:?} ({name}) speaks protocol v{protocol_version}, \
                         we speak v{PROTOCOL_VERSION}; refused"
                    );
                    let which = if protocol_version < PROTOCOL_VERSION {
                        "your game is older than the server"
                    } else {
                        "your game is newer than the server"
                    };
                    self.transport.send(
                        player,
                        ServerMsg::Refused {
                            reason: format!(
                                "{which} (protocol {protocol_version}, server \
                                 {PROTOCOL_VERSION})"
                            ),
                        },
                    );
                    self.transport.close(player);
                    return;
                }
                let Some(team) = player.team() else {
                    log::warn!("{player:?} ({name}) has no team; ignored");
                    return;
                };
                if *self.config.seat(team) != Seat::Human {
                    log::warn!("{player:?} ({name}) asked for team {team:?}, an AI seat; ignored");
                    return;
                }
                if self.clients.contains(&player) {
                    log::debug!("{player:?} said hello twice");
                } else {
                    log::info!("{player:?} ({name}) joined as team {team:?}");
                    self.clients.push(player);
                }
                self.transport.send(
                    player,
                    ServerMsg::Welcome {
                        player,
                        team,
                        map_seed: self.sim.seed(),
                        map_hash: self.sim.map().content_hash(),
                        config: Box::new(self.sim.config().clone()),
                    },
                );
                self.transport.send(player, ServerMsg::Match(self.state));
                if matches!(
                    self.state,
                    MatchState::Waiting | MatchState::Starting { .. }
                ) {
                    // Nothing moves yet, so no snapshots flow: show the
                    // newcomer the field once.
                    self.transport
                        .send(player, ServerMsg::Snapshot(Snapshot::from_sim(&self.sim)));
                }
            }
            _ if !self.clients.contains(&player) => {
                log::debug!("{player:?} sent a message before hello; dropped");
            }
            ClientMsg::Command(command) => self.sim.apply(player, &command),
            ClientMsg::DebugSetConfig(_)
            | ClientMsg::DebugRestart
            | ClientMsg::DebugShowPaths(_)
                if !self.config.allow_debug =>
            {
                log::warn!("{player:?} sent a debug message, but debug is off; ignored");
            }
            ClientMsg::DebugSetConfig(config) => match self.sim.set_config(*config) {
                Ok(()) => log::info!("{player:?} changed the tuning"),
                Err(e) => log::warn!("{player:?} sent invalid tuning: {e}"),
            },
            ClientMsg::DebugRestart => {
                log::info!("{player:?} restarted the match");
                self.sim.restart();
                self.ais = make_ais(&self.config);
                if matches!(self.state, MatchState::Over { .. }) {
                    self.set_state(MatchState::Playing);
                }
            }
            ClientMsg::DebugShowPaths(on) => {
                self.path_watchers.retain(|p| *p != player);
                if on {
                    self.path_watchers.push(player);
                }
            }
        }
    }

    /// Runs [`tick`](Self::tick) at [`TICK_HZ`] until `shutdown` is set or
    /// `max_ticks` ticks have run.
    ///
    /// Sleeps until each 50 ms deadline. If it falls behind, it catches up
    /// by running due ticks back to back, at most
    /// [`ServerConfig::max_catch_up_ticks`]; beyond that it drops the missed
    /// time and restarts the schedule from now, so it can't spiral.
    pub fn run(&mut self, shutdown: &AtomicBool, max_ticks: Option<u64>) -> RunStats {
        let period = Duration::from_secs(1) / TICK_HZ;
        let start = Instant::now();
        let mut next = start;
        let mut ticks = 0u64;
        let done = |ticks| max_ticks.is_some_and(|m| ticks >= m);
        while !shutdown.load(Ordering::Relaxed) && !done(ticks) {
            let now = Instant::now();
            if now < next {
                std::thread::sleep(next - now);
                continue;
            }
            let due = ((now - next).as_nanos() / period.as_nanos()) as u64 + 1;
            let max = self.config.max_catch_up_ticks.max(1) as u64;
            let run = if due > max {
                log::warn!("server is {due} ticks behind; skipping {} ticks", due - max);
                next = now + period;
                max
            } else {
                if due > 1 {
                    log::warn!("server is {due} ticks behind; catching up");
                }
                next += period * due as u32;
                due
            };
            for _ in 0..run {
                if done(ticks) {
                    break;
                }
                self.tick();
                ticks += 1;
            }
        }
        RunStats {
            ticks,
            elapsed: start.elapsed(),
        }
    }
}

/// Fresh AIs for the config's AI seats, seeded from the match seed (the same
/// seed for both, so mirrored AI battles are fair).
fn make_ais(config: &ServerConfig) -> Vec<Ai> {
    [Team::A, Team::B]
        .into_iter()
        .filter_map(|team| match config.seat(team) {
            Seat::Ai(ai) => Some(Ai::new(team, config.seed, ai.clone())),
            Seat::Human => None,
        })
        .collect()
}
