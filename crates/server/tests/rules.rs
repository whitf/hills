//! Match rules that depend on time, driven tick by tick through a scripted
//! transport, so a second is always [`TICK_HZ`] ticks.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hills_proto::{ClientMsg, EndReason, MatchState, PROTOCOL_VERSION, SeatStatus, ServerMsg};
use hills_server::{Departure, MatchRules, Server, ServerConfig, Transport};
use hills_sim::{Outcome, PlayerId, SimConfig, TICK_HZ, Team};

const A: PlayerId = PlayerId(0);
const B: PlayerId = PlayerId(1);

/// What the test feeds the server before its next tick, and what the
/// server did to its connections.
#[derive(Default)]
struct Script {
    incoming: Vec<(PlayerId, ClientMsg)>,
    left: Vec<(PlayerId, Departure)>,
    closed: Vec<PlayerId>,
}

#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<Script>>);

impl Scripted {
    fn say(&self, from: PlayerId, msg: ClientMsg) {
        self.0.lock().unwrap().incoming.push((from, msg));
    }

    fn leave(&self, who: PlayerId, how: Departure) {
        self.0.lock().unwrap().left.push((who, how));
    }

    fn closed(&self) -> Vec<PlayerId> {
        self.0.lock().unwrap().closed.clone()
    }
}

impl Transport for Scripted {
    fn poll_incoming(&mut self) -> Vec<(PlayerId, ClientMsg)> {
        std::mem::take(&mut self.0.lock().unwrap().incoming)
    }

    fn send(&mut self, _to: PlayerId, _msg: ServerMsg) {}

    fn poll_left(&mut self) -> Vec<(PlayerId, Departure)> {
        std::mem::take(&mut self.0.lock().unwrap().left)
    }

    fn close(&mut self, seat: PlayerId) {
        self.0.lock().unwrap().closed.push(seat);
    }
}

/// A match between two players that has just started.
fn playing(rules: MatchRules, sim: SimConfig) -> (Server<Scripted>, Scripted) {
    let script = Scripted::default();
    let config = ServerConfig {
        seed: 3,
        sim,
        rules: MatchRules {
            countdown_ticks: 0,
            ..rules
        },
        ..ServerConfig::default()
    };
    let mut server = Server::new(config, script.clone());
    for player in [A, B] {
        script.say(
            player,
            ClientMsg::Hello {
                protocol_version: PROTOCOL_VERSION,
                name: "test".into(),
            },
        );
        script.say(player, ClientMsg::Ready(true));
    }
    for _ in 0..3 {
        server.tick();
    }
    assert_eq!(server.match_state(), MatchState::Playing);
    (server, script)
}

/// A match that nothing but a player leaving ends.
fn endless() -> SimConfig {
    let mut sim = SimConfig::default();
    sim.limits.time_limit = 0.0;
    sim
}

fn ticks(server: &mut Server<Scripted>, n: u32) {
    for _ in 0..n {
        server.tick();
    }
}

#[test]
fn the_grace_period_counts_from_the_last_packet() {
    let rules = MatchRules {
        grace_ticks: 30 * TICK_HZ,
        ..MatchRules::networked()
    };
    let (mut server, script) = playing(rules.clone(), endless());
    // The connection timed out after ten silent seconds: twenty are left.
    let silent_for = Duration::from_secs(10);
    script.leave(B, Departure::Dropped { silent_for });
    server.tick();
    let SeatStatus::Away { ticks_left } = server.roster().seat(Team::B).status else {
        panic!("not away: {:?}", server.roster());
    };
    assert!(
        (20 * TICK_HZ - 2..=20 * TICK_HZ).contains(&ticks_left),
        "{ticks_left} ticks left"
    );
    ticks(&mut server, 20 * TICK_HZ - 5);
    assert_eq!(server.match_state(), MatchState::Playing);
    ticks(&mut server, 10);
    assert_eq!(
        server.match_state(),
        MatchState::Over {
            outcome: Outcome::Won(Team::A),
            reason: EndReason::Forfeit,
        }
    );

    // A connection that breaks at once has the whole period.
    let (mut server, script) = playing(rules.clone(), endless());
    let silent_for = Duration::ZERO;
    script.leave(B, Departure::Dropped { silent_for });
    server.tick();
    let SeatStatus::Away { ticks_left } = server.roster().seat(Team::B).status else {
        panic!("not away: {:?}", server.roster());
    };
    assert!(ticks_left >= 30 * TICK_HZ - 2, "{ticks_left} ticks left");

    // One that was silent for longer than the period forfeits at once.
    let (mut server, script) = playing(rules, endless());
    let silent_for = Duration::from_secs(31);
    script.leave(B, Departure::Dropped { silent_for });
    server.tick();
    assert!(matches!(server.match_state(), MatchState::Over { .. }));
}

/// A dedicated server's match that has just ended on time, with both
/// players still there. They may linger for 40 ticks.
fn just_over() -> (Server<Scripted>, Scripted) {
    let mut sim = SimConfig::default();
    sim.limits.time_limit = 0.5;
    let rules = MatchRules {
        recycle: true,
        linger_ticks: 40,
        ..MatchRules::networked()
    };
    let (mut server, script) = playing(rules, sim);
    for _ in 0..TICK_HZ {
        if matches!(server.match_state(), MatchState::Over { .. }) {
            return (server, script);
        }
        server.tick();
    }
    panic!("the match didn't end: {:?}", server.match_state());
}

#[test]
fn lingering_players_are_sent_away() {
    let (mut server, script) = just_over();
    ticks(&mut server, 38);
    assert!(matches!(server.match_state(), MatchState::Over { .. }));
    ticks(&mut server, 5);
    assert_eq!(server.match_state(), MatchState::Waiting);
    assert_eq!(script.closed().len(), 2);
}

#[test]
fn asking_for_a_rematch_gives_the_other_player_time_to_answer() {
    let (mut server, script) = just_over();
    ticks(&mut server, 30);
    script.say(A, ClientMsg::Rematch(true));
    // Past the first 40 ticks, the server still waits for B's answer.
    ticks(&mut server, 30);
    assert!(matches!(server.match_state(), MatchState::Over { .. }));
    assert!(script.closed().is_empty());
    let seed = server.sim().seed();
    script.say(B, ClientMsg::Rematch(true));
    ticks(&mut server, 2);
    assert_eq!(server.match_state(), MatchState::Playing);
    assert_eq!(server.sim().seed(), seed + 1);
    assert!(script.closed().is_empty());
}

#[test]
fn asking_again_and_again_does_not_hold_the_server() {
    let (mut server, script) = just_over();
    ticks(&mut server, 30);
    script.say(A, ClientMsg::Rematch(true));
    ticks(&mut server, 30);
    script.say(A, ClientMsg::Rematch(false));
    script.say(A, ClientMsg::Rematch(true));
    // 40 ticks after the first request, both are sent away.
    ticks(&mut server, 15);
    assert_eq!(server.match_state(), MatchState::Waiting);
    assert_eq!(script.closed().len(), 2);
}
