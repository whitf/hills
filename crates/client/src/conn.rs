//! The game's line to a server: in-process (offline play, the host of a
//! listen server) or UDP (joining one). The game treats both alike.

use std::collections::VecDeque;
use std::net::{SocketAddr, ToSocketAddrs};

use anyhow::{Context, Result, bail};
use hills_net::{BadLink, ConnState, DEFAULT_PORT, LinkParams, NetClient, NetConfig, NetStats};
use hills_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
use hills_server::LocalConnection;
use hills_sim::PlayerId;

/// The connection is over. The text is fit to show the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost(pub String);

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Lost {}

pub enum Connection {
    Local(LocalConnection),
    Net(Box<NetLink>),
}

/// A UDP connection that has been welcomed.
pub struct NetLink {
    client: Box<NetClient>,
    player: PlayerId,
    inbox: VecDeque<ServerMsg>,
    /// Kept alive for as long as the connection runs through it.
    _bad_link: Option<BadLink>,
}

impl Connection {
    /// The seat this connection plays as.
    pub fn player(&self) -> PlayerId {
        match self {
            Self::Local(c) => c.player(),
            Self::Net(n) => n.player,
        }
    }

    pub fn send(&mut self, msg: ClientMsg) -> Result<(), Lost> {
        match self {
            Self::Local(c) => c.send(msg).map_err(|_| Lost("the server stopped".into())),
            Self::Net(n) => match n.client.state() {
                ConnState::Disconnected(why) => Err(Lost(why.clone())),
                _ => {
                    n.client.send(&msg);
                    Ok(())
                }
            },
        }
    }

    /// The next message from the server, if one is waiting. An error once
    /// the connection is over and everything it delivered has been read.
    pub fn try_recv(&mut self) -> Result<Option<ServerMsg>, Lost> {
        match self {
            Self::Local(c) => c
                .try_recv_checked()
                .map_err(|_| Lost("the server stopped".into())),
            Self::Net(n) => {
                if n.inbox.is_empty() {
                    n.inbox.extend(n.client.poll());
                }
                match (n.inbox.pop_front(), n.client.state()) {
                    (Some(msg), _) => Ok(Some(msg)),
                    (None, ConnState::Disconnected(why)) => Err(Lost(why.clone())),
                    (None, _) => Ok(None),
                }
            }
        }
    }

    /// Link quality, for a UDP connection.
    pub fn stats(&self) -> Option<NetStats> {
        match self {
            Self::Local(_) => None,
            Self::Net(n) => Some(n.client.stats()),
        }
    }
}

/// What a server's welcome says.
#[derive(Clone, Debug)]
pub struct Welcome {
    pub player: PlayerId,
    pub map_seed: u64,
    pub map_hash: u64,
    pub config: Box<hills_sim::SimConfig>,
}

impl Welcome {
    pub fn from_msg(msg: &ServerMsg) -> Option<Self> {
        match msg {
            ServerMsg::Welcome {
                player,
                map_seed,
                map_hash,
                config,
                ..
            } => Some(Self {
                player: *player,
                map_seed: *map_seed,
                map_hash: *map_hash,
                config: config.clone(),
            }),
            _ => None,
        }
    }
}

/// An address typed by a player: `host`, `host:port`, an IP with or
/// without a port. The default port is filled in.
pub fn resolve(addr: &str) -> Result<SocketAddr> {
    let addr = addr.trim();
    if addr.is_empty() {
        bail!("enter the server's address");
    }
    let with_port = if addr.parse::<SocketAddr>().is_ok() {
        addr.to_string()
    } else if let Ok(ip) = addr.parse::<std::net::IpAddr>() {
        SocketAddr::new(ip, DEFAULT_PORT).to_string()
    } else if addr
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        addr.to_string()
    } else {
        format!("{addr}:{DEFAULT_PORT}")
    };
    with_port
        .to_socket_addrs()
        .with_context(|| format!("can't find {addr:?}"))?
        .next()
        .with_context(|| format!("can't find {addr:?}"))
}

/// A connection attempt: said hello, waiting to be welcomed.
pub struct PendingJoin {
    client: Box<NetClient>,
    bad_link: Option<BadLink>,
    /// The address as the player gave it.
    pub addr: String,
}

impl PendingJoin {
    /// Starts connecting to `addr`, through a simulated bad link if asked.
    pub fn start(addr: &str, bad_link: Option<LinkParams>) -> Result<Self> {
        let server = resolve(addr)?;
        let bad_link = bad_link
            .map(|params| BadLink::spawn(server, params, 1))
            .transpose()
            .context("starting the simulated bad link")?;
        let target = bad_link.as_ref().map_or(server, BadLink::addr);
        let mut client = Box::new(
            NetClient::connect(target, NetConfig::default()).context("opening a UDP socket")?,
        );
        client.send(&ClientMsg::Hello {
            protocol_version: PROTOCOL_VERSION,
            name: "player".into(),
        });
        log::info!("connecting to {server}");
        Ok(Self {
            client,
            bad_link,
            addr: addr.trim().to_string(),
        })
    }

    /// Call every frame. `Ok(Some(..))` once the server has welcomed us:
    /// the connection, the welcome, and what else already arrived.
    /// An error if the server refused or can't be reached.
    pub fn poll(mut self) -> Result<Joining, Lost> {
        let mut msgs: VecDeque<ServerMsg> = self.client.poll().into();
        if let Some(ServerMsg::Refused { reason }) =
            msgs.iter().find(|m| matches!(m, ServerMsg::Refused { .. }))
        {
            return Err(Lost(format!("the server refused: {reason}")));
        }
        if let ConnState::Disconnected(why) = self.client.state() {
            return Err(Lost(why.clone()));
        }
        // The welcome is the first thing a server sends.
        let Some(welcome) = msgs.front().and_then(Welcome::from_msg) else {
            return Ok(Joining::Waiting(self));
        };
        msgs.pop_front();
        Ok(Joining::Welcomed(
            Connection::Net(Box::new(NetLink {
                client: self.client,
                player: welcome.player,
                inbox: msgs,
                _bad_link: self.bad_link,
            })),
            welcome,
        ))
    }
}

pub enum Joining {
    Waiting(PendingJoin),
    Welcomed(Connection, Welcome),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses_get_the_default_port() {
        let with = |s: &str| resolve(s).unwrap().to_string();
        assert_eq!(with("127.0.0.1"), format!("127.0.0.1:{DEFAULT_PORT}"));
        assert_eq!(with(" 127.0.0.1:5000 "), "127.0.0.1:5000");
        assert_eq!(with("::1"), format!("[::1]:{DEFAULT_PORT}"));
        assert_eq!(with("[::1]:5000"), "[::1]:5000");
        assert_eq!(with("localhost:5000").rsplit_once(':').unwrap().1, "5000");
        assert!(resolve("").is_err());
        assert!(resolve("no such host.invalid").is_err());
    }
}
