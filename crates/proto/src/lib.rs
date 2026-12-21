//! `hills-proto`: the wire contract between client and server.
//!
//! Contains only plain data types (client commands, server snapshots, lobby
//! messages) and their encoding. No game logic and no transport code lives
//! here; the same types travel over an in-process channel (offline / listen
//! server) or a UDP connection (remote server).
//!
//! Every message has a byte form (`encode` / `decode`, in [`wire`]) for
//! UDP. Snapshots are rounded on the wire to stay within one packet.
//!
//! See `docs/ARCHITECTURE.md` § Networking.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

pub mod wire;

pub use hills_sim::Command;
use hills_sim::{Event, OrderKind, Outcome, PlayerId, ProjectileId, Sim, SimConfig, Team, UnitId};
pub use wire::DecodeError;

/// Bumped whenever a message layout changes; client and server must match.
pub const PROTOCOL_VERSION: u32 = 7;

/// How a [`ServerMsg::Refused`] reason begins when every seat is taken. A
/// client that was in the match a moment ago may try again: its old
/// connection may not have timed out yet.
pub const MATCH_FULL: &str = "the match is full";

/// How many ticks of events each snapshot carries: its own and the ones
/// before it, so an event survives the loss of up to three snapshots in a
/// row.
pub const EVENT_HISTORY_TICKS: u32 = 4;

/// Client → server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ClientMsg {
    /// First message on a connection. Its layout must never change: the
    /// server has to be able to read any version's hello to refuse it
    /// with a reason.
    Hello {
        protocol_version: u32,
        name: String,
    },
    Command(Command),
    /// Live tuning: replace the sim's config (its terrain section is
    /// ignored). Only honored when the server allows debug messages, which
    /// the embedded offline server does and the dedicated server doesn't.
    DebugSetConfig(Box<SimConfig>),
    /// Start the match over. Debug only, like `DebugSetConfig`.
    DebugRestart,
    /// Turn [`ServerMsg::DebugPaths`] on or off for this player. Debug only.
    DebugShowPaths(bool),
    /// Before the match: I'm ready (or not, after all). The countdown runs
    /// once every player is.
    Ready(bool),
    /// Before the match: draw another map. Only the blue player may; it
    /// answers with a new [`ServerMsg::Welcome`] and nobody is ready any
    /// more.
    Reroll,
    /// After the match: I'd play another (or not, after all). When every
    /// player would, the next match is set up; see [`ServerMsg::Welcome`].
    Rematch(bool),
}

/// Server → client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ServerMsg {
    /// Reply to [`ClientMsg::Hello`], and sent again whenever a new match
    /// is set up (a re-rolled map, a rematch): everything from the match
    /// before is void, and `player` and `team` may have changed, since a
    /// rematch swaps sides. The client regenerates the map with
    /// [`hills_sim::Map::generate`] from `map_seed` and the terrain and map
    /// sections of `config`, and must get `map_hash`
    /// ([`hills_sim::Map::content_hash`]); a mismatch is fatal.
    Welcome {
        player: PlayerId,
        team: Team,
        map_seed: u64,
        map_hash: u64,
        /// The match's tuning: the map's inputs, and client-side readouts
        /// (damage multiplier on hover, the tuning panel).
        config: Box<SimConfig>,
    },
    Snapshot(Snapshot),
    /// The server won't let this client play (wrong version, match full).
    /// The connection closes right after. `reason` is a sentence for the
    /// player.
    Refused {
        reason: String,
    },
    /// Where the match stands. Sent after the welcome and on every change.
    Match(MatchState),
    /// Who is in the match. Sent after the welcome and on every change.
    Roster(Roster),
    /// The paths this player's units are following, sent after each
    /// snapshot to players that asked with [`ClientMsg::DebugShowPaths`].
    DebugPaths {
        tick: u32,
        paths: Vec<UnitPath>,
    },
}

/// The stages of a match, as the server runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchState {
    /// A seat is still empty. Nothing moves.
    Waiting,
    /// Everyone is here, but not everyone is ready. Nothing moves.
    Lobby,
    /// Everyone is ready; the match starts in this many ticks.
    Starting {
        ticks: u32,
    },
    Playing,
    /// Decided. After a forfeit `outcome` is the server's ruling;
    /// otherwise it is the sim's outcome.
    Over {
        outcome: Outcome,
        reason: EndReason,
    },
}

/// Why a match ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EndReason {
    /// A side lost its last unit (or both did at once).
    WipedOut,
    /// Time ran out; the side with more total HP won.
    TimeUp,
    /// The loser left, or dropped out and didn't come back in time.
    Forfeit,
}

/// The two seats, team A's first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    pub seats: [SeatInfo; 2],
}

impl Roster {
    pub fn seat(&self, team: Team) -> &SeatInfo {
        &self.seats[team.player().0 as usize]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatInfo {
    pub status: SeatStatus,
    /// The name its player gave. Empty for an empty or AI seat.
    pub name: String,
    /// Before the match: ready to start.
    pub ready: bool,
    /// After the match: would play another.
    pub rematch: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeatStatus {
    /// Nobody has it.
    #[default]
    Empty,
    /// Its player is connected.
    Here,
    /// Its player dropped out mid-match and forfeits unless back within
    /// this many ticks (as of this message; count down from it).
    Away { ticks_left: u32 },
    /// The server's AI plays it.
    Ai,
}

/// Where one unit is headed: its remaining waypoints, next one first, ending
/// at its goal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitPath {
    pub unit: UnitId,
    pub waypoints: Vec<Vec2>,
}

/// The visible state of the match after a tick. Complete in itself: a
/// client that misses snapshots is never wrong about the state.
///
/// Its byte form is rounded (see [`wire`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "wire::WireSnapshot", into = "wire::WireSnapshot")]
pub struct Snapshot {
    pub tick: u32,
    pub units: Vec<UnitSnapshot>,
    pub projectiles: Vec<ProjectileSnapshot>,
    /// What happened in the last [`EVENT_HISTORY_TICKS`] ticks, oldest
    /// first. Events repeat from one snapshot to the next; a client acts
    /// on each tick's events once.
    pub events: Vec<TimedEvent>,
    pub outcome: Outcome,
    /// Ticks left on the match clock, if there is a time limit.
    pub ticks_left: Option<u32>,
}

/// An event and the tick it happened in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedEvent {
    pub tick: u32,
    pub event: Event,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnitSnapshot {
    pub id: UnitId,
    pub owner: PlayerId,
    /// Ground-plane position `(x, z)`.
    pub pos: Vec2,
    /// See [`hills_sim::Unit::facing`].
    pub facing: f32,
    pub hp: f32,
    pub order: OrderKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectileSnapshot {
    pub id: ProjectileId,
    pub owner: PlayerId,
    pub pos: Vec3,
    /// Where it will land.
    pub aim: Vec3,
}

impl ClientMsg {
    pub fn encode(&self) -> Vec<u8> {
        wire::encode(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        wire::decode(bytes)
    }
}

impl ServerMsg {
    pub fn encode(&self) -> Vec<u8> {
        wire::encode(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        wire::decode(bytes)
    }
}

impl Snapshot {
    /// A snapshot of an ongoing match with nothing in it.
    pub fn empty(tick: u32) -> Self {
        Self {
            tick,
            units: Vec::new(),
            projectiles: Vec::new(),
            events: Vec::new(),
            outcome: Outcome::Ongoing,
            ticks_left: None,
        }
    }

    /// The sim's state with this tick's events only; the server adds the
    /// earlier ticks' events.
    pub fn from_sim(sim: &Sim) -> Self {
        let tick = sim.tick();
        Self {
            tick,
            units: sim
                .units()
                .iter()
                .map(|u| UnitSnapshot {
                    id: u.id,
                    owner: u.owner,
                    pos: u.pos,
                    facing: u.facing,
                    hp: u.hp,
                    order: u.order.kind(),
                })
                .collect(),
            projectiles: sim
                .projectiles()
                .iter()
                .map(|p| ProjectileSnapshot {
                    id: p.id,
                    owner: p.owner,
                    pos: p.pos,
                    aim: p.aim,
                })
                .collect(),
            events: sim
                .events()
                .iter()
                .map(|&event| TimedEvent { tick, event })
                .collect(),
            outcome: sim.outcome(),
            ticks_left: sim.ticks_left(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_mirrors_sim() {
        let mut sim = Sim::new_deathmatch(3);
        sim.step();
        let snap = Snapshot::from_sim(&sim);
        assert_eq!(snap.tick, 1);
        assert_eq!(snap.units.len(), sim.units().len());
        for (s, u) in snap.units.iter().zip(sim.units()) {
            assert_eq!(
                (s.id, s.owner, s.pos, s.facing, s.hp, s.order),
                (u.id, u.owner, u.pos, u.facing, u.hp, u.order.kind())
            );
        }
        assert_eq!(snap.outcome, Outcome::Ongoing);
    }
}
