//! Seats played over UDP.

use std::net::SocketAddr;
use std::time::Duration;

use hills_net::{ClientId, LeaveReason, NetEvent, NetServer, PlayerKey};
use hills_proto::{ClientMsg, MATCH_FULL, ServerMsg};
use hills_sim::PlayerId;

use crate::transport::{Departure, LocalTransport, Transport};

/// Gives the seats it was created with to remote clients, in order of
/// arrival. A client that connects when every seat is taken is told so and
/// disconnected.
///
/// Clients are told apart by their [`PlayerKey`]. A reserved seat goes
/// only to its last holder's key, and a client whose key matches a holder
/// that has gone quiet takes over that seat at once: the player restarted
/// the game and shouldn't wait for the dead connection to time out.
pub struct NetTransport {
    net: NetServer,
    seats: Vec<NetSeat>,
    left: Vec<(PlayerId, Departure)>,
}

struct NetSeat {
    seat: PlayerId,
    /// The connection that holds it.
    holder: Option<ClientId>,
    /// Who its last holder was.
    last_key: Option<PlayerKey>,
    /// Kept for a holder with `last_key` (see [`Transport::reserve`]).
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
                    last_key: None,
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
                    let key = self.net.client_key(id);
                    let theirs = |s: &NetSeat| key.is_some() && s.last_key == key;
                    let replace_after = self.net.config().replace_after;
                    // In order: their own seat, held by a connection that
                    // has died unnoticed; their own seat, kept for them;
                    // any seat that's free for all.
                    let stale = self.seats.iter().position(|s| {
                        theirs(s)
                            && s.holder
                                .and_then(|old| self.net.silence(old))
                                .is_some_and(|quiet| quiet > replace_after)
                    });
                    let found = stale
                        .or_else(|| {
                            self.seats
                                .iter()
                                .position(|s| s.holder.is_none() && s.reserved && theirs(s))
                        })
                        .or_else(|| {
                            self.seats
                                .iter()
                                .position(|s| s.holder.is_none() && !s.reserved)
                        });
                    let kept_for_another =
                        self.seats.iter().any(|s| s.holder.is_none() && s.reserved);
                    match found {
                        Some(i) => {
                            let s = &mut self.seats[i];
                            if let Some(old) = s.holder.replace(id) {
                                // The server above never hears of this:
                                // to it the player was here all along.
                                log::info!(
                                    "{from} connected and takes over {:?} from its own silent \
                                     connection",
                                    s.seat
                                );
                                self.net.kick(old);
                            } else {
                                log::info!("{from} connected and holds {:?}", s.seat);
                            }
                            s.last_key = key;
                        }
                        None => {
                            log::info!("{from} connected, but the match is full");
                            let reason = if kept_for_another {
                                format!(
                                    "{MATCH_FULL} (a seat is kept for a player who dropped out)"
                                )
                            } else {
                                MATCH_FULL.to_string()
                            };
                            self.net.send(id, &ServerMsg::Refused { reason });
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
                            LeaveReason::TimedOut => {
                                let silent_for = self.net.config().timeout;
                                ("timed out", Departure::Dropped { silent_for })
                            }
                            LeaveReason::Failed => {
                                let silent_for = Duration::ZERO;
                                ("lost its connection", Departure::Dropped { silent_for })
                            }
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
