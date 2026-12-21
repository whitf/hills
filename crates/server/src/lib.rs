//! `hills-server`: runs the authoritative simulation and talks to clients.
//!
//! Used two ways:
//! - **Dedicated**: the `hills-server` binary, headless.
//! - **Embedded**: the client spawns the server on a background thread for
//!   offline play ([`spawn_embedded`]) and for "host game", a listen
//!   server ([`spawn_host`]).
//!
//! Responsibilities: fixed-rate tick loop, applying validated client
//! commands to `hills-sim`, and sending snapshots to each client.

pub mod net_transport;
pub mod server;
pub mod transport;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use hills_sim::PlayerId;

pub use hills_ai::AiConfig;
pub use hills_net::{DEFAULT_PORT, NetConfig, NetServer};
pub use hills_proto::{EndReason, MatchState, Roster, SeatInfo, SeatStatus};
pub use net_transport::{HostTransport, NetTransport};
pub use server::{MatchRules, RunStats, Seat, Server, ServerConfig};
pub use transport::{Departure, Disconnected, LocalConnection, LocalTransport, Transport};

/// The seats of an offline match: both players are local.
pub const OFFLINE_SEATS: [PlayerId; 2] = [PlayerId(0), PlayerId(1)];

/// A server running on a background thread, with local connections for its
/// seats. Dropping it (or calling [`shutdown`](Self::shutdown)) stops the
/// loop and joins the thread.
pub struct EmbeddedServer {
    handle: Option<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
    /// One connection per local seat, in seat order. Take them with
    /// `std::mem::take`.
    pub connections: Vec<LocalConnection>,
    /// Where a listen server takes its remote player.
    pub addr: Option<SocketAddr>,
}

/// Starts a server with the [`OFFLINE_SEATS`] on a background thread.
pub fn spawn_embedded(config: ServerConfig) -> std::io::Result<EmbeddedServer> {
    let (transport, connections) = LocalTransport::new(&OFFLINE_SEATS);
    spawn(config, transport, connections, None)
}

/// Starts a listen server on a background thread: the host plays team A
/// through the returned connection, and team B's seat is open on UDP at
/// `addr` (see [`EmbeddedServer::addr`] for the port actually bound).
pub fn spawn_host(
    config: ServerConfig,
    addr: SocketAddr,
    net: NetConfig,
) -> std::io::Result<EmbeddedServer> {
    let (local, connections) = LocalTransport::new(&OFFLINE_SEATS[..1]);
    let remote = NetTransport::new(NetServer::bind(addr, net)?, &OFFLINE_SEATS[1..]);
    let addr = remote.local_addr();
    spawn(
        config,
        HostTransport::new(local, remote),
        connections,
        Some(addr),
    )
}

fn spawn<T: Transport + 'static>(
    config: ServerConfig,
    transport: T,
    connections: Vec<LocalConnection>,
    addr: Option<SocketAddr>,
) -> std::io::Result<EmbeddedServer> {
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
        addr,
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
