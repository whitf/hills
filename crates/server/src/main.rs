//! Headless dedicated server.
//!
//! ```text
//! hills-server [--seed <u64>] [--ticks <N>]
//! ```
//!
//! M1 has no network transport yet, so the server runs with no seats: it
//! steps the sim at the fixed rate and logs the achieved tick rate. With
//! `--ticks` it exits after that many ticks (used in CI).

use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, bail};
use hills_server::{LocalTransport, Server, ServerConfig};

const USAGE: &str = "usage: hills-server [--seed <u64>] [--ticks <N>]";

/// Ticks between rate reports when running without `--ticks`.
const REPORT_EVERY: u64 = 10 * hills_sim::TICK_HZ as u64;

struct Args {
    seed: u64,
    ticks: Option<u64>,
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        seed: 0,
        ticks: None,
    };
    let mut it = std::env::args().skip(1);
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
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    Ok(args)
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = parse_args()?;
    let (transport, _connections) = LocalTransport::new(&[]);
    let config = ServerConfig {
        seed: args.seed,
        ..ServerConfig::default()
    };
    let mut server = Server::new(config, transport);
    log::info!(
        "hills-server: protocol v{}, {} Hz, seed {}, terrain hash {:016x}",
        hills_proto::PROTOCOL_VERSION,
        hills_sim::TICK_HZ,
        args.seed,
        server.sim().terrain().content_hash()
    );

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
            log::info!("tick {}: {:.2} Hz", server.sim().tick(), stats.tick_rate());
        },
    }
    Ok(())
}
