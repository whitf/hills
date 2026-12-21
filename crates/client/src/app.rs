//! The windowed game: winit 0.30 event loop, surface, input and frames.
//!
//! The window shows one of three things: the start menu, a "connecting"
//! screen while a join is in progress, or a match (a [`Session`]). Offline
//! play, hosting and joining all end up as a session; they differ in what
//! is behind the game's connection.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glam::{Mat4, Vec2};
use hills_net::{LinkParams, PlayerKey};
use hills_proto::{ClientMsg, MATCH_FULL, MatchState};
use hills_server::{
    AiConfig, EmbeddedServer, MatchRules, NetConfig, Seat, ServerConfig, spawn_embedded, spawn_host,
};
use hills_sim::SimConfig;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowId};

use crate::audio::Audio;
use crate::camera::Projector;
use crate::conn::{Joining, PendingJoin};
use crate::debug_ui::{self, DebugStats, DebugToggles, FpsCounter, OfflineToggles, TuningPanel};
use crate::game::Game;
use crate::gpu::{self, Gpu};
use crate::input::{ClickMode, ClickTracker, DRAG_THRESHOLD_PX, InputState, group_key};
use crate::match_ui::{self, Hud, Lobby, LobbyChoice, MatchResult, ResultChoice};
use crate::menu::{self, MenuChoice, MenuState};
use crate::render::{Renderer, Scene, mesh};
use crate::selection::ScreenRect;
use crate::settings::Settings;

/// Behind the menu and the connecting screen (linear RGB).
pub const BACKDROP: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.07,
    b: 0.06,
    a: 1.0,
};

/// A join that is told the match is full keeps trying for this long: a
/// player who dropped out can be back before the server has noticed they
/// were gone.
const JOIN_RETRY_FOR: Duration = Duration::from_secs(15);
const JOIN_RETRY_EVERY: Duration = Duration::from_secs(1);

/// Window options from the command line.
#[derive(Clone)]
pub struct Options {
    pub seed: u64,
    pub vsync: bool,
    /// Offline: start with your army attack-moving to the center (and
    /// red's too, without the AI).
    pub battle: bool,
    pub opponent: Opponent,
    pub start: Start,
}

/// What the window opens on.
#[derive(Clone, Debug, PartialEq)]
pub enum Start {
    Menu,
    /// Straight into an offline match.
    Offline,
    /// Host a match on this UDP port.
    Host(u16),
    /// Join the match at `addr`, optionally through a simulated bad link.
    Join {
        addr: String,
        bad_link: Option<LinkParams>,
    },
}

/// Who plays red in offline play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opponent {
    /// The embedded server's AI.
    Ai,
    /// Nobody: red only shoots what comes into range, and the debug panel
    /// can switch you to it (the M2 sandbox).
    None,
}

/// Starts an embedded server for an offline match and connects to it.
/// With an AI opponent the game holds only blue's seat.
fn start_match(
    seed: u64,
    opponent: Opponent,
    mut sim: SimConfig,
) -> Result<(EmbeddedServer, Game)> {
    if opponent == Opponent::None {
        // The sandbox is for trying things out: no clock.
        sim.limits.time_limit = 0.0;
    }
    let mut server = spawn_embedded(ServerConfig {
        seed,
        sim,
        // Offline play: live tuning and restart are allowed.
        allow_debug: true,
        seats: match opponent {
            Opponent::Ai => [Seat::Human, Seat::Ai(AiConfig::default())],
            Opponent::None => [Seat::Human, Seat::Human],
        },
        ..ServerConfig::default()
    })?;
    let mut conns = std::mem::take(&mut server.connections);
    if opponent == Opponent::Ai {
        // The AI holds red's seat; we only play blue.
        conns.truncate(1);
    }
    log::info!("opponent: {opponent:?}");
    let game = Game::connect(conns, || std::thread::sleep(Duration::from_millis(5)))?;
    Ok((server, game))
}

/// Starts a listen server on `port` and connects to it as blue.
fn host_match(seed: u64, port: u16) -> Result<(EmbeddedServer, Game)> {
    let addr: SocketAddr = (Ipv4Addr::UNSPECIFIED, port).into();
    let mut server = spawn_host(
        ServerConfig {
            seed,
            rules: MatchRules::networked(),
            ..ServerConfig::default()
        },
        addr,
        NetConfig::default(),
    )
    .with_context(|| format!("can't listen on UDP port {port}"))?;
    let conns = std::mem::take(&mut server.connections);
    let game = Game::connect(conns, || std::thread::sleep(Duration::from_millis(5)))?;
    Ok((server, game))
}

/// This machine's address on the local network, for telling the other
/// player where to join. Asks the OS which interface it would use to reach
/// the outside; nothing is sent.
fn lan_ip() -> Option<std::net::IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // A reserved documentation address: only the route matters.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

pub fn run(options: Options) -> Result<()> {
    let event_loop = EventLoop::new().context("opening the window system")?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        options,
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
    options: Options,
    running: Option<Running>,
    error: Option<anyhow::Error>,
}

/// A match on screen. Fields drop in order: the game (and its connections)
/// before the server, which then joins its thread.
struct Session {
    game: Game,
    renderer: Renderer,
    tuning: TuningPanel,
    kind: Kind,
    /// The [`Game::map_version`] the renderer was built for.
    map_version: u32,
    /// The embedded server, when we run one (offline and hosting).
    server: Option<EmbeddedServer>,
}

/// The join being attempted, for trying again while the match is full.
struct JoinAttempt {
    addr: String,
    bad_link: Option<LinkParams>,
    since: Instant,
    /// The server has said the match is full.
    full: bool,
    /// When to try again after that.
    retry_at: Option<Instant>,
}

enum Kind {
    Offline {
        /// Who plays red now, and who will after the next restart (the
        /// debug panel's choice).
        opponent: Opponent,
        next_opponent: Opponent,
    },
    Host {
        /// Where the other player can join, for the waiting banner.
        share: String,
    },
    Join,
}

/// Everything that exists while the window is open.
struct Running {
    /// The match on screen, if any. Without one: the connecting screen
    /// while `joining`, else the menu.
    session: Option<Session>,
    joining: Option<PendingJoin>,
    /// Set from the start of a join until it succeeds or is given up.
    attempt: Option<JoinAttempt>,
    /// Who we are to a server we join (see [`PlayerKey`]).
    player_key: PlayerKey,
    menu: MenuState,
    options: Options,
    egui_renderer: egui_wgpu::Renderer,
    egui_state: egui_winit::State,
    egui_ctx: egui::Context,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    /// sRGB view format for the scene; non-sRGB (if available) for egui.
    scene_format: wgpu::TextureFormat,
    egui_format: wgpu::TextureFormat,
    gpu: Gpu,
    window: Arc<Window>,
    input: InputState,
    click_mode: ClickMode,
    clicks: ClickTracker,
    audio: Audio,
    /// The volume changed and hasn't been saved yet.
    volume_unsaved: bool,
    /// Whether the crosshair cursor is showing.
    crosshair: bool,
    fps: FpsCounter,
    last_frame: Instant,
}

/// What a frame asks of the event loop.
#[derive(PartialEq)]
enum Flow {
    Continue,
    Quit,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // winit 0.30 wants the window (and so the GPU surface) created here.
        if self.running.is_some() {
            return;
        }
        match Running::new(event_loop, self.options.clone()) {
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
            WindowEvent::RedrawRequested => match r.frame() {
                Ok(Flow::Continue) => {}
                Ok(Flow::Quit) => event_loop.exit(),
                Err(e) => {
                    self.error = Some(e);
                    event_loop.exit();
                }
            },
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
    fn new(event_loop: &ActiveEventLoop, options: Options) -> Result<Self> {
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
        surface_config.present_mode = if options.vsync {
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
        let settings = Settings::load();
        let mut running = Self {
            session: None,
            joining: None,
            attempt: None,
            player_key: crate::settings::player_key(),
            audio: Audio::new(&mesh::assets_dir(), settings.volume),
            volume_unsaved: false,
            menu: MenuState::from(&settings),
            egui_renderer,
            egui_state,
            egui_ctx,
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
            click_mode: ClickMode::default(),
            clicks: ClickTracker::default(),
            crosshair: false,
            fps: FpsCounter::default(),
            last_frame: Instant::now(),
            options,
        };
        // A start that fails (port taken, bad address) lands on the menu
        // with the reason.
        let started = match running.options.start.clone() {
            Start::Menu => Ok(()),
            Start::Offline => running.start_offline(),
            Start::Host(port) => running.start_host(port),
            Start::Join { addr, bad_link } => running.start_join(&addr, bad_link),
        };
        if let Err(e) = started {
            log::error!("{e:#}");
            running.menu.notice = Some(format!("{e:#}"));
        }
        Ok(running)
    }

    /// Puts a match on screen.
    fn open(&mut self, game: Game, kind: Kind, server: Option<EmbeddedServer>) {
        let renderer = Renderer::new(
            &self.gpu.device,
            self.scene_format,
            (self.surface_config.width, self.surface_config.height),
            &self.gpu.queue,
            &game.map,
            game.config.map.deep_depth,
            self.gpu.wireframe,
        );
        self.session = Some(Session {
            tuning: TuningPanel::new(&game.config),
            map_version: game.map_version,
            game,
            renderer,
            kind,
            server,
        });
        self.joining = None;
        self.attempt = None;
        self.menu.notice = None;
        self.click_mode = ClickMode::default();
        self.input.drag_start = None;
    }

    fn start_offline(&mut self) -> Result<()> {
        let opponent = self.options.opponent;
        let (server, mut game) = start_match(self.options.seed, opponent, SimConfig::default())?;
        if self.options.battle {
            game.update_view(Instant::now());
            game.order_battle()?;
        }
        let kind = Kind::Offline {
            opponent,
            next_opponent: opponent,
        };
        self.open(game, kind, Some(server));
        Ok(())
    }

    fn start_host(&mut self, port: u16) -> Result<()> {
        let (server, game) = host_match(self.options.seed, port)?;
        let port = server.addr.map_or(port, |a| a.port());
        let share = match lan_ip() {
            Some(ip) => SocketAddr::new(ip, port).to_string(),
            None => format!("this computer's address, port {port}"),
        };
        log::info!("hosting; the other player joins at {share} (UDP)");
        self.open(game, Kind::Host { share }, Some(server));
        Ok(())
    }

    fn start_join(&mut self, addr: &str, bad_link: Option<LinkParams>) -> Result<()> {
        self.joining = Some(PendingJoin::start(addr, self.player_key, bad_link)?);
        self.attempt = Some(JoinAttempt {
            addr: addr.to_string(),
            bad_link,
            since: Instant::now(),
            full: false,
            retry_at: None,
        });
        self.menu.notice = None;
        Ok(())
    }

    /// Applies the volume slider, and saves the setting once the slider
    /// is let go.
    fn follow_volume(&mut self) {
        if self.menu.volume != self.audio.volume() {
            self.audio.set_volume(self.menu.volume);
            self.volume_unsaved = true;
        }
        if self.volume_unsaved && !self.egui_ctx.input(|i| i.pointer.any_down()) {
            self.volume_unsaved = false;
            self.menu.settings().save();
        }
    }

    /// The match on screen got a new map (a re-roll or a rematch): the
    /// renderer's terrain and models are for the old one.
    fn follow_new_map(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        if session.map_version == session.game.map_version {
            return;
        }
        session.renderer = Renderer::new(
            &self.gpu.device,
            self.scene_format,
            (self.surface_config.width, self.surface_config.height),
            &self.gpu.queue,
            &session.game.map,
            session.game.config.map.deep_depth,
            self.gpu.wireframe,
        );
        session.map_version = session.game.map_version;
        session.tuning = TuningPanel::new(&session.game.config);
        self.click_mode = ClickMode::default();
        self.input.drag_start = None;
    }

    /// Ends the match on screen (or the join in progress) and shows the
    /// menu, with `notice` if there is something to tell.
    fn leave(&mut self, notice: Option<String>) {
        // Dropping the session says goodbye: a joiner tells the server, a
        // host's server tells the joiner.
        self.session = None;
        self.joining = None;
        self.attempt = None;
        if let Some(notice) = &notice {
            log::info!("{notice}");
        }
        self.menu.notice = notice;
        self.click_mode = ClickMode::default();
        self.input.drag_start = None;
        if std::mem::take(&mut self.crosshair) {
            self.window.set_cursor(CursorIcon::Default);
        }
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
        if let Some(session) = &mut self.session {
            session
                .renderer
                .resize(&self.gpu.device, (size.width, size.height));
        }
    }

    fn egui_wants_pointer(&self) -> bool {
        self.egui_ctx.egui_wants_pointer_input() || self.egui_ctx.is_pointer_over_egui()
    }

    fn handle_input(&mut self, event: &WindowEvent, egui_consumed: bool) {
        let now = Instant::now();
        let viewport = self.viewport();
        let over_egui = self.egui_wants_pointer();
        // The menu and the connecting screen are all egui.
        let Some(session) = &mut self.session else {
            return;
        };
        let game = &mut session.game;
        let proj = Projector::new(&game.camera, viewport);
        match event {
            WindowEvent::Focused(f) => {
                self.input.focused = *f;
                if !f {
                    self.input.keys.clear();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.input.shift = m.state().shift_key();
                self.input.ctrl = m.state().control_key();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                match event.state {
                    ElementState::Pressed if !egui_consumed => {
                        if !event.repeat {
                            // Order and UI keys. Panning keys are read
                            // from `input.keys` each frame.
                            match code {
                                KeyCode::Escape => {
                                    if !self.click_mode.cancel() {
                                        game.selection.clear();
                                    }
                                }
                                KeyCode::KeyA => {
                                    self.click_mode.arm(!game.selection.ids().is_empty());
                                }
                                KeyCode::KeyS => {
                                    game.order_stop();
                                }
                                KeyCode::KeyH => {
                                    game.order_hold();
                                }
                                KeyCode::F2 if matches!(session.kind, Kind::Offline { .. }) => {
                                    session.tuning.open = !session.tuning.open;
                                }
                                _ => match group_key(code) {
                                    Some(n) if self.input.ctrl => game.set_group(n),
                                    Some(n) => game.select_group(n, self.input.shift, now),
                                    None => {}
                                },
                            }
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
            WindowEvent::MouseWheel { delta, .. } if !egui_consumed && !over_egui => {
                self.input.scroll += match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 50.0,
                };
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(cursor) = self.input.cursor else {
                    return;
                };
                let over_ui = egui_consumed || over_egui;
                match (button, state) {
                    (MouseButton::Left, ElementState::Pressed) if !over_ui => {
                        match self.click_mode.left_press() {
                            ClickMode::AttackMove => {
                                if let Some(g) = game.ground_at(&proj, cursor) {
                                    game.order_attack_move(Vec2::new(g.x, g.z), now);
                                }
                            }
                            ClickMode::Select => self.input.drag_start = Some(cursor),
                        }
                    }
                    // Releases always end a drag, even over the UI.
                    (MouseButton::Left, ElementState::Released) => {
                        if let Some(start) = self.input.drag_start.take() {
                            let add = self.input.shift;
                            if start.distance(cursor) < DRAG_THRESHOLD_PX {
                                let double = self.clicks.click(cursor, now);
                                let hit = game.click_select(&proj, cursor, add);
                                // A double click on a unit takes all of
                                // them on screen.
                                if double && hit.is_some() {
                                    game.select_visible(&proj, viewport, add);
                                }
                            } else {
                                game.box_select(
                                    &proj,
                                    ScreenRect::from_corners(start, cursor),
                                    add,
                                );
                            }
                        }
                    }
                    // A right click cancels an armed attack-move; otherwise
                    // it orders an attack (on an enemy) or a move.
                    (MouseButton::Right, ElementState::Pressed)
                        if !over_ui && !self.click_mode.cancel() =>
                    {
                        game.order_right_click(&proj, cursor, now);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn frame(&mut self) -> Result<Flow> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.fps.tick(dt);
        self.follow_volume();

        // A join in progress: has the server answered?
        if let Some(pending) = self.joining.take() {
            match pending.poll() {
                Ok(Joining::Waiting(pending)) => self.joining = Some(pending),
                Ok(Joining::Welcomed(conn, welcome)) => match Game::joined(conn, welcome) {
                    Ok(game) => self.open(game, Kind::Join, None),
                    Err(e) => self.leave(Some(format!("Couldn't join: {e:#}"))),
                },
                Err(lost) => match &mut self.attempt {
                    Some(attempt)
                        if lost.0.contains(MATCH_FULL)
                            && attempt.since.elapsed() < JOIN_RETRY_FOR =>
                    {
                        attempt.full = true;
                        attempt.retry_at = Some(now + JOIN_RETRY_EVERY);
                    }
                    _ => self.leave(Some(format!("Couldn't join: {lost}"))),
                },
            }
        }
        if let Some(attempt) = &mut self.attempt
            && attempt.retry_at.is_some_and(|at| now >= at)
        {
            attempt.retry_at = None;
            match PendingJoin::start(&attempt.addr, self.player_key, attempt.bad_link) {
                Ok(pending) => self.joining = Some(pending),
                Err(e) => self.leave(Some(format!("Couldn't join: {e:#}"))),
            }
        }
        // A match whose server has gone or sent us away ends here.
        let lost = self
            .session
            .as_mut()
            .and_then(|session| session.game.poll(now).err());
        if let Some(lost) = lost {
            self.leave(Some(format!("The match ended: {lost}.")));
        }
        if self.session.is_some() {
            self.follow_new_map();
            self.frame_match(now, dt)?;
            return Ok(Flow::Continue);
        }

        // The menu, or the connecting screen.
        let raw_input = self.egui_state.take_egui_input(&self.window);
        let (menu, attempt) = (&mut self.menu, &self.attempt);
        let (mut choice, mut cancel) = (None, false);
        let output = self.egui_ctx.run_ui(raw_input, |ui| {
            let ctx = ui.ctx().clone();
            match attempt {
                Some(attempt) => {
                    cancel = menu::connecting(&ctx, attempt.addr.trim(), attempt.full);
                }
                None => choice = menu::show(&ctx, menu),
            }
        });
        if cancel {
            self.leave(None);
        }
        let started = match choice {
            None => Ok(()),
            Some(MenuChoice::Quit) => return Ok(Flow::Quit),
            Some(MenuChoice::PlayAi) => {
                self.options.opponent = Opponent::Ai;
                self.start_offline()
            }
            Some(MenuChoice::Host(port)) => {
                self.menu.settings().save();
                self.start_host(port)
            }
            Some(MenuChoice::Join(addr)) => {
                self.menu.settings().save();
                self.start_join(&addr, None)
            }
        };
        if let Err(e) = started {
            log::error!("{e:#}");
            self.menu.notice = Some(format!("{e:#}"));
        }
        self.present(output, now, None)?;
        Ok(Flow::Continue)
    }

    /// One frame of a match: input, the view, the UI, and what the UI
    /// asked for.
    fn frame_match(&mut self, now: Instant, dt: f32) -> Result<()> {
        let viewport = self.viewport();
        let Some(session) = &mut self.session else {
            return Ok(());
        };
        let Session {
            game,
            renderer,
            tuning,
            kind,
            ..
        } = session;
        game.camera.zoom(std::mem::take(&mut self.input.scroll));
        let pan = self.input.pan(viewport, game.camera.params.edge_pan_px);
        game.camera.update(dt, pan, game.map.terrain());
        game.update_view(now);
        let listener = game.listener();
        for cue in game.take_cues() {
            self.audio.play(cue, listener, now);
        }
        let proj = Projector::new(&game.camera, viewport);
        if game.selection.ids().is_empty() {
            self.click_mode.cancel();
        }
        let crosshair = self.click_mode == ClickMode::AttackMove;
        if crosshair != self.crosshair {
            self.crosshair = crosshair;
            self.window.set_cursor(if crosshair {
                CursorIcon::Crosshair
            } else {
                CursorIcon::Default
            });
        }
        // Hovering an enemy with units selected: their damage multiplier.
        let hover = self
            .input
            .cursor
            .and_then(|c| Some((c, game.enemy_at(&proj, c)?)))
            .and_then(|(c, id)| Some((c, game.selection_bonus(id)?)));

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
            interp_delay_ms: game.buffer.delay() * 1000.0,
            lag_ms: game.buffer.lag(now).as_secs_f64() * 1000.0,
            underruns: game.buffer.underruns,
            clock_snaps: game.buffer.snaps,
            cursor: cursor_ground.map(|p| {
                let g = game.map.terrain().gradient_at(Vec2::new(p.x, p.z));
                (p, g.length().atan().to_degrees())
            }),
            projectiles: game.view.projectiles.len(),
            slope_mult: cursor_ground
                .and_then(|p| game.slope_multiplier_toward(Vec2::new(p.x, p.z))),
            net: game.net_stats(),
        };
        let result = game.result();
        let my_team = game.me().team();
        let state = game.match_state();
        let before_start = matches!(
            state,
            MatchState::Waiting | MatchState::Lobby | MatchState::Starting { .. }
        );
        let starts_in = game.starts_in(now);
        let hud = Hud {
            tallies: match_ui::tally(&game.view),
            ticks_left: game.ticks_left(),
            selected: game.selection.ids().len(),
            me: my_team,
        };
        // The other player dropped out mid-match: say how long they have.
        let away: Vec<String> = match (state, my_team) {
            (MatchState::Playing, Some(me)) => game
                .forfeits_in(me.opponent(), now)
                .map(|secs| match_ui::away_text(me.opponent(), secs).to_vec())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let (mut lobby_choice, mut result_choice) = (LobbyChoice::None, ResultChoice::None);
        let share = match &*kind {
            Kind::Host { share } => Some(share.clone()),
            _ => None,
        };
        let (mut tuned, mut restart, mut leave) = (None, false, false);
        let mut show_paths = game.show_paths();
        let mut seat = game.active_seat();
        let seats = game.seats();
        // Offline only: a network match takes no debug messages.
        let mut next_opponent = match kind {
            Kind::Offline { next_opponent, .. } => Some(next_opponent),
            _ => None,
        };
        let drag = self
            .input
            .drag_start
            .zip(self.input.cursor)
            .map(|(a, b)| ScreenRect::from_corners(a, b))
            .filter(|r| r.size().max_element() >= DRAG_THRESHOLD_PX);
        let raw_input = self.egui_state.take_egui_input(&self.window);
        let wireframe_supported = renderer.wireframe_supported();
        let output = self.egui_ctx.run_ui(raw_input, |ui| {
            let ctx = ui.ctx().clone();
            debug_ui::show(
                &ctx,
                &stats,
                DebugToggles {
                    contours: &mut game.contours,
                    shadows: &mut game.shadows,
                    wireframe: &mut game.wireframe,
                    wireframe_supported,
                    volume: &mut self.menu.volume,
                    leave: &mut leave,
                    offline: next_opponent.as_deref_mut().map(|opponent| OfflineToggles {
                        paths: &mut show_paths,
                        opponent,
                        restart: &mut restart,
                        seat: &mut seat,
                        seats,
                        tuning: &mut tuning.open,
                    }),
                },
            );
            let offline = next_opponent.is_some();
            if offline {
                tuned = tuning.show(&ctx, &game.config);
            }
            match_ui::hud(&ctx, &hud);
            match result {
                Some((outcome, reason)) => {
                    result_choice = match_ui::result(
                        &ctx,
                        &MatchResult {
                            outcome,
                            reason,
                            roster: game.roster(),
                            mine: game.mine(),
                        },
                    );
                }
                None if before_start => {
                    lobby_choice = match_ui::lobby(
                        &ctx,
                        &Lobby {
                            roster: game.roster(),
                            me: my_team,
                            map_seed: game.map_seed,
                            state,
                            starts_in,
                            share: share.as_deref(),
                        },
                    );
                }
                None if !away.is_empty() => debug_ui::status(&ctx, &away),
                None => {}
            }
            if let Some((cursor, bonus)) = hover {
                let ppp = ctx.pixels_per_point();
                let at = egui::pos2(cursor.x / ppp + 16.0, cursor.y / ppp + 8.0);
                let pct = (bonus * 100.0).round() as i32;
                let (text, color) = match pct {
                    p if p > 0 => (
                        format!("+{p}% damage"),
                        egui::Color32::from_rgb(120, 255, 140),
                    ),
                    p if p < 0 => (
                        format!("−{}% damage", -p),
                        egui::Color32::from_rgb(255, 130, 110),
                    ),
                    _ => ("±0% damage".to_string(), egui::Color32::WHITE),
                };
                let painter = ctx.debug_painter();
                let font = egui::FontId::proportional(15.0);
                let galley = painter.layout_no_wrap(text, font, color);
                let rect = egui::Rect::from_min_size(at, galley.size()).expand(4.0);
                painter.rect_filled(rect, 3.0, egui::Color32::from_black_alpha(170));
                painter.galley(at, galley, color);
            }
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
        // A failed send means the server is gone, which the next poll
        // reports.
        let _ = match lobby_choice {
            LobbyChoice::Ready(ready) => game.set_ready(ready),
            LobbyChoice::Reroll => game.reroll(),
            LobbyChoice::Leave => {
                leave = true;
                Ok(())
            }
            LobbyChoice::None => Ok(()),
        };
        let _ = match result_choice {
            ResultChoice::Rematch(rematch) => game.ask_rematch(rematch),
            ResultChoice::Leave => {
                leave = true;
                Ok(())
            }
            ResultChoice::None => Ok(()),
        };
        if let Some(config) = tuned {
            game.send_debug(ClientMsg::DebugSetConfig(Box::new(config.clone())))?;
            game.config = config;
        }
        game.set_show_paths(show_paths)?;
        if let (
            true,
            Kind::Offline {
                opponent,
                next_opponent,
            },
        ) = (restart, &mut *kind)
        {
            if next_opponent != opponent {
                // A different opponent means different seats: start a
                // fresh server (same seed and tuning, so the same map) and
                // carry the view over.
                let (server, mut fresh) =
                    start_match(self.options.seed, *next_opponent, game.config.clone())?;
                fresh.camera = game.camera.clone();
                fresh.contours = game.contours;
                fresh.shadows = game.shadows;
                fresh.wireframe = game.wireframe;
                fresh.set_show_paths(show_paths)?;
                *opponent = *next_opponent;
                // The old game's connections go before its server.
                session.game = fresh;
                session.server = Some(server);
            } else {
                game.send_debug(ClientMsg::DebugRestart)?;
                game.selection.clear();
            }
        }
        if leave {
            self.leave(None);
            // The menu draws from the next frame on.
            return self.present(output, now, None);
        }
        self.present(output, now, Some(proj.view_proj))
    }

    /// Paints the frame: the match (if `scene` gives its camera matrix)
    /// or the backdrop, then the UI on top.
    fn present(
        &mut self,
        mut output: egui::FullOutput,
        now: Instant,
        scene: Option<Mat4>,
    ) -> Result<()> {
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
        let session = self.session.as_mut().zip(scene);
        let drew_scene = session.is_some();
        if let Some((session, view_proj)) = session {
            let game = &session.game;
            let (units, overlay) = game.scene(now, game.camera.eye());
            session.renderer.draw(
                device,
                queue,
                &mut encoder,
                &scene_view,
                &Scene {
                    view_proj,
                    camera_pos: game.camera.eye(),
                    contours: game.contours,
                    shadows: game.shadows,
                    wireframe: game.wireframe,
                    units: &units,
                    overlay: &overlay,
                },
            );
        }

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
                            // Over the match, or over a plain backdrop.
                            load: if drew_scene {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(BACKDROP)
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
