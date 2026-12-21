//! The byte encoding of messages (`postcard`), and the compact form a
//! [`Snapshot`] takes on the wire.
//!
//! A snapshot must fit one UDP packet with room to spare, so positions
//! travel as whole centimeters, facing in 1/256 turns, and health and damage
//! in tenths. The conversion happens inside `Snapshot`'s serde impl:
//! decoding an encoded snapshot gives the rounded values, and encoding those
//! again gives the same bytes. Messages passed in-process (offline play)
//! skip the encoding and keep full precision.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};
use hills_sim::{Event, OrderKind, Outcome, PlayerId, ProjectileId, UnitId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{ProjectileSnapshot, Snapshot, TimedEvent, UnitSnapshot};

/// Wire position units per meter.
const POS_SCALE: f32 = 100.0;
/// Wire health and damage units per point.
const HP_SCALE: f32 = 10.0;

/// A message that could not be decoded: truncated, corrupt, or not ours.
#[derive(Debug)]
pub struct DecodeError(postcard::Error);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "undecodable message: {}", self.0)
    }
}

impl std::error::Error for DecodeError {}

pub(crate) fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    // Serializing our own plain data into a growable buffer can't fail.
    postcard::to_allocvec(msg).expect("message types always serialize")
}

/// Decodes one whole message; trailing bytes are an error.
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, DecodeError> {
    let (msg, rest) = postcard::take_from_bytes(bytes).map_err(DecodeError)?;
    if rest.is_empty() {
        Ok(msg)
    } else {
        Err(DecodeError(postcard::Error::SerdeDeCustom))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct WireSnapshot {
    tick: u32,
    units: Vec<WireUnit>,
    projectiles: Vec<WireProjectile>,
    events: Vec<WireEvent>,
    outcome: Outcome,
    ticks_left: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct WireUnit {
    id: UnitId,
    owner: PlayerId,
    pos: [u8; 4],
    facing: u8,
    hp: u16,
    order: OrderKind,
}

#[derive(Serialize, Deserialize)]
struct WireProjectile {
    id: ProjectileId,
    owner: PlayerId,
    pos: [u8; 6],
    aim: [u8; 6],
}

/// An event and how many ticks before the snapshot's tick it happened.
#[derive(Serialize, Deserialize)]
struct WireEvent {
    age: u8,
    kind: WireEventKind,
}

#[derive(Serialize, Deserialize)]
enum WireEventKind {
    Fired {
        unit: UnitId,
        projectile: ProjectileId,
    },
    Hit {
        projectile: ProjectileId,
        target: UnitId,
        damage: u16,
    },
    Missed {
        projectile: ProjectileId,
    },
    Died {
        unit: UnitId,
    },
}

/// Meters to whole centimeters, clamped to ±327 m (maps are ±128 m).
fn pack_len(m: f32) -> [u8; 2] {
    // `as` saturates and maps NaN to 0.
    ((m * POS_SCALE).round() as i16).to_le_bytes()
}

fn unpack_len(b: [u8; 2]) -> f32 {
    f32::from(i16::from_le_bytes(b)) / POS_SCALE
}

fn pack_vec2(v: Vec2) -> [u8; 4] {
    let (x, y) = (pack_len(v.x), pack_len(v.y));
    [x[0], x[1], y[0], y[1]]
}

fn unpack_vec2(b: [u8; 4]) -> Vec2 {
    Vec2::new(unpack_len([b[0], b[1]]), unpack_len([b[2], b[3]]))
}

fn pack_vec3(v: Vec3) -> [u8; 6] {
    let (x, y, z) = (pack_len(v.x), pack_len(v.y), pack_len(v.z));
    [x[0], x[1], y[0], y[1], z[0], z[1]]
}

fn unpack_vec3(b: [u8; 6]) -> Vec3 {
    Vec3::new(
        unpack_len([b[0], b[1]]),
        unpack_len([b[2], b[3]]),
        unpack_len([b[4], b[5]]),
    )
}

/// Radians to 1/256 turns.
fn pack_angle(a: f32) -> u8 {
    // Through i32 so negative angles wrap instead of saturating at 0.
    ((a / TAU * 256.0).round() as i32).rem_euclid(256) as u8
}

/// 1/256 turns to radians in `(-π, π]`.
fn unpack_angle(b: u8) -> f32 {
    let a = f32::from(b) / 256.0 * TAU;
    if a > PI { a - TAU } else { a }
}

/// Health or damage to tenths. Anything above zero stays above zero, so a
/// living unit never reads as dead.
fn pack_hp(hp: f32) -> u16 {
    let v = (hp * HP_SCALE).round() as u16;
    if hp > 0.0 { v.max(1) } else { v }
}

fn unpack_hp(v: u16) -> f32 {
    f32::from(v) / HP_SCALE
}

impl From<Snapshot> for WireSnapshot {
    fn from(s: Snapshot) -> Self {
        Self {
            tick: s.tick,
            units: s
                .units
                .iter()
                .map(|u| WireUnit {
                    id: u.id,
                    owner: u.owner,
                    pos: pack_vec2(u.pos),
                    facing: pack_angle(u.facing),
                    hp: pack_hp(u.hp),
                    order: u.order,
                })
                .collect(),
            projectiles: s
                .projectiles
                .iter()
                .map(|p| WireProjectile {
                    id: p.id,
                    owner: p.owner,
                    pos: pack_vec3(p.pos),
                    aim: pack_vec3(p.aim),
                })
                .collect(),
            events: s
                .events
                .iter()
                // Events from the future or the distant past can't be
                // expressed and are never produced.
                .filter_map(|e| {
                    let age = u8::try_from(s.tick.checked_sub(e.tick)?).ok()?;
                    let kind = match e.event {
                        Event::Fired { unit, projectile } => {
                            WireEventKind::Fired { unit, projectile }
                        }
                        Event::Hit {
                            projectile,
                            target,
                            damage,
                        } => WireEventKind::Hit {
                            projectile,
                            target,
                            damage: pack_hp(damage),
                        },
                        Event::Missed { projectile } => WireEventKind::Missed { projectile },
                        Event::Died { unit } => WireEventKind::Died { unit },
                    };
                    Some(WireEvent { age, kind })
                })
                .collect(),
            outcome: s.outcome,
            ticks_left: s.ticks_left,
        }
    }
}

impl From<WireSnapshot> for Snapshot {
    fn from(w: WireSnapshot) -> Self {
        Self {
            tick: w.tick,
            units: w
                .units
                .iter()
                .map(|u| UnitSnapshot {
                    id: u.id,
                    owner: u.owner,
                    pos: unpack_vec2(u.pos),
                    facing: unpack_angle(u.facing),
                    hp: unpack_hp(u.hp),
                    order: u.order,
                })
                .collect(),
            projectiles: w
                .projectiles
                .iter()
                .map(|p| ProjectileSnapshot {
                    id: p.id,
                    owner: p.owner,
                    pos: unpack_vec3(p.pos),
                    aim: unpack_vec3(p.aim),
                })
                .collect(),
            events: w
                .events
                .iter()
                .map(|e| TimedEvent {
                    // A corrupt age can't reach before tick 0.
                    tick: w.tick.saturating_sub(u32::from(e.age)),
                    event: match e.kind {
                        WireEventKind::Fired { unit, projectile } => {
                            Event::Fired { unit, projectile }
                        }
                        WireEventKind::Hit {
                            projectile,
                            target,
                            damage,
                        } => Event::Hit {
                            projectile,
                            target,
                            damage: unpack_hp(damage),
                        },
                        WireEventKind::Missed { projectile } => Event::Missed { projectile },
                        WireEventKind::Died { unit } => Event::Died { unit },
                    },
                })
                .collect(),
            outcome: w.outcome,
            ticks_left: w.ticks_left,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_round_to_centimeters_and_clamp() {
        for m in [0.0, 0.004, -0.004, 1.234, -127.996, 128.0, 20.0] {
            assert!((unpack_len(pack_len(m)) - m).abs() <= 0.005 + 1e-4, "{m}");
        }
        assert_eq!(unpack_len(pack_len(1e9)), 327.67);
        assert_eq!(unpack_len(pack_len(-1e9)), -327.68);
        assert_eq!(unpack_len(pack_len(f32::NAN)), 0.0);
    }

    #[test]
    fn angles_wrap_and_stay_close() {
        let step = TAU / 256.0;
        for i in -700..700 {
            let a = i as f32 * 0.01;
            let back = unpack_angle(pack_angle(a));
            assert!(back > -PI && back <= PI);
            let diff = hills_sim::unit::wrap_angle(back - a).abs();
            assert!(diff <= step / 2.0 + 1e-4, "{a} came back as {back}");
        }
    }

    #[test]
    fn the_living_never_read_as_dead() {
        assert_eq!(pack_hp(0.0), 0);
        assert_eq!(pack_hp(0.01), 1);
        assert_eq!(unpack_hp(pack_hp(87.34)), 87.3);
        assert_eq!(pack_hp(-3.0), 0);
    }
}
