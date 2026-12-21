//! The server's end: a UDP socket and the connections on it.

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hills_proto::{ClientMsg, ServerMsg};
use renet::{RenetServer, ServerEvent};
use renet_netcode::{NetcodeServerTransport, ServerAuthentication, ServerConfig};

use crate::{
    CHANNEL_RELIABLE, CHANNEL_SNAPSHOTS, NETCODE_PROTOCOL_ID, NetConfig, PlayerKey,
    connection_config,
};

/// A connection's id, chosen by the client. Unique among the connections of
/// one server.
pub type ClientId = u64;

/// Why a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaveReason {
    /// The client said goodbye (closed the game).
    Left,
    /// Nothing was heard from it for [`NetConfig::timeout`].
    TimedOut,
    /// We closed it ([`NetServer::kick`]), or it sent something undecodable.
    Kicked,
    /// The connection broke some other way.
    Failed,
}

/// Something that happened on the server's socket.
#[derive(Debug)]
pub enum NetEvent {
    Connected(ClientId),
    Disconnected(ClientId, LeaveReason),
    Message(ClientId, ClientMsg),
}

/// The server's socket. Call [`NetServer::update`] regularly (every tick),
/// queue messages with [`NetServer::send`], then [`NetServer::flush`].
pub struct NetServer {
    server: RenetServer,
    transport: NetcodeServerTransport,
    config: NetConfig,
    local_addr: SocketAddr,
    last_update: Instant,
    /// Connections we are closing: when to close, and why (reported once
    /// the connection is gone).
    closing: HashMap<ClientId, (Instant, LeaveReason)>,
}

impl NetServer {
    /// Listens on `addr` (port 0 picks a free port; see
    /// [`NetServer::local_addr`]).
    pub fn bind(addr: SocketAddr, config: NetConfig) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        let local_addr = socket.local_addr()?;
        let transport = NetcodeServerTransport::new(
            ServerConfig {
                current_time: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default(),
                max_clients: config.max_connections,
                protocol_id: NETCODE_PROTOCOL_ID,
                // Not checked in unsecure mode, so clients can reach us by
                // whatever address works for them.
                public_addresses: vec![local_addr],
                authentication: ServerAuthentication::Unsecure,
            },
            socket,
        )?;
        Ok(Self {
            server: RenetServer::new(connection_config()),
            transport,
            config,
            local_addr,
            last_update: Instant::now(),
            closing: HashMap::new(),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Reads the socket and returns what happened, in order: connections,
    /// then messages, then disconnections.
    pub fn update(&mut self) -> Vec<NetEvent> {
        let now = Instant::now();
        let dt = now - self.last_update;
        self.last_update = now;
        self.server.update(dt);
        if let Err(e) = self.transport.update(dt, &mut self.server) {
            log::error!("network error: {e}");
        }

        // Close connections whose grace period is over, and those that
        // have gone quiet.
        for id in self.server.clients_id() {
            let due = self.closing.get(&id).is_some_and(|(at, _)| now >= *at);
            let quiet = self
                .transport
                .time_since_last_received_packet(id)
                .is_some_and(|t| t > self.config.timeout);
            if quiet && !self.closing.contains_key(&id) {
                self.closing.insert(id, (now, LeaveReason::TimedOut));
            }
            if due || quiet {
                self.server.disconnect(id);
            }
        }

        let mut events = Vec::new();
        let mut gone = Vec::new();
        while let Some(event) = self.server.get_event() {
            match event {
                ServerEvent::ClientConnected { client_id } => {
                    events.push(NetEvent::Connected(client_id));
                }
                ServerEvent::ClientDisconnected { client_id, reason } => {
                    let why = match self.closing.remove(&client_id) {
                        Some((_, why)) => why,
                        None => match reason {
                            // `Transport` is the handshake layer ending
                            // it: a goodbye packet, or its own 15 s
                            // timeout, which ours always beats.
                            renet::DisconnectReason::DisconnectedByClient
                            | renet::DisconnectReason::Transport => LeaveReason::Left,
                            _ => LeaveReason::Failed,
                        },
                    };
                    log::debug!("client {client_id} disconnected: {reason} ({why:?})");
                    gone.push(NetEvent::Disconnected(client_id, why));
                }
            }
        }
        for id in self.server.clients_id() {
            while let Some(bytes) = self.server.receive_message(id, CHANNEL_RELIABLE) {
                if self.closing.contains_key(&id) {
                    continue;
                }
                match ClientMsg::decode(&bytes) {
                    Ok(msg) => events.push(NetEvent::Message(id, msg)),
                    Err(e) => {
                        log::warn!("client {id}: {e}; disconnecting it");
                        self.closing.insert(id, (now, LeaveReason::Kicked));
                    }
                }
            }
        }
        events.extend(gone);
        events
    }

    /// Queues a message. Snapshots go unreliably, everything else reliably
    /// and in order. Messages to a connection that is gone are dropped.
    pub fn send(&mut self, to: ClientId, msg: &ServerMsg) {
        if !self.server.is_connected(to) {
            return;
        }
        let channel = match msg {
            ServerMsg::Snapshot(_) => CHANNEL_SNAPSHOTS,
            _ => CHANNEL_RELIABLE,
        };
        self.server.send_message(to, channel, msg.encode());
    }

    /// Sends what was queued.
    pub fn flush(&mut self) {
        self.transport.send_packets(&mut self.server);
    }

    /// Closes a connection after [`NetConfig::kick_grace`], so a message
    /// saying why (queued before this call) can still arrive. Its own
    /// messages are ignored from now on.
    pub fn kick(&mut self, id: ClientId) {
        let at = Instant::now() + self.config.kick_grace;
        self.closing.entry(id).or_insert((at, LeaveReason::Kicked));
    }

    /// The connection's remote address, if it's connected.
    pub fn client_addr(&self, id: ClientId) -> Option<SocketAddr> {
        self.transport.client_addr(id)
    }

    /// The key the connection's client gave (see [`PlayerKey`]), if it's
    /// connected and gave one.
    pub fn client_key(&self, id: ClientId) -> Option<PlayerKey> {
        crate::key_from_user_data(&self.transport.user_data(id)?)
    }

    /// How long ago the connection's last packet arrived, if it's
    /// connected.
    pub fn silence(&self, id: ClientId) -> Option<Duration> {
        self.transport.time_since_last_received_packet(id)
    }

    pub fn config(&self) -> &NetConfig {
        &self.config
    }

    /// Round-trip time to a client.
    pub fn rtt(&self, id: ClientId) -> Duration {
        Duration::from_secs_f64(self.server.rtt(id).max(0.0))
    }
}

impl Drop for NetServer {
    fn drop(&mut self) {
        // Tell everyone now instead of letting them time out.
        self.transport.disconnect_all(&mut self.server);
    }
}
