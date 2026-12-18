//! `hills --screenshot`: render a fixed scene offscreen to a PNG.
//!
//! The server is stepped by tick count on this thread (not by wall clock),
//! and the view is the latest snapshot without interpolation, so the same
//! arguments always give the same image.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use glam::Vec2;
use hills_server::{LocalTransport, OFFLINE_SEATS, Server, ServerConfig};
use hills_sim::Command;

use crate::camera::Projector;
use crate::game::Game;
use crate::gpu::{self, Gpu};
use crate::net::view_of;
use crate::render::{Renderer, Scene};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;

pub struct ScreenshotArgs {
    pub path: PathBuf,
    pub seed: u64,
    /// Sim ticks to run after the opening orders.
    pub ticks: u32,
    /// Camera focus `(x, z)` and distance.
    pub camera: Option<(Vec2, f32)>,
    pub select_all: bool,
}

pub fn run(args: &ScreenshotArgs) -> Result<()> {
    let (transport, conns) = LocalTransport::new(&OFFLINE_SEATS);
    let mut server = Server::new(
        ServerConfig {
            seed: args.seed,
            ..ServerConfig::default()
        },
        transport,
    );
    let mut game = Game::connect(conns, || server.tick())?;
    sync_view(&mut game);

    // Opening orders: both armies advance toward the middle.
    let center = game.terrain.center();
    for (seat, dx) in [(0, -28.0), (1, 28.0)] {
        let player = game.conns[seat].player();
        let units = game
            .view
            .units
            .iter()
            .filter(|u| u.owner == player)
            .map(|u| u.id)
            .collect();
        game.send_as(
            seat,
            Command::Move {
                units,
                target: center + Vec2::new(dx, 0.0),
            },
        )?;
    }
    for _ in 0..args.ticks {
        server.tick();
    }
    sync_view(&mut game);
    if args.select_all {
        game.select_all();
    }
    let (focus, distance) = args
        .camera
        .unwrap_or((game.terrain.center() - Vec2::new(62.0, 0.0), 70.0));
    game.camera.focus = focus;
    game.camera.focus_height = game.terrain.height_at(focus);
    game.camera.distance = distance;

    let gpu = Gpu::new(gpu::instance(None), None)?;
    let image = render(&gpu, &game)?;
    image::save_buffer(
        &args.path,
        &image,
        WIDTH,
        HEIGHT,
        image::ExtendedColorType::Rgba8,
    )
    .with_context(|| format!("writing {}", args.path.display()))?;
    log::info!(
        "wrote {} (tick {})",
        args.path.display(),
        server.sim().tick()
    );
    Ok(())
}

fn sync_view(game: &mut Game) {
    game.poll(Instant::now());
    if let Some(s) = game.buffer.latest() {
        game.view = view_of(s, 0.0);
    }
}

/// Renders the game's current view and reads it back as tightly packed RGBA.
fn render(gpu: &Gpu, game: &Game) -> Result<Vec<u8>> {
    let device = &gpu.device;
    let base = wgpu::TextureFormat::Rgba8Unorm;
    let srgb = base.add_srgb_suffix();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: srgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut renderer = Renderer::new(device, srgb, (WIDTH, HEIGHT), &game.terrain, false);
    let viewport = Vec2::new(WIDTH as f32, HEIGHT as f32);
    let proj = Projector::new(&game.camera, viewport);
    let (units, overlay) = game.scene(Instant::now());
    let scene = Scene {
        view_proj: proj.view_proj,
        camera_pos: game.camera.eye(),
        contours: game.contours,
        wireframe: false,
        units: &units,
        overlay: &overlay,
    };

    let row = WIDTH * 4;
    let padded =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("screenshot readback"),
        size: (padded * HEIGHT) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.draw(device, &gpu.queue, &mut encoder, &view, &scene);
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .context("waiting for the GPU")?;
    rx.recv()
        .context("map callback dropped")?
        .context("mapping readback")?;
    let data = slice.get_mapped_range().context("reading back")?;
    let mut out = Vec::with_capacity((row * HEIGHT) as usize);
    for y in 0..HEIGHT as usize {
        let start = y * padded as usize;
        out.extend_from_slice(&data[start..start + row as usize]);
    }
    Ok(out)
}
