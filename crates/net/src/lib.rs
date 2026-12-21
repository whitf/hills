//! `hills-net`: the game's messages over UDP.
//!
//! Everything that touches `renet` lives here: the channel setup, the
//! server's end ([`NetServer`]), the client's end ([`NetClient`]) and a
//! deliberately bad link for tests ([`BadLink`]). The crate knows about
//! connections and messages, not about seats or matches; `hills-server`
//! decides who gets to play.
//!
//! Connections are unencrypted and unauthenticated (`renet_netcode`'s
//! unsecure mode): anyone who can reach the port can connect. That is fine
//! for a LAN or friends, and must change before any public server.
//!
//! See `docs/ARCHITECTURE.md` § Networking.

use std::time::Duration;

use renet::{ChannelConfig, ConnectionConfig, SendType};

mod bad_link;
mod client;
mod server;

pub use bad_link::{BadLink, LinkParams};
pub use client::{ConnState, NetClient, NetStats};

/// Tells one game installation from another, so a server can give a
/// player who dropped out their seat back. Chosen at random by the client
/// and sent with every connection; never zero. Like everything else it
/// crosses the network in the clear.
pub type PlayerKey = std::num::NonZeroU64;
pub use server::{ClientId, LeaveReason, NetEvent, NetServer};

/// The UDP port a server listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47800;

/// Identifies the game to the connection handshake ("hills" in ASCII).
/// Packets with another id are dropped unanswered. It deliberately doesn't
/// include the protocol version: a client with the wrong version connects
/// and is then refused with a readable reason, which a silent drop can't
/// give.
const NETCODE_PROTOCOL_ID: u64 = 0x0068_696C_6C73;

/// Everything reliable: commands and debug messages one way; welcome,
/// refusal, match state and debug paths the other.
const CHANNEL_RELIABLE: u8 = 0;
/// Snapshots: only the newest matters, so a lost one is not resent.
const CHANNEL_SNAPSHOTS: u8 = 1;

/// Connection settings shared by both ends.
#[derive(Clone, Debug)]
pub struct NetConfig {
    /// A peer that hasn't been heard from for this long is gone. Must be
    /// under 15 s, the handshake layer's own limit.
    pub timeout: Duration,
    /// A connection this quiet may be replaced by a new one with the same
    /// [`PlayerKey`]: the player restarted the game before we noticed the
    /// old connection was dead. Well above the gap between a healthy
    /// client's packets.
    pub replace_after: Duration,
    /// How long a connection that was told to leave is kept open so the
    /// reason can reach it.
    pub kick_grace: Duration,
    /// The most connections a server holds at once. Above the two seats, so
    /// an extra client can be told the match is full.
    pub max_connections: usize,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            replace_after: Duration::from_secs(2),
            kick_grace: Duration::from_secs(2),
            max_connections: 8,
        }
    }
}

fn connection_config() -> ConnectionConfig {
    let reliable = |max_memory_usage_bytes| ChannelConfig {
        channel_id: CHANNEL_RELIABLE,
        max_memory_usage_bytes,
        send_type: SendType::ReliableOrdered {
            resend_time: Duration::from_millis(200),
        },
    };
    ConnectionConfig {
        server_channels_config: vec![
            reliable(1024 * 1024),
            ChannelConfig {
                channel_id: CHANNEL_SNAPSHOTS,
                max_memory_usage_bytes: 256 * 1024,
                send_type: SendType::Unreliable,
            },
        ],
        client_channels_config: vec![reliable(256 * 1024)],
        ..ConnectionConfig::default()
    }
}

/// The handshake carries 256 bytes of the client's choosing; the key is the
/// first eight.
fn key_to_user_data(key: PlayerKey) -> [u8; 256] {
    let mut data = [0; 256];
    data[..8].copy_from_slice(&key.get().to_le_bytes());
    data
}

fn key_from_user_data(data: &[u8; 256]) -> Option<PlayerKey> {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&data[..8]);
    PlayerKey::new(u64::from_le_bytes(bytes))
}
