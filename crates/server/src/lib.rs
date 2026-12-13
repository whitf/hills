//! `hills-server`: runs the authoritative simulation and talks to clients.
//!
//! Used two ways:
//! - **Dedicated**: the `hills-server` binary, headless.
//! - **Embedded**: the client spawns the server on a background thread for
//!   offline play and for "host game" (listen server).
//!
//! Responsibilities: fixed-rate tick loop, applying validated client
//! commands to `hills-sim`, and sending snapshots to each client.
