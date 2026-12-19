//! The authoritative server: owns the [`Sim`] and runs the tick loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hills_proto::{ClientMsg, Command, PROTOCOL_VERSION, ServerMsg, Snapshot};
use hills_sim::{PlayerId, Sim, SimConfig, TICK_HZ};

use crate::transport::Transport;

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
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            seed: 0,
            sim: SimConfig::default(),
            max_catch_up_ticks: 5,
            allow_debug: false,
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
}

impl<T: Transport> Server<T> {
    pub fn new(config: ServerConfig, transport: T) -> Self {
        let sim = Sim::new(config.seed, config.sim.clone());
        Self {
            config,
            sim,
            transport,
            clients: Vec::new(),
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

    /// One tick's work: handle messages, step the sim, send snapshots.
    pub fn tick(&mut self) {
        for (player, msg) in self.transport.poll_incoming() {
            self.handle(player, msg);
        }
        self.sim.step();
        let snapshot = Snapshot::from_sim(&self.sim);
        for &player in &self.clients {
            self.transport
                .send(player, ServerMsg::Snapshot(snapshot.clone()));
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
                        terrain_seed: self.sim.seed(),
                        terrain_params: self.sim.config().terrain.clone(),
                        terrain_hash: self.sim.terrain().content_hash(),
                        config: Box::new(self.sim.config().clone()),
                    },
                );
            }
            _ if !self.clients.contains(&player) => {
                log::debug!("{player:?} sent a message before hello; dropped");
            }
            ClientMsg::Command(command) => self.sim.apply(player, &command),
            ClientMsg::DebugSetConfig(_) | ClientMsg::DebugRestart if !self.config.allow_debug => {
                log::warn!("{player:?} sent a debug message, but debug is off; ignored");
            }
            ClientMsg::DebugSetConfig(config) => match self.sim.set_config(*config) {
                Ok(()) => log::info!("{player:?} changed the tuning"),
                Err(e) => log::warn!("{player:?} sent invalid tuning: {e}"),
            },
            ClientMsg::DebugRestart => {
                log::info!("{player:?} restarted the match");
                self.sim.restart();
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
