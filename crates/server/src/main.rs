//! Headless dedicated server.
//!
//! ```text
//! hills-server [--listen [addr]] [--seed <u64>] [--ticks <N>] [--battle] [--ai a|b|a,b]
//! ```
//!
//! `--listen` takes players over UDP: an address (`0.0.0.0:47800`), just a
//! port, or nothing for the default port on every interface. The first
//! client to connect plays blue, the second red; the match starts when both
//! are in, and when it's over and they have left, a new one is set up on
//! the next seed. Connections are not encrypted or authenticated.
//!
//! Without `--listen` the server has no seats: it steps the sim at the
//! fixed rate and logs the achieved tick rate. With `--ticks` it exits
//! after that many ticks (used in CI).
//!
//! `--battle` orders both armies to attack-move to the map center and runs
//! as fast as it can (not in real time) until the match is decided, then
//! logs the result. It exits with an error if the match is still undecided
//! after `--ticks` ticks (default 6000, five minutes of game time). CI runs
//! it to check that a full match ends.
//!
//! `--ai` hands teams to the built-in AI. In `--battle`, a team without
//! the AI gets the attack-move to the center, so `--battle --ai a` is the
//! AI against the M2 behavior and `--battle --ai a,b` is AI against AI.

use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, bail};
use std::net::{Ipv4Addr, SocketAddr};

use hills_server::{
    AiConfig, DEFAULT_PORT, LocalTransport, MatchRules, NetConfig, NetServer, NetTransport, Seat,
    Server, ServerConfig, Transport,
};
use hills_sim::{Command, Outcome, Team};

const USAGE: &str = "usage: hills-server [--listen [addr]] [--seed <u64>] [--ticks <N>] [--battle] \
                     [--ai a|b|a,b]";

/// Tick limit for `--battle` without `--ticks`.
const BATTLE_TICKS: u64 = 6000;

/// Ticks between rate reports when running without `--ticks`.
const REPORT_EVERY: u64 = 10 * hills_sim::TICK_HZ as u64;

struct Args {
    seed: u64,
    ticks: Option<u64>,
    battle: bool,
    /// Teams the AI plays.
    ai: Vec<Team>,
    /// Take players over UDP at this address.
    listen: Option<SocketAddr>,
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        seed: 0,
        ticks: None,
        battle: false,
        ai: Vec::new(),
        listen: None,
    };
    let mut it = std::env::args().skip(1).peekable();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .with_context(|| format!("{name} needs a value\n{USAGE}"))
        };
        match arg.as_str() {
            "--seed" => args.seed = value("--seed")?.parse().context("--seed must be a u64")?,
            "--ticks" => {
                args.ticks = Some(value("--ticks")?.parse().context("--ticks must be a u64")?)
            }
            "--battle" => args.battle = true,
            "--listen" => {
                // The address is optional: take the next argument unless
                // it's another flag.
                let addr = it.next_if(|a| !a.starts_with('-'));
                args.listen = Some(match addr.as_deref() {
                    None => (Ipv4Addr::UNSPECIFIED, DEFAULT_PORT).into(),
                    Some(a) => match (a.parse::<u16>(), a.parse::<SocketAddr>()) {
                        (Ok(port), _) => (Ipv4Addr::UNSPECIFIED, port).into(),
                        (_, Ok(addr)) => addr,
                        _ => bail!(
                            "--listen takes an address like 0.0.0.0:{DEFAULT_PORT} or a port, not {a:?}\n{USAGE}"
                        ),
                    },
                });
            }
            "--ai" => {
                for team in value("--ai")?.split(',') {
                    let team = match team.trim().to_ascii_lowercase().as_str() {
                        "a" => Team::A,
                        "b" => Team::B,
                        other => bail!("--ai takes a, b or a,b, not {other:?}\n{USAGE}"),
                    };
                    if !args.ai.contains(&team) {
                        args.ai.push(team);
                    }
                }
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    if args.battle && args.listen.is_some() {
        bail!("--battle plays by itself and can't be combined with --listen\n{USAGE}");
    }
    Ok(args)
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = parse_args()?;
    let seat = |team| {
        if args.ai.contains(&team) {
            Seat::Ai(AiConfig::default())
        } else {
            Seat::Human
        }
    };
    let mut config = ServerConfig {
        seed: args.seed,
        seats: [seat(Team::A), seat(Team::B)],
        ..ServerConfig::default()
    };
    match args.listen {
        Some(addr) => {
            config.rules = MatchRules {
                rematch: true,
                ..MatchRules::networked()
            };
            let net = NetServer::bind(addr, NetConfig::default())
                .with_context(|| format!("listening on {addr} (UDP)"))?;
            // Every team the AI doesn't play is a seat for a remote player.
            let seats: Vec<_> = [Team::A, Team::B]
                .into_iter()
                .filter(|t| !args.ai.contains(t))
                .map(Team::player)
                .collect();
            let transport = NetTransport::new(net, &seats);
            log::info!(
                "listening on {} (UDP), {} seat(s) for players; connections are not encrypted",
                transport.local_addr(),
                seats.len()
            );
            run(Server::new(config, transport), &args)
        }
        None => {
            let (transport, _connections) = LocalTransport::new(&[]);
            run(Server::new(config, transport), &args)
        }
    }
}

fn run<T: Transport>(mut server: Server<T>, args: &Args) -> Result<()> {
    log::info!(
        "hills-server: protocol v{}, {} Hz, seed {}, map hash {:016x}, AI seats {:?}",
        hills_proto::PROTOCOL_VERSION,
        hills_sim::TICK_HZ,
        args.seed,
        server.sim().map().content_hash(),
        args.ai
    );

    if args.battle {
        return battle(&mut server, &args.ai, args.ticks.unwrap_or(BATTLE_TICKS));
    }

    let never = AtomicBool::new(false);
    match args.ticks {
        Some(n) => {
            let stats = server.run(&never, Some(n));
            log::info!(
                "ran {} ticks in {:.2?} ({:.2} Hz, target {})",
                stats.ticks,
                stats.elapsed,
                stats.tick_rate(),
                hills_sim::TICK_HZ
            );
        }
        None => loop {
            let stats = server.run(&never, Some(REPORT_EVERY));
            log::debug!(
                "tick {}: {:.2} Hz, match {:?}",
                server.sim().tick(),
                stats.tick_rate(),
                server.match_state()
            );
        },
    }
    Ok(())
}

/// The `--battle` mode: teams the AI doesn't play attack-move to the center;
/// step as fast as possible until the match is decided or `limit` ticks
/// have run.
fn battle<T: Transport>(server: &mut Server<T>, ai: &[Team], limit: u64) -> Result<()> {
    let center = server.sim().terrain().center();
    for team in [Team::A, Team::B].into_iter().filter(|t| !ai.contains(t)) {
        let player = team.player();
        let units = server
            .sim()
            .units()
            .iter()
            .filter(|u| u.owner == player)
            .map(|u| u.id)
            .collect();
        server.apply_as(
            player,
            &Command::AttackMove {
                units,
                target: center,
            },
        );
    }
    let start = std::time::Instant::now();
    let mut peak_projectiles = 0;
    for _ in 0..limit {
        server.tick();
        peak_projectiles = peak_projectiles.max(server.sim().projectiles().len());
        if server.sim().outcome() != Outcome::Ongoing {
            break;
        }
    }
    let sim = server.sim();
    let survivors = |team: Team| {
        sim.units()
            .iter()
            .filter(|u| u.owner == team.player())
            .count()
    };
    let game_time = sim.tick() as f64 / hills_sim::TICK_HZ as f64;
    let summary = format!(
        "tick {} ({game_time:.1} s of game time, {:.2?} wall time), survivors A {} B {}, \
         at most {peak_projectiles} projectiles in flight",
        sim.tick(),
        start.elapsed(),
        survivors(Team::A),
        survivors(Team::B)
    );
    match sim.outcome() {
        Outcome::Ongoing => bail!("battle undecided after {limit} ticks: {summary}"),
        outcome => log::info!("battle over: {outcome:?} at {summary}"),
    }
    Ok(())
}
