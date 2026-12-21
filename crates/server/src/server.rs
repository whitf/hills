//! The authoritative server: owns the [`Sim`] and runs the tick loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hills_ai::{Ai, AiConfig};
use hills_proto::{
    ClientMsg, Command, EVENT_HISTORY_TICKS, EndReason, MatchState, PROTOCOL_VERSION, Roster,
    SeatInfo, SeatStatus, ServerMsg, Snapshot, TimedEvent, UnitPath,
};
use hills_sim::{Outcome, PlayerId, Sim, SimConfig, TICK_HZ, Team};

use crate::transport::{Departure, Transport};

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
    /// Hold the match until every human seat has a player and every
    /// player has said they are ready. Off for offline play, which starts
    /// at once.
    pub wait_for_players: bool,
    /// Ticks between the last player being ready and the start.
    pub countdown_ticks: u32,
    /// A player who leaves mid-match loses it. Without this, their units
    /// just stand there.
    pub forfeit_on_leave: bool,
    /// With `forfeit_on_leave`: a player whose connection drops (they
    /// didn't quit) has this many ticks to come back before forfeiting,
    /// counted from the last we heard of them. Play goes on meanwhile.
    /// 0: a drop forfeits at once.
    pub grace_ticks: u32,
    /// A rematch swaps the players' sides (when both are people).
    pub swap_sides: bool,
    /// When a match is over and the players are gone, set up a new one (on
    /// the next seed). For the dedicated server.
    pub recycle: bool,
    /// With `recycle`: how long players may stay after a match ends before
    /// they are disconnected to make room, in ticks. A player's first
    /// request for a rematch starts the wait again, so the other has this
    /// long to answer.
    pub linger_ticks: u32,
}

impl MatchRules {
    /// Offline play: start at once, nobody can leave.
    pub fn offline() -> Self {
        Self {
            wait_for_players: false,
            countdown_ticks: 0,
            forfeit_on_leave: false,
            grace_ticks: 0,
            swap_sides: false,
            recycle: false,
            linger_ticks: 0,
        }
    }

    /// A match between two players over the network: wait for both to be
    /// ready, count down three seconds. A player who quits forfeits; one
    /// who drops out has 30 seconds to come back.
    pub fn networked() -> Self {
        Self {
            wait_for_players: true,
            countdown_ticks: 3 * TICK_HZ,
            forfeit_on_leave: true,
            grace_ticks: 30 * TICK_HZ,
            swap_sides: true,
            recycle: false,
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
    /// The two seats, team A's first.
    seats: [SeatState; 2],
    /// The players have swapped sides (a rematch does that): transport
    /// seat 0 plays team B and seat 1 team A. The transports never hear of
    /// it; [`Server::line`] translates.
    swapped: bool,
    /// One per AI seat, in team order.
    ais: Vec<Ai>,
    /// Players that asked for their units' paths (debug only).
    path_watchers: Vec<PlayerId>,
    /// Events of the last [`EVENT_HISTORY_TICKS`] ticks, oldest first.
    recent_events: Vec<TimedEvent>,
    state: MatchState,
    /// Ticks since the match was decided.
    over_ticks: u32,
    /// Matches set up before this one; each is on the next seed.
    matches_played: u64,
}

/// What the server knows about a seat's player.
#[derive(Clone, Debug, Default)]
struct SeatState {
    /// Its client has said hello and is connected.
    here: bool,
    name: String,
    ready: bool,
    rematch: bool,
    /// It has asked for a rematch since the match ended (and may have
    /// taken that back).
    asked_rematch: bool,
    /// Its player dropped out mid-match and forfeits in this many ticks.
    away_ticks: Option<u32>,
}

fn index(player: PlayerId) -> Option<usize> {
    player.team().map(|team| team.player().0 as usize)
}

impl<T: Transport> Server<T> {
    pub fn new(config: ServerConfig, transport: T) -> Self {
        let sim = Sim::new(config.seed, config.sim.clone());
        let ais = make_ais(&config, sim.seed());
        let state = if config.rules.wait_for_players {
            MatchState::Waiting
        } else {
            MatchState::Playing
        };
        Self {
            config,
            sim,
            transport,
            seats: Default::default(),
            swapped: false,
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
        for (line, msg) in self.transport.poll_incoming() {
            self.handle(self.line(line), msg);
        }
        for (line, how) in self.transport.poll_left() {
            self.on_leave(self.line(line), how);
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

    /// Who is in the match.
    pub fn roster(&self) -> Roster {
        let seat = |team: Team| {
            let state = &self.seats[team.player().0 as usize];
            let status = match (self.config.seat(team), state.here, state.away_ticks) {
                (Seat::Ai(_), ..) => SeatStatus::Ai,
                (_, true, _) => SeatStatus::Here,
                (_, false, Some(ticks_left)) => SeatStatus::Away { ticks_left },
                (_, false, None) => SeatStatus::Empty,
            };
            SeatInfo {
                status,
                name: state.name.clone(),
                ready: state.ready,
                rematch: state.rematch,
            }
        };
        Roster {
            seats: [seat(Team::A), seat(Team::B)],
        }
    }

    /// The transport's seat for a player, and the player on a transport's
    /// seat: the same unless the players have swapped sides.
    fn line(&self, id: PlayerId) -> PlayerId {
        match id.0 {
            0 | 1 if self.swapped => PlayerId(1 - id.0),
            _ => id,
        }
    }

    fn send(&mut self, to: PlayerId, msg: ServerMsg) {
        self.transport.send(self.line(to), msg);
    }

    fn is_here(&self, player: PlayerId) -> bool {
        index(player).is_some_and(|i| self.seats[i].here)
    }

    /// The players whose clients are connected.
    fn present(&self) -> impl Iterator<Item = PlayerId> + use<T> {
        let here = [self.seats[0].here, self.seats[1].here];
        [Team::A, Team::B]
            .into_iter()
            .map(Team::player)
            .filter(move |p| here[p.0 as usize])
    }

    fn send_roster(&mut self) {
        let roster = self.roster();
        for player in self.present() {
            self.send(player, ServerMsg::Roster(roster.clone()));
        }
    }

    /// Moves the match between its stages: waiting for players, counting
    /// down, and tidying up after it ends.
    fn advance_match(&mut self) {
        match self.state {
            MatchState::Waiting => {
                if self.all_humans(|s| s.here) {
                    self.set_state(MatchState::Lobby);
                }
            }
            MatchState::Lobby => {
                if self.all_humans(|s| s.ready) {
                    self.set_state(self.first_state());
                }
            }
            // Counted without telling clients each tick: they count down
            // themselves from the first message.
            MatchState::Starting { ticks } if ticks > 1 => {
                self.state = MatchState::Starting { ticks: ticks - 1 };
            }
            MatchState::Starting { .. } => self.set_state(MatchState::Playing),
            MatchState::Playing => {
                for team in [Team::A, Team::B] {
                    let seat = &mut self.seats[team.player().0 as usize];
                    match seat.away_ticks {
                        Some(0) => {
                            log::info!("{:?} did not come back", team.player());
                            self.forfeit(team.player());
                            break;
                        }
                        Some(ticks) => seat.away_ticks = Some(ticks - 1),
                        None => {}
                    }
                }
            }
            MatchState::Over { .. } => {
                self.over_ticks += 1;
                let rules = &self.config.rules;
                if self.any_human() && self.all_humans(|s| s.here && s.rematch) {
                    self.rematch();
                } else if rules.recycle
                    && (self.present().next().is_none() || self.over_ticks > rules.linger_ticks)
                {
                    self.recycle();
                }
            }
        }
    }

    /// The state a match begins in once everyone is ready.
    fn first_state(&self) -> MatchState {
        match self.config.rules.countdown_ticks {
            0 => MatchState::Playing,
            ticks => MatchState::Starting { ticks },
        }
    }

    fn any_human(&self) -> bool {
        self.config.seats.contains(&Seat::Human)
    }

    /// Whether `f` holds for every seat a person plays.
    fn all_humans(&self, f: impl Fn(&SeatState) -> bool) -> bool {
        [Team::A, Team::B].into_iter().all(|team| {
            *self.config.seat(team) != Seat::Human || f(&self.seats[team.player().0 as usize])
        })
    }

    fn set_state(&mut self, state: MatchState) {
        self.state = state;
        log::info!("match: {state:?}");
        for player in self.present() {
            self.send(player, ServerMsg::Match(state));
        }
    }

    /// A seat's client went away.
    fn on_leave(&mut self, player: PlayerId, how: Departure) {
        let Some(i) = index(player).filter(|&i| self.seats[i].here) else {
            return;
        };
        let name = std::mem::take(&mut self.seats[i].name);
        self.seats[i] = SeatState::default();
        self.path_watchers.retain(|p| *p != player);
        match self.state {
            MatchState::Lobby | MatchState::Starting { .. } => self.set_state(MatchState::Waiting),
            MatchState::Playing if self.config.rules.forfeit_on_leave => {
                // The time they were already silent is part of the grace
                // period: it runs from when they were last heard from.
                let grace = match how {
                    Departure::Left => 0,
                    Departure::Dropped { silent_for } => {
                        let silent = (silent_for.as_secs_f64() * f64::from(TICK_HZ)) as u32;
                        self.config.rules.grace_ticks.saturating_sub(silent)
                    }
                };
                if grace > 0 {
                    log::info!(
                        "{player:?} dropped out and has {} s to come back",
                        grace / TICK_HZ
                    );
                    self.seats[i].away_ticks = Some(grace);
                    self.seats[i].name = name;
                    let line = self.line(player);
                    self.transport.reserve(line, true);
                } else {
                    log::info!("{player:?} left the match");
                    self.forfeit(player);
                }
            }
            _ => {}
        }
        self.send_roster();
    }

    /// Ends the match against `player`, who left it.
    fn forfeit(&mut self, player: PlayerId) {
        // The match may have been decided this very tick.
        let (outcome, reason) = match (self.sim.outcome(), player.team()) {
            (Outcome::Ongoing, Some(team)) => (Outcome::Won(team.opponent()), EndReason::Forfeit),
            (outcome, _) => (outcome, self.end_reason()),
        };
        log::info!("{player:?} forfeits");
        self.stop_waiting_for_the_away();
        self.over_ticks = 0;
        self.set_state(MatchState::Over { outcome, reason });
        self.send_roster();
    }

    /// Why the sim's match ended.
    fn end_reason(&self) -> EndReason {
        if self.sim.timed_out() {
            EndReason::TimeUp
        } else {
            EndReason::WipedOut
        }
    }

    /// Players who dropped out are no longer expected back.
    fn stop_waiting_for_the_away(&mut self) {
        for i in 0..2 {
            if self.seats[i].away_ticks.take().is_some() {
                self.seats[i].name.clear();
            }
            self.transport.reserve(PlayerId(i as u8), false);
        }
    }

    /// A fresh sim on the next seed. Nobody is ready any more.
    fn set_up_match(&mut self) {
        self.matches_played += 1;
        let seed = self.config.seed.wrapping_add(self.matches_played);
        log::info!("new match on seed {seed}");
        self.sim = Sim::new(seed, self.config.sim.clone());
        self.ais = make_ais(&self.config, seed);
        self.path_watchers.clear();
        self.recent_events.clear();
        self.over_ticks = 0;
        self.stop_waiting_for_the_away();
        for seat in &mut self.seats {
            seat.ready = false;
            seat.rematch = false;
            seat.asked_rematch = false;
        }
    }

    /// Tells everyone about the match just set up, in `state`.
    fn announce_match(&mut self, state: MatchState) {
        self.state = state;
        log::info!("match: {state:?}");
        for player in self.present() {
            self.welcome(player);
        }
        self.send_roster();
    }

    /// The players asked for another match: the next seed, sides swapped.
    fn rematch(&mut self) {
        let both_human = self.config.seats.iter().all(|s| *s == Seat::Human);
        if self.config.rules.swap_sides && both_human {
            self.swapped = !self.swapped;
            self.seats.swap(0, 1);
        }
        self.set_up_match();
        self.announce_match(self.first_state());
    }

    /// Sends the remaining players away and sets up a fresh match.
    fn recycle(&mut self) {
        for player in self.present().collect::<Vec<_>>() {
            self.send(
                player,
                ServerMsg::Refused {
                    reason: "the match is over; join again for a new one".into(),
                },
            );
            let line = self.line(player);
            self.transport.close(line);
        }
        self.seats = Default::default();
        self.swapped = false;
        self.set_up_match();
        self.state = MatchState::Waiting;
    }

    /// Tells a player about the match: who they are, the map, where the
    /// match stands.
    fn welcome(&mut self, player: PlayerId) {
        let Some(team) = player.team() else { return };
        self.send(
            player,
            ServerMsg::Welcome {
                player,
                team,
                map_seed: self.sim.seed(),
                map_hash: self.sim.map().content_hash(),
                config: Box::new(self.sim.config().clone()),
            },
        );
        self.send(player, ServerMsg::Match(self.state));
        if !matches!(self.state, MatchState::Playing | MatchState::Over { .. }) {
            // Nothing moves yet, so no snapshots flow: show the field once.
            self.send(player, ServerMsg::Snapshot(Snapshot::from_sim(&self.sim)));
        }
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
            self.stop_waiting_for_the_away();
            self.set_state(MatchState::Over {
                outcome: self.sim.outcome(),
                reason: self.end_reason(),
            });
            self.send_roster();
        }
        let mut snapshot = Snapshot::from_sim(&self.sim);
        // Each snapshot repeats the last few ticks' events, so they survive
        // lost packets.
        let oldest = snapshot.tick.saturating_sub(EVENT_HISTORY_TICKS - 1);
        self.recent_events.retain(|e| e.tick >= oldest);
        self.recent_events.extend_from_slice(&snapshot.events);
        snapshot.events.clone_from(&self.recent_events);
        for player in self.present() {
            self.send(player, ServerMsg::Snapshot(snapshot.clone()));
        }
        for player in self.path_watchers.clone() {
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
            self.send(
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
                    self.send(
                        player,
                        ServerMsg::Refused {
                            reason: format!(
                                "{which} (protocol {protocol_version}, server \
                                 {PROTOCOL_VERSION})"
                            ),
                        },
                    );
                    let line = self.line(player);
                    self.transport.close(line);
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
                let i = team.player().0 as usize;
                if self.seats[i].here {
                    log::debug!("{player:?} said hello twice");
                } else if self.seats[i].away_ticks.take().is_some() {
                    log::info!("{player:?} ({name}) is back");
                    let line = self.line(player);
                    self.transport.reserve(line, false);
                } else {
                    log::info!("{player:?} ({name}) joined as team {team:?}");
                }
                self.seats[i].here = true;
                self.seats[i].name = name;
                self.welcome(player);
                self.send_roster();
            }
            _ if !self.is_here(player) => {
                log::debug!("{player:?} sent a message before hello; dropped");
            }
            ClientMsg::Ready(ready) => {
                if !matches!(
                    self.state,
                    MatchState::Waiting | MatchState::Lobby | MatchState::Starting { .. }
                ) {
                    return;
                }
                let Some(i) = index(player) else { return };
                self.seats[i].ready = ready;
                if !ready && matches!(self.state, MatchState::Starting { .. }) {
                    self.set_state(MatchState::Lobby);
                }
                self.send_roster();
            }
            ClientMsg::Reroll => {
                let before = matches!(self.state, MatchState::Waiting | MatchState::Lobby);
                if !before || player != Team::A.player() {
                    log::debug!("{player:?} may not draw another map now; ignored");
                    return;
                }
                log::info!("{player:?} asked for another map");
                self.set_up_match();
                self.announce_match(self.state);
            }
            ClientMsg::Rematch(rematch) => {
                if !matches!(self.state, MatchState::Over { .. }) {
                    return;
                }
                let Some(i) = index(player) else { return };
                self.seats[i].rematch = rematch;
                // The other player gets the full linger time to answer.
                // Once per player and match, so nobody can hold a
                // dedicated server by asking over and over.
                if rematch && !std::mem::replace(&mut self.seats[i].asked_rematch, true) {
                    self.over_ticks = 0;
                }
                self.send_roster();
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
                self.ais = make_ais(&self.config, self.sim.seed());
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

/// Fresh AIs for the config's AI seats, seeded from the match's seed (the
/// same seed for both, so mirrored AI battles are fair).
fn make_ais(config: &ServerConfig, seed: u64) -> Vec<Ai> {
    [Team::A, Team::B]
        .into_iter()
        .filter_map(|team| match config.seat(team) {
            Seat::Ai(ai) => Some(Ai::new(team, seed, ai.clone())),
            Seat::Human => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::LocalTransport;

    #[test]
    fn each_match_seeds_its_ai_anew() {
        let config = ServerConfig {
            seed: 5,
            seats: [Seat::Human, Seat::Ai(AiConfig::default())],
            ..ServerConfig::default()
        };
        let (transport, _conns) = LocalTransport::new(&[PlayerId(0)]);
        let mut server = Server::new(config, transport);
        assert_eq!((server.sim.seed(), server.ais[0].seed()), (5, 5));
        // A rematch or another map is the next seed, for the AI too.
        server.set_up_match();
        assert_eq!((server.sim.seed(), server.ais[0].seed()), (6, 6));
    }
}
