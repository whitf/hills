//! `hills-proto`: the wire contract between client and server.
//!
//! Contains only plain data types (client commands, server snapshots, lobby
//! messages) and their encoding. No game logic and no transport code lives
//! here; the same types travel over an in-process channel (offline / listen
//! server) or a UDP connection (remote server).
//!
//! See `docs/ARCHITECTURE.md` § Networking.

/// Bumped whenever a message layout changes; client and server must match.
pub const PROTOCOL_VERSION: u32 = 0;
