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

use crate::camera::Projector;
use crate::debug_ui;
use crate::game::Game;
use crate::gpu::{self, Gpu};
use crate::menu::{self, MenuState};
use crate::net::view_of;
use crate::render::{Renderer, Scene};
use hills_proto::{EndReason, MatchState, Roster, SeatInfo, SeatStatus};
use hills_sim::{Outcome, Team};

use crate::match_ui::{self, Hud, Lobby, MatchResult};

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
    /// Draw the selected units' paths (the debug overlay).
    pub paths: bool,
    /// Draw one of the UI screens on top (or in place of the scene).
    pub ui: Option<UiShot>,
}

/// A UI screen to render, for checking how it looks without a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiShot {
    Menu,
    /// The menu after a failed join.
    MenuNotice,
    Connecting,
    /// The host's lobby while waiting for an opponent.
    Waiting,
    /// The lobby with both players in, one of them ready.
    Lobby,
    /// The lobby during the countdown.
    Starting,
    /// A match in progress: just the HUD.
    Hud,
    /// The banner while the other player has dropped out.
    Away,
    /// The result after a forfeit, the other player gone.
    Over,
    /// The result after time ran out, the other player asking for a
    /// rematch.
    Rematch,
}

/// The names `--ui` takes, for messages.
pub const UI_SHOTS: &str =
    "menu, menu-notice, connecting, waiting, lobby, starting, hud, away, over or rematch";

impl UiShot {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "menu" => Self::Menu,
            "menu-notice" => Self::MenuNotice,
            "connecting" => Self::Connecting,
            "waiting" => Self::Waiting,
            "lobby" => Self::Lobby,
            "starting" => Self::Starting,
            "hud" => Self::Hud,
            "away" => Self::Away,
            "over" => Self::Over,
            "rematch" => Self::Rematch,
            _ => return None,
        })
    }

    /// Whether the match is drawn behind it.
    fn over_scene(self) -> bool {
        !matches!(self, Self::Menu | Self::MenuNotice | Self::Connecting)
    }

    fn draw(self, ctx: &egui::Context, game: &Game) {
        let seat = |status, ready, rematch| SeatInfo {
            status,
            name: String::new(),
            ready,
            rematch,
        };
        let here = SeatStatus::Here;
        let lobby = |state, starts_in, blue_ready, red: SeatInfo| {
            let roster = Roster {
                seats: [seat(here, blue_ready, false), red],
            };
            match_ui::lobby(
                ctx,
                &Lobby {
                    roster: &roster,
                    me: Some(Team::A),
                    map_seed: game.map_seed,
                    state,
                    starts_in,
                    share: Some("192.168.1.20:47800"),
                },
            );
        };
        let result = |outcome, reason, red: SeatInfo| {
            let roster = Roster {
                seats: [seat(here, false, false), red],
            };
            match_ui::result(
                ctx,
                &MatchResult {
                    outcome,
                    reason,
                    roster: &roster,
                    mine: &[Team::A.player()],
                },
            );
        };
        if self.over_scene() {
            match_ui::hud(
                ctx,
                &Hud {
                    tallies: match_ui::tally(&game.view),
                    ticks_left: game.ticks_left(),
                    selected: game.selection.ids().len(),
                    me: Some(Team::A),
                },
            );
        }
        match self {
            Self::Menu => {
                menu::show(ctx, &mut MenuState::default());
            }
            Self::MenuNotice => {
                let mut state = MenuState {
                    notice: Some("Couldn't join: no answer from the server".into()),
                    ..MenuState::default()
                };
                menu::show(ctx, &mut state);
            }
            Self::Connecting => {
                menu::connecting(ctx, "192.168.1.20", false);
            }
            Self::Waiting => lobby(
                MatchState::Waiting,
                None,
                false,
                seat(SeatStatus::Empty, false, false),
            ),
            Self::Lobby => lobby(MatchState::Lobby, None, false, seat(here, true, false)),
            Self::Starting => lobby(
                MatchState::Starting { ticks: 60 },
                Some(3.0),
                true,
                seat(here, true, false),
            ),
            Self::Hud => {}
            Self::Away => debug_ui::status(ctx, &match_ui::away_text(Team::B, 24.0)),
            Self::Over => result(
                Outcome::Won(Team::A),
                EndReason::Forfeit,
                seat(SeatStatus::Empty, false, false),
            ),
            Self::Rematch => result(
                Outcome::Won(Team::B),
                EndReason::TimeUp,
                seat(here, false, true),
            ),
        }
    }
}

pub fn run(args: &ScreenshotArgs) -> Result<()> {
    let (transport, conns) = LocalTransport::new(&OFFLINE_SEATS);
    let mut server = Server::new(
        ServerConfig {
            seed: args.seed,
            // The path overlay is a debug message.
            allow_debug: args.paths,
            ..ServerConfig::default()
        },
        transport,
    );
    let mut game = Game::connect(conns, || server.tick())?;
    sync_view(&mut game)?;

    // Opening orders: both armies attack-move to the middle and fight.
    game.order_battle()?;
    game.set_show_paths(args.paths)?;
    for _ in 0..args.ticks {
        server.tick();
    }
    sync_view(&mut game)?;
    if args.select_all {
        game.select_all();
    }
    let (focus, distance) = args
        .camera
        .unwrap_or((game.map.terrain().center() - Vec2::new(62.0, 0.0), 70.0));
    game.camera.focus = focus;
    game.camera.focus_height = game.map.terrain().height_at(focus);
    game.camera.distance = distance;

    let gpu = Gpu::new(gpu::instance(None), None)?;
    let image = render(&gpu, &game, args.ui)?;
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

fn sync_view(game: &mut Game) -> Result<()> {
    game.poll(Instant::now())?;
    if let Some(s) = game.buffer.latest() {
        game.view = view_of(s, 0.0);
    }
    Ok(())
}

/// Renders the game's current view and reads it back as tightly packed RGBA.
fn render(gpu: &Gpu, game: &Game, ui: Option<UiShot>) -> Result<Vec<u8>> {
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
    let mut renderer = Renderer::new(
        device,
        srgb,
        (WIDTH, HEIGHT),
        &gpu.queue,
        &game.map,
        game.config.map.deep_depth,
        false,
    );
    let viewport = Vec2::new(WIDTH as f32, HEIGHT as f32);
    let proj = Projector::new(&game.camera, viewport);
    let (units, overlay) = game.scene(Instant::now(), game.camera.eye());
    let scene = Scene {
        view_proj: proj.view_proj,
        camera_pos: game.camera.eye(),
        contours: game.contours,
        shadows: game.shadows,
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
    let draw_scene = ui.is_none_or(UiShot::over_scene);
    if draw_scene {
        renderer.draw(device, &gpu.queue, &mut encoder, &view, &scene);
    }
    if let Some(ui) = ui {
        let ctx = egui::Context::default();
        let input = |time| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH as f32, HEIGHT as f32),
            )),
            time: Some(time),
            ..Default::default()
        };
        // Twice, seconds apart: windows find their size on the first pass
        // and have finished fading in by the second. The first pass's
        // textures (the font atlas) still count.
        let mut first = ctx.run_ui(input(0.0), |u| ui.draw(u.ctx(), game));
        let mut output = ctx.run_ui(input(5.0), |u| ui.draw(u.ctx(), game));
        let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
        let mut egui_renderer = egui_wgpu::Renderer::new(
            device,
            srgb,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                ..Default::default()
            },
        );
        // egui panics if texture deltas are dropped unapplied, so drain
        // them. Nothing is painted after this frame, so frees are moot.
        for delta in [&mut first.textures_delta, &mut output.textures_delta] {
            for (id, images) in delta.set.drain() {
                for image in images {
                    egui_renderer.update_texture(device, &gpu.queue, id, &image);
                }
            }
            delta.free.clear();
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [WIDTH, HEIGHT],
            pixels_per_point: output.pixels_per_point,
        };
        egui_renderer.update_buffers(device, &gpu.queue, &mut encoder, &jobs, &screen);
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if draw_scene {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(crate::app::BACKDROP)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        egui_renderer.render(&mut pass, &jobs, &screen);
    }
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
