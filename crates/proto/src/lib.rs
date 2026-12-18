//! `hills-proto`: the wire contract between client and server.
//!
//! Contains only plain data types (client commands, server snapshots, lobby
//! messages) and their encoding. No game logic and no transport code lives
//! here; the same types travel over an in-process channel (offline / listen
//! server) or a UDP connection (remote server).
//!
//! M1 defines the types only. Encoding (`postcard`) arrives with UDP in M4.
//!
//! See `docs/ARCHITECTURE.md` § Networking.

use glam::Vec2;
use serde::{Deserialize, Serialize};

pub use hills_sim::Command;
use hills_sim::{PlayerId, Sim, Team, TerrainParams, UnitId};

/// Bumped whenever a message layout changes; client and server must match.
pub const PROTOCOL_VERSION: u32 = 1;

/// Client → server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ClientMsg {
    /// First message on a connection.
    Hello {
        protocol_version: u32,
        name: String,
    },
    Command(Command),
}

/// Server → client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ServerMsg {
    /// Reply to [`ClientMsg::Hello`]. The client regenerates the terrain from
    /// `terrain_seed` and `terrain_params` and must get `terrain_hash`
    /// ([`hills_sim::Terrain::content_hash`]); in M1 a mismatch is fatal.
    Welcome {
        player: PlayerId,
        team: Team,
        terrain_seed: u64,
        terrain_params: TerrainParams,
        terrain_hash: u64,
    },
    Snapshot(Snapshot),
}

/// The visible state of the match after a tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub tick: u32,
    pub units: Vec<UnitSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitSnapshot {
    pub id: UnitId,
    pub owner: PlayerId,
    /// Ground-plane position `(x, z)`.
    pub pos: Vec2,
    /// See [`hills_sim::Unit::facing`].
    pub facing: f32,
}

impl Snapshot {
    pub fn from_sim(sim: &Sim) -> Self {
        Self {
            tick: sim.tick(),
            units: sim
                .units()
                .iter()
                .map(|u| UnitSnapshot {
                    id: u.id,
                    owner: u.owner,
                    pos: u.pos,
                    facing: u.facing,
                })
                .collect(),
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
                (s.id, s.owner, s.pos, s.facing),
                (u.id, u.owner, u.pos, u.facing)
            );
        }
    }
}
