//! Seats played over UDP.

use std::net::SocketAddr;

use hills_net::{ClientId, LeaveReason, NetEvent, NetServer};
use hills_proto::{ClientMsg, ServerMsg};
use hills_sim::PlayerId;

use crate::transport::{LocalTransport, Transport};

/// Gives the seats it was created with to remote clients, in order of
/// arrival. A client that connects when every seat is taken is told so and
/// disconnected.
pub struct NetTransport {
    net: NetServer,
    /// Each seat and the connection that holds it.
    seats: Vec<(PlayerId, Option<ClientId>)>,
    left: Vec<PlayerId>,
}

impl NetTransport {
    pub fn new(net: NetServer, seats: &[PlayerId]) -> Self {
        Self {
            net,
            seats: seats.iter().map(|&seat| (seat, None)).collect(),
            left: Vec::new(),
        }
    }

    /// The address the server is listening on.
    pub fn local_addr(&self) -> SocketAddr {
        self.net.local_addr()
    }

    /// Whether `seat` is one of this transport's (taken or not).
    pub fn has_seat(&self, seat: PlayerId) -> bool {
        self.seats.iter().any(|(s, _)| *s == seat)
    }

    fn seat_of(&self, id: ClientId) -> Option<PlayerId> {
        self.seats
            .iter()
            .find(|(_, holder)| *holder == Some(id))
            .map(|(seat, _)| *seat)
    }

    fn client_of(&self, seat: PlayerId) -> Option<ClientId> {
        self.seats.iter().find(|(s, _)| *s == seat)?.1
    }

    fn free(&mut self, seat: PlayerId) {
        for (s, holder) in &mut self.seats {
            if *s == seat {
                *holder = None;
            }
        }
    }
}

impl Transport for NetTransport {
    fn poll_incoming(&mut self) -> Vec<(PlayerId, ClientMsg)> {
        let mut incoming = Vec::new();
        for event in self.net.update() {
            match event {
                NetEvent::Connected(id) => {
                    let from = self
                        .net
                        .client_addr(id)
                        .map_or_else(|| "?".into(), |a| a.to_string());
                    match self.seats.iter_mut().find(|(_, holder)| holder.is_none()) {
                        Some((seat, holder)) => {
                            log::info!("{from} connected and holds {seat:?}");
                            *holder = Some(id);
                        }
                        None => {
                            log::info!("{from} connected, but the match is full");
                            self.net.send(
                                id,
                                &ServerMsg::Refused {
                                    reason: "the match is full".into(),
                                },
                            );
                            self.net.kick(id);
                        }
                    }
                }
                NetEvent::Message(id, msg) => {
                    if let Some(seat) = self.seat_of(id) {
                        incoming.push((seat, msg));
                    }
                }
                NetEvent::Disconnected(id, why) => {
                    if let Some(seat) = self.seat_of(id) {
                        let how = match why {
                            LeaveReason::Left => "left",
                            LeaveReason::TimedOut => "timed out",
                            LeaveReason::Kicked => "was disconnected",
                            LeaveReason::Failed => "lost its connection",
                        };
                        log::info!("{seat:?} {how}");
                        self.free(seat);
                        self.left.push(seat);
                    }
                }
            }
        }
        incoming
    }

    fn send(&mut self, to: PlayerId, msg: ServerMsg) {
        if let Some(id) = self.client_of(to) {
            self.net.send(id, &msg);
        }
    }

    fn poll_left(&mut self) -> Vec<PlayerId> {
        std::mem::take(&mut self.left)
    }

    fn close(&mut self, seat: PlayerId) {
        if let Some(id) = self.client_of(seat) {
            self.net.kick(id);
            self.free(seat);
        }
    }

    fn flush(&mut self) {
        self.net.flush();
    }
}

/// A listen server's connections: the host's own seat in-process, the
/// other seat over UDP.
pub struct HostTransport {
    local: LocalTransport,
    net: NetTransport,
}

impl HostTransport {
    pub fn new(local: LocalTransport, net: NetTransport) -> Self {
        Self { local, net }
    }
}

impl Transport for HostTransport {
    fn poll_incoming(&mut self) -> Vec<(PlayerId, ClientMsg)> {
        let mut incoming = self.local.poll_incoming();
        incoming.extend(self.net.poll_incoming());
        incoming
    }

    fn send(&mut self, to: PlayerId, msg: ServerMsg) {
        if self.net.has_seat(to) {
            self.net.send(to, msg);
        } else {
            self.local.send(to, msg);
        }
    }

    fn poll_left(&mut self) -> Vec<PlayerId> {
        self.net.poll_left()
    }

    fn close(&mut self, seat: PlayerId) {
        self.net.close(seat);
    }

    fn flush(&mut self) {
        self.net.flush();
    }
}
