//! Player commands: the only way players affect the simulation.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::ids::UnitId;

/// An order issued by a player for some of their units.
///
/// Commands are validated by [`Sim::apply`](crate::Sim::apply): ids that are
/// unknown or not owned by the issuing player are dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Move the units as a group so their centroid lands on `target`
    /// (ground plane `x, z`), keeping their relative offsets.
    Move { units: Vec<UnitId>, target: Vec2 },
    /// Cancel the units' current orders.
    Stop { units: Vec<UnitId> },
}
