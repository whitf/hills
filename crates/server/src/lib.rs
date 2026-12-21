//! `hills-server`: runs the authoritative simulation and talks to clients.
//!
//! Used two ways:
//! - **Dedicated**: the `hills-server` binary, headless.
//! - **Embedded**: the client spawns the server on a background thread for
//!   offline play and for "host game" (listen server). See
//!   [`spawn_embedded`].
//!
//! Responsibilities: fixed-rate tick loop, applying validated client
//! commands to `hills-sim`, and sending snapshots to each client.

pub mod net_transport;
pub mod server;
pub mod transport;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use hills_sim::PlayerId;

pub use hills_ai::AiConfig;
pub use hills_net::{DEFAULT_PORT, NetConfig, NetServer};
pub use net_transport::{HostTransport, NetTransport};
pub use server::{MatchRules, RunStats, Seat, Server, ServerConfig};
pub use transport::{Disconnected, LocalConnection, LocalTransport, Transport};

/// The seats of an offline match: both players are local.
pub const OFFLINE_SEATS: [PlayerId; 2] = [PlayerId(0), PlayerId(1)];

/// A server running on a background thread, with local connections for its
/// seats. Dropping it (or calling [`shutdown`](Self::shutdown)) stops the
/// loop and joins the thread.
pub struct EmbeddedServer {
    handle: Option<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
    /// One connection per [`OFFLINE_SEATS`] entry, in order. Take them with
    /// `std::mem::take`.
    pub connections: Vec<LocalConnection>,
}

/// Starts a server with the [`OFFLINE_SEATS`] on a background thread.
pub fn spawn_embedded(config: ServerConfig) -> std::io::Result<EmbeddedServer> {
    let (transport, connections) = LocalTransport::new(&OFFLINE_SEATS);
    let shutdown = Arc::new(AtomicBool::new(false));
    let flag = shutdown.clone();
    let handle = std::thread::Builder::new()
        .name("hills-server".into())
        .spawn(move || {
            let stats = Server::new(config, transport).run(&flag, None);
            log::info!(
                "embedded server stopped after {} ticks ({:.1} Hz)",
                stats.ticks,
                stats.tick_rate()
            );
        })?;
    Ok(EmbeddedServer {
        handle: Some(handle),
        shutdown,
        connections,
    })
}

impl EmbeddedServer {
    /// Stops the loop and waits for the thread to finish.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            log::error!("embedded server thread panicked");
        }
    }
}

impl Drop for EmbeddedServer {
    fn drop(&mut self) {
        self.stop();
    }
}
