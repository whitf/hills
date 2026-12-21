//! `hills` client binary.
//!
//! The client never runs game rules itself. It sends commands to a server
//! (embedded or remote), receives snapshots, and renders an interpolated
//! view of them. It may read `hills-sim` for shared constants and terrain
//! queries (height/slope lookups for rendering and picking).
//!
//! ```text
//! hills                                   the start menu
//! hills --offline [--seed N] [--battle] [--opponent ai|none]
//! hills --host [port] [--seed N]          host a match (you play blue)
//! hills --join <addr> [--bad-link delay_ms,jitter_ms,loss_pct]
//! hills --screenshot out.png [--seed N] [--ticks N] [--camera x,z,dist] [--select-all] [--paths]
//! ```

mod app;
mod audio;
mod camera;
mod conn;
mod debug_ui;
mod game;
mod gpu;
mod input;
mod match_ui;
mod menu;
mod net;
mod picking;
mod render;
mod screenshot;
mod selection;
mod settings;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use glam::Vec2;

const USAGE: &str = "usage: hills                    (the start menu)\n       \
     hills --offline [--seed N] [--battle] [--opponent ai|none]\n       \
     hills --host [port] [--seed N]\n       \
     hills --join <addr> [--bad-link delay_ms,jitter_ms,loss_pct]\n       \
     hills --screenshot <out.png> [--seed N] [--ticks N] [--camera x,z,dist] [--select-all] \
     [--paths] [--ui menu|menu-notice|connecting|waiting|lobby|starting|hud|away|over|rematch]\n\
     all windowed modes also take --no-vsync";

/// Default scene for `--screenshot`: 3 s after the opening orders.
const DEFAULT_SCREENSHOT_TICKS: u32 = 60;

fn parse_camera(s: &str) -> Result<(Vec2, f32)> {
    let v: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .context("--camera wants x,z,dist")?;
    match v[..] {
        [x, z, d] => Ok((Vec2::new(x, z), d)),
        _ => bail!("--camera wants x,z,dist"),
    }
}

/// `delay_ms,jitter_ms,loss_pct` for `--bad-link`.
fn parse_link(s: &str) -> Result<hills_net::LinkParams> {
    let v: Vec<f64> = s
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .context("--bad-link wants delay_ms,jitter_ms,loss_pct")?;
    match v[..] {
        [delay, jitter, loss]
            if (0.0..=2000.0).contains(&delay)
                && (0.0..=2000.0).contains(&jitter)
                && (0.0..=100.0).contains(&loss) =>
        {
            Ok(hills_net::LinkParams {
                delay: Duration::from_secs_f64(delay / 1000.0),
                jitter: Duration::from_secs_f64(jitter / 1000.0),
                loss: (loss / 100.0) as f32,
            })
        }
        _ => bail!("--bad-link wants delay_ms,jitter_ms,loss_pct (up to 2000, 2000, 100)"),
    }
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();

    let mut seed = 0u64;
    let mut screenshot = None;
    let mut ticks = DEFAULT_SCREENSHOT_TICKS;
    let mut camera = None;
    let mut select_all = false;
    let mut paths = false;
    let mut ui = None;
    let mut vsync = true;
    let mut battle = false;
    let mut opponent = app::Opponent::Ai;
    let mut offline = false;
    let mut host = None;
    let mut join = None;
    let mut bad_link = None;
    let mut it = std::env::args().skip(1).peekable();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .with_context(|| format!("{name} needs a value\n{USAGE}"))
        };
        match arg.as_str() {
            "--seed" => seed = value("--seed")?.parse().context("--seed must be a u64")?,
            "--screenshot" => screenshot = Some(value("--screenshot")?.into()),
            "--ticks" => ticks = value("--ticks")?.parse().context("--ticks must be a u32")?,
            "--camera" => camera = Some(parse_camera(&value("--camera")?)?),
            "--select-all" => select_all = true,
            "--paths" => paths = true,
            "--ui" => {
                let name = value("--ui")?;
                ui = Some(screenshot::UiShot::parse(&name).with_context(|| {
                    format!("--ui takes {}, not {name:?}", screenshot::UI_SHOTS)
                })?);
            }
            "--no-vsync" => vsync = false,
            // These two only make sense offline, so they imply it.
            "--battle" => (battle, offline) = (true, true),
            "--offline" => offline = true,
            "--host" => {
                // The port is optional.
                host = Some(match it.next_if(|a| !a.starts_with('-')) {
                    Some(port) => port.parse().context("--host takes a port number")?,
                    None => hills_net::DEFAULT_PORT,
                });
            }
            "--join" => join = Some(value("--join")?),
            "--bad-link" => bad_link = Some(parse_link(&value("--bad-link")?)?),
            "--opponent" => {
                offline = true;
                opponent = match value("--opponent")?.as_str() {
                    "ai" => app::Opponent::Ai,
                    "none" => app::Opponent::None,
                    other => bail!("--opponent takes ai or none, not {other:?}\n{USAGE}"),
                }
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }

    match screenshot {
        Some(path) => screenshot::run(&screenshot::ScreenshotArgs {
            path,
            seed,
            ticks,
            camera,
            select_all,
            paths,
            ui,
        }),
        None => {
            let start = match (host, join, offline) {
                (Some(_), Some(_), _) => bail!("--host and --join don't go together\n{USAGE}"),
                (Some(_), _, true) | (_, Some(_), true) => {
                    bail!("--battle, --opponent and --offline are for offline play\n{USAGE}")
                }
                (Some(port), None, false) => app::Start::Host(port),
                (None, Some(addr), false) => app::Start::Join { addr, bad_link },
                (None, None, true) => app::Start::Offline,
                (None, None, false) => app::Start::Menu,
            };
            if bad_link.is_some() && !matches!(start, app::Start::Join { .. }) {
                bail!("--bad-link goes with --join\n{USAGE}");
            }
            app::run(app::Options {
                seed,
                vsync,
                battle,
                opponent,
                start,
            })
        }
    }
}
