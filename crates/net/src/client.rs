//! The client's end of a connection.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hills_proto::{ClientMsg, ServerMsg};
use renet::RenetClient;
use renet_netcode::{ClientAuthentication, NetcodeClientTransport, NetcodeDisconnectReason};

use crate::{
    CHANNEL_RELIABLE, CHANNEL_SNAPSHOTS, NETCODE_PROTOCOL_ID, NetConfig, PlayerKey,
    connection_config,
};

/// Where a connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    /// Still shaking hands with the server.
    Connecting,
    Connected,
    /// Over, with a reason fit to show the player.
    Disconnected(String),
}

/// Link quality, for the debug readout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetStats {
    /// Round-trip time.
    pub ping: Duration,
    /// Fraction of packets lost, `0..=1`.
    pub loss: f32,
    pub bytes_in_per_sec: f32,
    pub bytes_out_per_sec: f32,
}

/// A connection to a server. Call [`NetClient::poll`] regularly (every
/// frame); it reads the socket, returns what arrived and sends what was
/// queued with [`NetClient::send`].
///
/// Dropping it tells the server goodbye.
pub struct NetClient {
    client: RenetClient,
    transport: NetcodeClientTransport,
    config: NetConfig,
    last_poll: Instant,
    started: Instant,
    state: ConnState,
    /// Snapshots can overtake the reliable welcome; they are dropped until
    /// it has been handed out, so the welcome is always first.
    welcomed: bool,
}

impl NetClient {
    /// Starts connecting. Nothing has been heard from the server yet when
    /// this returns; watch [`NetClient::state`]. `key` says who we are (see
    /// [`PlayerKey`]): connect with the same one to get a seat back.
    pub fn connect(server: SocketAddr, key: PlayerKey, config: NetConfig) -> io::Result<Self> {
        let bind: SocketAddr = if server.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        Self::connect_from(bind, server, key, config)
    }

    /// Like [`connect`](Self::connect), from a chosen local address (to
    /// pick a network interface, or in tests to arrive from another IP).
    pub fn connect_from(
        local: SocketAddr,
        server: SocketAddr,
        key: PlayerKey,
        config: NetConfig,
    ) -> io::Result<Self> {
        let socket = UdpSocket::bind(local)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        // Only has to differ from the server's other connections: the
        // clock, our process and our port are plenty.
        let client_id = (now.as_nanos() as u64)
            ^ (u64::from(std::process::id()) << 32)
            ^ u64::from(socket.local_addr()?.port());
        let transport = NetcodeClientTransport::new(
            now,
            ClientAuthentication::Unsecure {
                protocol_id: NETCODE_PROTOCOL_ID,
                client_id,
                server_addr: server,
                user_data: Some(crate::key_to_user_data(key)),
            },
            socket,
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            client: RenetClient::new(connection_config()),
            transport,
            config,
            last_poll: Instant::now(),
            started: Instant::now(),
            state: ConnState::Connecting,
            welcomed: false,
        })
    }

    pub fn state(&self) -> &ConnState {
        &self.state
    }

    /// Queues a message; it goes out with the next [`NetClient::poll`].
    /// Messages may be queued while still connecting.
    pub fn send(&mut self, msg: &ClientMsg) {
        if !matches!(self.state, ConnState::Disconnected(_)) {
            self.client.send_message(CHANNEL_RELIABLE, msg.encode());
        }
    }

    /// Reads the socket, sends what is queued, and returns the messages
    /// that arrived, reliable ones first.
    pub fn poll(&mut self) -> Vec<ServerMsg> {
        if matches!(self.state, ConnState::Disconnected(_)) {
            return Vec::new();
        }
        let now = Instant::now();
        let dt = now - self.last_poll;
        self.last_poll = now;
        self.client.update(dt);
        if let Err(e) = self.transport.update(dt, &mut self.client) {
            self.end(self.describe_end(&e.to_string()));
            return Vec::new();
        }
        if self.client.is_connecting() && now - self.started > self.config.timeout {
            self.end("no answer from the server".into());
            return Vec::new();
        }
        if self.client.is_connected() {
            self.state = ConnState::Connected;
            if self.transport.time_since_last_received_packet() > self.config.timeout {
                self.end("the server stopped responding".into());
                return Vec::new();
            }
        }

        let mut msgs = Vec::new();
        while let Some(bytes) = self.client.receive_message(CHANNEL_RELIABLE) {
            match ServerMsg::decode(&bytes) {
                Ok(msg) => {
                    self.welcomed |= matches!(msg, ServerMsg::Welcome { .. });
                    msgs.push(msg);
                }
                Err(e) => {
                    log::warn!("from the server: {e}");
                    self.end("the server speaks a different version of the game".into());
                    return msgs;
                }
            }
        }
        while let Some(bytes) = self.client.receive_message(CHANNEL_SNAPSHOTS) {
            if !self.welcomed {
                continue;
            }
            match ServerMsg::decode(&bytes) {
                Ok(msg) => msgs.push(msg),
                // Unreliable and soon replaced: skip it.
                Err(e) => log::warn!("from the server: {e}"),
            }
        }

        // Until the handshake is done there is nowhere to send to; queued
        // messages wait.
        if self.client.is_connected()
            && let Err(e) = self.transport.send_packets(&mut self.client)
        {
            self.end(self.describe_end(&e.to_string()));
        }
        msgs
    }

    pub fn stats(&self) -> NetStats {
        let info = self.client.network_info();
        NetStats {
            ping: Duration::from_secs_f64(info.rtt.max(0.0)),
            loss: info.packet_loss as f32,
            bytes_in_per_sec: info.bytes_received_per_second as f32,
            bytes_out_per_sec: info.bytes_sent_per_second as f32,
        }
    }

    /// Closes the connection from our side, telling the server.
    pub fn disconnect(&mut self) {
        self.end("disconnected".into());
    }

    fn end(&mut self, why: String) {
        if matches!(self.state, ConnState::Disconnected(_)) {
            return;
        }
        self.transport.disconnect();
        self.client.disconnect();
        self.state = ConnState::Disconnected(why);
    }

    /// A sentence for the player about why the connection ended.
    fn describe_end(&self, error: &str) -> String {
        let connecting = self.state == ConnState::Connecting;
        match self.transport.disconnect_reason() {
            Some(NetcodeDisconnectReason::ConnectionDenied) => "the server is full".into(),
            Some(NetcodeDisconnectReason::DisconnectedByServer) => {
                "the server closed the connection".into()
            }
            Some(_) if connecting => "no answer from the server".into(),
            Some(NetcodeDisconnectReason::ConnectionTimedOut) => {
                "the server stopped responding".into()
            }
            _ => format!("connection lost ({error})"),
        }
    }
}

impl Drop for NetClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}
