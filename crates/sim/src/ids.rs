//! Identifiers for units, players and teams.

use serde::{Deserialize, Serialize};

/// A unit handle: a slot index plus a generation.
///
/// The generation lets a slot be reused (after a unit dies, from M2) without
/// an old id silently addressing the new occupant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnitId {
    pub index: u32,
    pub generation: u32,
}

impl UnitId {
    pub const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }
}

/// A seat in the match. In deathmatch, player 0 is [`Team::A`] and player 1
/// is [`Team::B`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlayerId(pub u8);

impl PlayerId {
    /// The team this player controls in deathmatch, or `None` for a player
    /// id outside the two seats.
    pub const fn team(self) -> Option<Team> {
        match self.0 {
            0 => Some(Team::A),
            1 => Some(Team::B),
            _ => None,
        }
    }
}

/// One side of the match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Team {
    A,
    B,
}

impl Team {
    /// The player that controls this team in deathmatch.
    pub const fn player(self) -> PlayerId {
        match self {
            Team::A => PlayerId(0),
            Team::B => PlayerId(1),
        }
    }

    pub const fn opponent(self) -> Team {
        match self {
            Team::A => Team::B,
            Team::B => Team::A,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_player_round_trip() {
        for team in [Team::A, Team::B] {
            assert_eq!(team.player().team(), Some(team));
        }
        assert_eq!(PlayerId(2).team(), None);
        assert_eq!(Team::A.opponent(), Team::B);
    }
}
