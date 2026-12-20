//! `hills` client binary.
//!
//! The client never runs game rules itself. It sends commands to a server
//! (embedded or remote), receives snapshots, and renders an interpolated
//! view of them. It may read `hills-sim` for shared constants and terrain
//! queries (height/slope lookups for rendering and picking).
//!
//! ```text
//! hills [--seed N] [--no-vsync] [--battle] [--opponent ai|none]
//! hills --screenshot out.png [--seed N] [--ticks N] [--camera x,z,dist] [--select-all] [--paths]
//! ```

mod app;
mod camera;
mod debug_ui;
mod game;
mod gpu;
mod input;
mod net;
mod picking;
mod render;
mod screenshot;
mod selection;

use anyhow::{Context, Result, bail};
use glam::Vec2;

const USAGE: &str = "usage: hills [--seed N] [--no-vsync] [--battle] [--opponent ai|none]\n       \
     hills --screenshot <out.png> [--seed N] [--ticks N] [--camera x,z,dist] [--select-all] [--paths]";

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
    let mut vsync = true;
    let mut battle = false;
    let mut opponent = app::Opponent::Ai;
    let mut it = std::env::args().skip(1);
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
            "--no-vsync" => vsync = false,
            "--battle" => battle = true,
            "--opponent" => {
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
        }),
        None => app::run(app::Options {
            seed,
            vsync,
            battle,
            opponent,
        }),
    }
}
