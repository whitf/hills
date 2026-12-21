//! The authoritative server: owns the [`Sim`] and runs the tick loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hills_ai::{Ai, AiConfig};
use hills_proto::{
    ClientMsg, Command, EVENT_HISTORY_TICKS, PROTOCOL_VERSION, ServerMsg, Snapshot, TimedEvent,
    UnitPath,
};
use hills_sim::{PlayerId, Sim, SimConfig, TICK_HZ, Team};

use crate::transport::Transport;

/// Who plays a team.
#[derive(Clone, Debug, PartialEq)]
pub enum Seat {
    /// A client connects and plays it (or nobody does).
    Human,
    /// The server's built-in AI plays it. A client can't join this seat.
    Ai(AiConfig),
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
}

impl<T: Transport> Server<T> {
    pub fn new(config: ServerConfig, transport: T) -> Self {
        let sim = Sim::new(config.seed, config.sim.clone());
        let ais = make_ais(&config);
        Self {
            config,
            sim,
            transport,
            clients: Vec::new(),
            ais,
            path_watchers: Vec::new(),
            recent_events: Vec::new(),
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
                         we speak v{PROTOCOL_VERSION}; ignored"
                    );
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
