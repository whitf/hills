//! The windowed game: winit 0.30 event loop, surface, input and frames.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glam::Vec2;
use hills_server::{EmbeddedServer, ServerConfig, spawn_embedded};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::camera::Projector;
use crate::debug_ui::{self, DebugStats, DebugToggles, FpsCounter};
use crate::game::Game;
use crate::gpu::{self, Gpu};
use crate::input::{DRAG_THRESHOLD_PX, InputState};
use crate::render::{Renderer, Scene};
use crate::selection::ScreenRect;

pub fn run(seed: u64, vsync: bool) -> Result<()> {
    let event_loop = EventLoop::new().context("opening the window system")?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        seed,
        vsync,
        running: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

struct App {
    seed: u64,
    vsync: bool,
    running: Option<Running>,
    error: Option<anyhow::Error>,
}

/// Everything that exists while the window is open. Fields drop in order:
/// the game (and its connections) before the server, which then joins.
struct Running {
    game: Game,
    egui_renderer: egui_wgpu::Renderer,
    egui_state: egui_winit::State,
    egui_ctx: egui::Context,
    renderer: Renderer,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    /// sRGB view format for the scene; non-sRGB (if available) for egui.
    scene_format: wgpu::TextureFormat,
    egui_format: wgpu::TextureFormat,
    gpu: Gpu,
    window: Arc<Window>,
    input: InputState,
    fps: FpsCounter,
    last_frame: Instant,
    _server: EmbeddedServer,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // winit 0.30 wants the window (and so the GPU surface) created here.
        if self.running.is_some() {
            return;
        }
        match Running::new(event_loop, self.seed, self.vsync) {
            Ok(r) => self.running = Some(r),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(r) = &mut self.running else { return };
        let response = r.egui_state.on_window_event(&r.window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => r.resize(),
            WindowEvent::RedrawRequested => {
                if let Err(e) = r.frame() {
                    self.error = Some(e);
                    event_loop.exit();
                }
            }
            event => r.handle_input(&event, response.consumed),
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(r) = &self.running {
            r.window.request_redraw();
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // Drops the game first, then the embedded server, which joins its
        // thread.
        self.running = None;
    }
}

impl Running {
    fn new(event_loop: &ActiveEventLoop, seed: u64, vsync: bool) -> Result<Self> {
        let window = Arc::new(
            event_loop.create_window(
                Window::default_attributes()
                    .with_title("Hills")
                    .with_inner_size(LogicalSize::new(1600.0, 900.0)),
            )?,
        );
        let instance = gpu::instance(Some(Box::new(event_loop.owned_display_handle())));
        let surface = instance
            .create_surface(window.clone())
            .context("creating the window surface")?;
        let gpu = Gpu::new(instance, Some(&surface))?;

        let size = window.inner_size();
        let mut surface_config = surface
            .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
            .context("the GPU can't present to this window")?;
        let base = surface_config.format.remove_srgb_suffix();
        let caps = surface.get_capabilities(&gpu.adapter);
        // Prefer a non-sRGB surface for egui with an sRGB view for the scene.
        let (format, egui_format) = if caps.formats.contains(&base) {
            (base, base)
        } else {
            (surface_config.format, surface_config.format)
        };
        let scene_format = format.add_srgb_suffix();
        surface_config.format = format;
        surface_config.present_mode = if vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        surface_config.view_formats = if scene_format != format {
            vec![scene_format]
        } else {
            vec![]
        };
        surface.configure(&gpu.device, &surface_config);
        log::info!(
            "surface {}×{} {:?} (scale {}), {:?}",
            surface_config.width,
            surface_config.height,
            surface_config.format,
            window.scale_factor(),
            surface_config.present_mode
        );

        let mut server = spawn_embedded(ServerConfig {
            seed,
            // Offline play: live tuning and restart are allowed.
            allow_debug: true,
            ..ServerConfig::default()
        })?;
        let conns = std::mem::take(&mut server.connections);
        let game = Game::connect(conns, || std::thread::sleep(Duration::from_millis(5)))?;

        let renderer = Renderer::new(
            &gpu.device,
            scene_format,
            (surface_config.width, surface_config.height),
            &game.terrain,
            gpu.wireframe,
        );
        let egui_ctx = egui::Context::default();
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        // egui draws in its own single-sample pass after the MSAA resolve.
        let egui_renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            egui_format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                ..Default::default()
            },
        );
        Ok(Self {
            game,
            egui_renderer,
            egui_state,
            egui_ctx,
            renderer,
            surface,
            surface_config,
            scene_format,
            egui_format,
            gpu,
            window,
            input: InputState {
                focused: true,
                ..Default::default()
            },
            fps: FpsCounter::default(),
            last_frame: Instant::now(),
            _server: server,
        })
    }

    fn viewport(&self) -> Vec2 {
        Vec2::new(
            self.surface_config.width as f32,
            self.surface_config.height as f32,
        )
    }

    fn resize(&mut self) {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.surface_config.width = size.width;
        self.surface_config.height = size.height;
        self.surface
            .configure(&self.gpu.device, &self.surface_config);
        self.renderer
            .resize(&self.gpu.device, (size.width, size.height));
    }

    fn egui_wants_pointer(&self) -> bool {
        self.egui_ctx.egui_wants_pointer_input() || self.egui_ctx.is_pointer_over_egui()
    }

    fn handle_input(&mut self, event: &WindowEvent, egui_consumed: bool) {
        let now = Instant::now();
        let proj = Projector::new(&self.game.camera, self.viewport());
        match event {
            WindowEvent::Focused(f) => {
                self.input.focused = *f;
                if !f {
                    self.input.keys.clear();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.input.shift = m.state().shift_key(),
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                match event.state {
                    ElementState::Pressed if !egui_consumed => {
                        if code == KeyCode::Escape {
                            self.game.selection.clear();
                        }
                        self.input.keys.insert(code);
                    }
                    ElementState::Pressed => {}
                    ElementState::Released => {
                        self.input.keys.remove(&code);
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Already physical pixels.
                self.input.cursor_moved(position.x, position.y);
            }
            WindowEvent::CursorLeft { .. } => self.input.cursor = None,
            WindowEvent::MouseWheel { delta, .. }
                if !egui_consumed && !self.egui_wants_pointer() =>
            {
                self.input.scroll += match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 50.0,
                };
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(cursor) = self.input.cursor else {
                    return;
                };
                let over_ui = egui_consumed || self.egui_wants_pointer();
                match (button, state) {
                    (MouseButton::Left, ElementState::Pressed) if !over_ui => {
                        self.input.drag_start = Some(cursor);
                    }
                    // Releases always end a drag, even over the UI.
                    (MouseButton::Left, ElementState::Released) => {
                        if let Some(start) = self.input.drag_start.take() {
                            let add = self.input.shift;
                            if start.distance(cursor) < DRAG_THRESHOLD_PX {
                                self.game.click_select(&proj, cursor, add);
                            } else {
                                self.game.box_select(
                                    &proj,
                                    ScreenRect::from_corners(start, cursor),
                                    add,
                                );
                            }
                        }
                    }
                    (MouseButton::Right, ElementState::Pressed) if !over_ui => {
                        if let Some(ground) = self.game.ground_at(&proj, cursor) {
                            self.game.order_move(Vec2::new(ground.x, ground.z), now);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn frame(&mut self) -> Result<()> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.fps.tick(dt);

        if !self.game.poll(now) {
            bail!("the embedded server stopped");
        }
        let viewport = self.viewport();
        let game = &mut self.game;
        game.camera.zoom(std::mem::take(&mut self.input.scroll));
        let pan = self.input.pan(viewport, game.camera.params.edge_pan_px);
        game.camera.update(dt, pan, &game.terrain);
        game.update_view(now);
        let proj = Projector::new(&game.camera, viewport);

        // UI.
        let cursor_ground = self.input.cursor.and_then(|c| game.ground_at(&proj, c));
        let stats = DebugStats {
            fps: self.fps.fps,
            frame_ms: self.fps.frame_ms,
            cpu_ms: self.fps.cpu_ms,
            viewport: (self.surface_config.width, self.surface_config.height),
            units: game.view.units.len(),
            sim_tick: game.buffer.latest().map(|s| s.tick),
            render_tick: game.view.server_time * hills_sim::TICK_HZ as f64,
            buffered: game.buffer.len(),
            interp_delay_ms: game.buffer.params().interp_delay * 1000.0,
            lag_ms: game.buffer.lag(now).as_secs_f64() * 1000.0,
            underruns: game.buffer.underruns,
            clock_snaps: game.buffer.snaps,
            cursor: cursor_ground.map(|p| {
                let g = game.terrain.gradient_at(Vec2::new(p.x, p.z));
                (p, g.length().atan().to_degrees())
            }),
        };
        let mut seat = game.active_seat();
        let seats = game.conns.len();
        let drag = self
            .input
            .drag_start
            .zip(self.input.cursor)
            .map(|(a, b)| ScreenRect::from_corners(a, b))
            .filter(|r| r.size().max_element() >= DRAG_THRESHOLD_PX);
        let raw_input = self.egui_state.take_egui_input(&self.window);
        let wireframe_supported = self.renderer.wireframe_supported();
        let mut output = self.egui_ctx.run_ui(raw_input, |ui| {
            let ctx = ui.ctx().clone();
            debug_ui::show(
                &ctx,
                &stats,
                DebugToggles {
                    contours: &mut game.contours,
                    wireframe: &mut game.wireframe,
                    wireframe_supported,
                    seat: &mut seat,
                    seats,
                },
            );
            if let Some(rect) = drag {
                // Physical pixels → egui points, only for drawing.
                let ppp = ctx.pixels_per_point();
                let r = egui::Rect::from_min_max(
                    egui::pos2(rect.min.x / ppp, rect.min.y / ppp),
                    egui::pos2(rect.max.x / ppp, rect.max.y / ppp),
                );
                let painter = ctx.debug_painter();
                painter.rect_filled(
                    r,
                    0.0,
                    egui::Color32::from_rgba_unmultiplied(80, 255, 110, 30),
                );
                painter.rect_stroke(
                    r,
                    0.0,
                    egui::Stroke::new(1.0, egui::Color32::from_rgb(80, 255, 110)),
                    egui::StrokeKind::Inside,
                );
            }
        });
        game.set_active_seat(seat);
        self.egui_state
            .handle_platform_output(&self.window, output.platform_output);
        let paint_jobs = self
            .egui_ctx
            .tessellate(output.shapes, output.pixels_per_point);
        // egui panics if texture deltas are dropped unapplied, so take them
        // all now: uploads before painting, frees after (or right away on a
        // skipped frame).
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in deltas {
                self.egui_renderer
                    .update_texture(&self.gpu.device, &self.gpu.queue, id, &delta);
            }
        }
        let to_free: Vec<_> = output.textures_delta.free.drain().collect();
        let free_textures = |r: &mut egui_wgpu::Renderer| {
            for id in &to_free {
                r.free_texture(id);
            }
        };

        // Acquire the frame.
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                // Use it, then reconfigure for the next frame.
                self.surface
                    .configure(&self.gpu.device, &self.surface_config);
                t
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                free_textures(&mut self.egui_renderer);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                free_textures(&mut self.egui_renderer);
                self.resize();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => bail!("surface validation error"),
        };
        let view_as = |format| {
            frame.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                ..Default::default()
            })
        };
        let scene_view = view_as(self.scene_format);
        let egui_view = view_as(self.egui_format);

        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let mut encoder = device.create_command_encoder(&Default::default());
        let (units, overlay) = self.game.scene(now);
        self.renderer.draw(
            device,
            queue,
            &mut encoder,
            &scene_view,
            &Scene {
                view_proj: proj.view_proj,
                camera_pos: self.game.camera.eye(),
                contours: self.game.contours,
                wireframe: self.game.wireframe,
                units: &units,
                overlay: &overlay,
            },
        );

        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.surface_config.width, self.surface_config.height],
            pixels_per_point: output.pixels_per_point,
        };
        let extra =
            self.egui_renderer
                .update_buffers(device, queue, &mut encoder, &paint_jobs, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &egui_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.egui_renderer.render(&mut pass, &paint_jobs, &screen);
        }
        queue.submit(extra.into_iter().chain([encoder.finish()]));
        self.fps.cpu(now.elapsed().as_secs_f32() * 1000.0);
        self.window.pre_present_notify();
        queue.present(frame);
        free_textures(&mut self.egui_renderer);
        Ok(())
    }
}
