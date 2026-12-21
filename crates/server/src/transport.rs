//! How the server talks to its seats.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use hills_proto::{ClientMsg, ServerMsg};
use hills_sim::PlayerId;

/// The server's view of its connections, one per seat.
pub trait Transport: Send {
    /// Everything that arrived since the last call, in arrival order.
    fn poll_incoming(&mut self) -> Vec<(PlayerId, ClientMsg)>;
    /// Sends to one seat. Messages to a seat that has gone away are dropped.
    fn send(&mut self, to: PlayerId, msg: ServerMsg);
    /// Seats whose client went away since the last call, and how. Call it
    /// after [`poll_incoming`](Self::poll_incoming), so a client's last
    /// messages are handled before its departure.
    fn poll_left(&mut self) -> Vec<(PlayerId, Departure)> {
        Vec::new()
    }
    /// Keeps a seat whose client dropped out for that client: while
    /// reserved, only a connection with the key of the one that last held
    /// it gets it. Seats are not reserved to begin with.
    fn reserve(&mut self, _seat: PlayerId, _reserved: bool) {}
    /// Ends a seat's connection, giving what was already sent to it a
    /// moment to arrive. The seat is free for someone else at once, and is
    /// not reported by [`poll_left`](Self::poll_left).
    fn close(&mut self, _seat: PlayerId) {}
    /// Sends what this tick queued. Call it at the end of every tick.
    fn flush(&mut self) {}
}

/// How a client went away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Departure {
    /// It said goodbye: the player quit.
    Left,
    /// Its connection went silent or failed. The player may be back.
    Dropped {
        /// How long it had been silent when we gave up on it. This counts
        /// against the time the player has to come back.
        silent_for: Duration,
    },
}

/// In-process transport over `std::sync::mpsc`: messages pass as values,
/// with no encoding. Used for offline play and a listen server's own client.
pub struct LocalTransport {
    incoming: Receiver<(PlayerId, ClientMsg)>,
    outgoing: HashMap<PlayerId, Sender<ServerMsg>>,
}

/// The client end of one [`LocalTransport`] seat.
pub struct LocalConnection {
    player: PlayerId,
    to_server: Sender<(PlayerId, ClientMsg)>,
    from_server: Receiver<ServerMsg>,
}

/// The other end of the connection has gone away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disconnected;

impl std::fmt::Display for Disconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("server disconnected")
    }
}

impl std::error::Error for Disconnected {}

impl LocalTransport {
    /// A transport with one seat per player, and the matching client
    /// handles in the same order.
    pub fn new(seats: &[PlayerId]) -> (Self, Vec<LocalConnection>) {
        let (to_server, incoming) = mpsc::channel();
        let mut outgoing = HashMap::new();
        let mut connections = Vec::with_capacity(seats.len());
        for &player in seats {
            let (tx, rx) = mpsc::channel();
            assert!(
                outgoing.insert(player, tx).is_none(),
                "duplicate seat {player:?}"
            );
            connections.push(LocalConnection {
                player,
                to_server: to_server.clone(),
                from_server: rx,
            });
        }
        (Self { incoming, outgoing }, connections)
    }
}

impl Transport for LocalTransport {
    fn poll_incoming(&mut self) -> Vec<(PlayerId, ClientMsg)> {
        // Every connection holds a sender, so `Disconnected` only means all
        // clients are gone; either way there is nothing more to read.
        self.incoming.try_iter().collect()
    }

    fn send(&mut self, to: PlayerId, msg: ServerMsg) {
        let Some(tx) = self.outgoing.get(&to) else {
            log::debug!("send to unknown seat {to:?} dropped");
            return;
        };
        if tx.send(msg).is_err() {
            log::info!("{to:?} disconnected");
            self.outgoing.remove(&to);
        }
    }
}

impl LocalConnection {
    /// The seat this connection plays as.
    pub fn player(&self) -> PlayerId {
        self.player
    }

    pub fn send(&self, msg: ClientMsg) -> Result<(), Disconnected> {
        self.to_server
            .send((self.player, msg))
            .map_err(|_| Disconnected)
    }

    /// The next message from the server, if one is waiting.
    pub fn try_recv(&self) -> Option<ServerMsg> {
        self.try_recv_checked().ok().flatten()
    }

    /// Like [`try_recv`](Self::try_recv), but reports a server that has gone
    /// away once its queued messages are drained.
    pub fn try_recv_checked(&self) -> Result<Option<ServerMsg>, Disconnected> {
        match self.from_server.try_recv() {
            Ok(msg) => Ok(Some(msg)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Disconnected),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hills_proto::Snapshot;

    #[test]
    fn messages_are_routed_by_seat() {
        let (mut t, conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
        conns[1]
            .send(ClientMsg::Hello {
                protocol_version: 1,
                name: "b".into(),
            })
            .unwrap();
        conns[0]
            .send(ClientMsg::Hello {
                protocol_version: 1,
                name: "a".into(),
            })
            .unwrap();
        let got: Vec<_> = t.poll_incoming().into_iter().map(|(p, _)| p).collect();
        assert_eq!(got, [PlayerId(1), PlayerId(0)]);
        assert!(t.poll_incoming().is_empty());

        let snap = ServerMsg::Snapshot(Snapshot::empty(4));
        t.send(PlayerId(1), snap.clone());
        assert_eq!(conns[0].try_recv(), None);
        assert_eq!(conns[1].try_recv(), Some(snap));
    }

    #[test]
    fn disconnects_are_reported() {
        let (mut t, mut conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
        drop(conns.remove(1));
        // Sending to the departed seat is harmless.
        t.send(PlayerId(1), ServerMsg::Snapshot(Snapshot::empty(0)));
        t.send(PlayerId(1), ServerMsg::Snapshot(Snapshot::empty(1)));
        drop(t);
        assert_eq!(conns[0].try_recv_checked(), Err(Disconnected));
        assert_eq!(
            conns[0].send(ClientMsg::Hello {
                protocol_version: 1,
                name: "a".into()
            }),
            Err(Disconnected)
        );
    }
}
