//! Seats played over UDP.

use std::net::{IpAddr, SocketAddr};

use hills_net::{ClientId, LeaveReason, NetEvent, NetServer};
use hills_proto::{ClientMsg, ServerMsg};
use hills_sim::PlayerId;

use crate::transport::{Departure, LocalTransport, Transport};

/// Gives the seats it was created with to remote clients, in order of
/// arrival. A client that connects when every seat is taken is told so and
/// disconnected.
pub struct NetTransport {
    net: NetServer,
    seats: Vec<NetSeat>,
    left: Vec<(PlayerId, Departure)>,
}

struct NetSeat {
    seat: PlayerId,
    /// The connection that holds it.
    holder: Option<ClientId>,
    /// Where its last holder connected from.
    last_ip: Option<IpAddr>,
    /// Kept for a holder from `last_ip` (see [`Transport::reserve`]).
    reserved: bool,
}

impl NetTransport {
    pub fn new(net: NetServer, seats: &[PlayerId]) -> Self {
        Self {
            net,
            seats: seats
                .iter()
                .map(|&seat| NetSeat {
                    seat,
                    holder: None,
                    last_ip: None,
                    reserved: false,
                })
                .collect(),
            left: Vec::new(),
        }
    }

    /// The address the server is listening on.
    pub fn local_addr(&self) -> SocketAddr {
        self.net.local_addr()
    }

    /// Whether `seat` is one of this transport's (taken or not).
    pub fn has_seat(&self, seat: PlayerId) -> bool {
        self.seats.iter().any(|s| s.seat == seat)
    }

    fn seat_of(&self, id: ClientId) -> Option<PlayerId> {
        self.seats
            .iter()
            .find(|s| s.holder == Some(id))
            .map(|s| s.seat)
    }

    fn client_of(&self, seat: PlayerId) -> Option<ClientId> {
        self.seats.iter().find(|s| s.seat == seat)?.holder
    }

    fn free(&mut self, seat: PlayerId) {
        for s in &mut self.seats {
            if s.seat == seat {
                s.holder = None;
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
                    let addr = self.net.client_addr(id);
                    let from = addr.map_or_else(|| "?".into(), |a| a.to_string());
                    let ip = addr.map(|a| a.ip());
                    let kept_for_another = self
                        .seats
                        .iter()
                        .any(|s| s.holder.is_none() && s.reserved && s.last_ip != ip);
                    let free = self
                        .seats
                        .iter_mut()
                        .find(|s| s.holder.is_none() && (!s.reserved || s.last_ip == ip));
                    match free {
                        Some(s) => {
                            log::info!("{from} connected and holds {:?}", s.seat);
                            s.holder = Some(id);
                            s.last_ip = ip;
                        }
                        None => {
                            log::info!("{from} connected, but the match is full");
                            let reason = if kept_for_another {
                                "the match is full (a seat is kept for a player who dropped out)"
                            } else {
                                "the match is full"
                            };
                            self.net.send(
                                id,
                                &ServerMsg::Refused {
                                    reason: reason.into(),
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
                        let (how, departure) = match why {
                            LeaveReason::Left => ("left", Departure::Left),
                            LeaveReason::Kicked => ("was disconnected", Departure::Left),
                            LeaveReason::TimedOut => ("timed out", Departure::Dropped),
                            LeaveReason::Failed => ("lost its connection", Departure::Dropped),
                        };
                        log::info!("{seat:?} {how}");
                        self.free(seat);
                        self.left.push((seat, departure));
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

    fn poll_left(&mut self) -> Vec<(PlayerId, Departure)> {
        std::mem::take(&mut self.left)
    }

    fn reserve(&mut self, seat: PlayerId, reserved: bool) {
        for s in &mut self.seats {
            if s.seat == seat {
                s.reserved = reserved;
            }
        }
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

    fn poll_left(&mut self) -> Vec<(PlayerId, Departure)> {
        self.net.poll_left()
    }

    fn reserve(&mut self, seat: PlayerId, reserved: bool) {
        self.net.reserve(seat, reserved);
    }

    fn close(&mut self, seat: PlayerId) {
        self.net.close(seat);
    }

    fn flush(&mut self) {
        self.net.flush();
    }
}
