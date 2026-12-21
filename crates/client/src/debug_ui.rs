//! The egui debug panel.

use glam::Vec3;
use hills_net::NetStats;
use hills_proto::EndReason;
use hills_sim::{Outcome, SimConfig, Team};

use crate::app::Opponent;

/// Frame rate averaged over half-second windows.
pub struct FpsCounter {
    frames: u32,
    elapsed: f32,
    pub fps: f32,
    pub frame_ms: f32,
    /// Slowest CPU time spent building and submitting a frame in the last
    /// window (excludes waiting for the GPU and presentation).
    pub cpu_ms: f32,
    cpu_max: f32,
}

impl Default for FpsCounter {
    fn default() -> Self {
        Self {
            frames: 0,
            elapsed: 0.0,
            fps: 0.0,
            frame_ms: 0.0,
            cpu_ms: 0.0,
            cpu_max: 0.0,
        }
    }
}

impl FpsCounter {
    /// Records the CPU time of the previous frame.
    pub fn cpu(&mut self, ms: f32) {
        self.cpu_max = self.cpu_max.max(ms);
    }

    pub fn tick(&mut self, dt: f32) {
        self.frames += 1;
        self.elapsed += dt;
        if self.elapsed >= 0.5 {
            self.fps = self.frames as f32 / self.elapsed;
            self.frame_ms = self.elapsed * 1000.0 / self.frames as f32;
            self.cpu_ms = std::mem::take(&mut self.cpu_max);
            log::debug!(
                "{:.1} FPS ({:.2} ms), CPU ≤ {:.2} ms",
                self.fps,
                self.frame_ms,
                self.cpu_ms
            );
            self.frames = 0;
            self.elapsed = 0.0;
        }
    }
}

/// Read-only numbers for the panel.
pub struct DebugStats {
    pub fps: f32,
    pub frame_ms: f32,
    pub cpu_ms: f32,
    pub viewport: (u32, u32),
    pub units: usize,
    pub sim_tick: Option<u32>,
    /// The (fractional) tick being rendered.
    pub render_tick: f64,
    pub buffered: usize,
    pub interp_delay_ms: f64,
    pub lag_ms: f64,
    pub underruns: u64,
    pub clock_snaps: u64,
    /// Ground point under the cursor and its slope in degrees.
    pub cursor: Option<(Vec3, f32)>,
    pub projectiles: usize,
    /// Speed multiplier for the selection walking over the cursor's ground.
    pub slope_mult: Option<f32>,
    /// Link quality, in a match joined over the network.
    pub net: Option<NetStats>,
}

/// Settings the panel can change.
pub struct DebugToggles<'a> {
    pub contours: &'a mut bool,
    pub shadows: &'a mut bool,
    pub wireframe: &'a mut bool,
    pub wireframe_supported: bool,
    /// Set when "Leave match" is clicked.
    pub leave: &'a mut bool,
    /// The controls only offline play has: a network match takes no debug
    /// messages.
    pub offline: Option<OfflineToggles<'a>>,
}

pub struct OfflineToggles<'a> {
    /// Draw selected units' paths.
    pub paths: &'a mut bool,
    /// Who plays red after the next restart.
    pub opponent: &'a mut Opponent,
    /// Set when "Restart match" is clicked.
    pub restart: &'a mut bool,
    pub seat: &'a mut usize,
    pub seats: usize,
    pub tuning: &'a mut bool,
}

pub fn show(ctx: &egui::Context, stats: &DebugStats, toggles: DebugToggles) {
    egui::Window::new("Debug")
        .default_pos([12.0, 12.0])
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(format!(
                "{:.0} FPS ({:.2} ms) at {}×{}",
                stats.fps, stats.frame_ms, stats.viewport.0, stats.viewport.1
            ));
            ui.label(format!("CPU per frame ≤ {:.2} ms", stats.cpu_ms));
            ui.label(format!(
                "units: {}   projectiles: {}",
                stats.units, stats.projectiles
            ));
            ui.separator();
            match stats.sim_tick {
                Some(t) => ui.label(format!(
                    "sim tick: {t}  (rendering {:.2})",
                    stats.render_tick
                )),
                None => ui.label("sim tick: —"),
            };
            ui.label(format!("snapshots buffered: {}", stats.buffered));
            ui.label(format!(
                "interp delay: {:.0} ms (actual lag {:.0} ms)",
                stats.interp_delay_ms, stats.lag_ms
            ));
            ui.label(format!(
                "underruns: {}   clock snaps: {}",
                stats.underruns, stats.clock_snaps
            ));
            if let Some(net) = &stats.net {
                ui.separator();
                ui.label(format!(
                    "ping: {:.0} ms   packet loss: {:.1}%",
                    net.ping.as_secs_f64() * 1000.0,
                    net.loss * 100.0
                ));
                ui.label(format!(
                    "network: {:.1} kB/s in, {:.1} kB/s out",
                    net.bytes_in_per_sec / 1000.0,
                    net.bytes_out_per_sec / 1000.0
                ));
            }
            ui.separator();
            match stats.cursor {
                Some((p, slope)) => ui.label(format!(
                    "cursor: ({:.1}, {:.1})  height {:.2} m  slope {:.1}°",
                    p.x, p.z, p.y, slope
                )),
                None => ui.label("cursor: off the map"),
            };
            if let Some(m) = stats.slope_mult {
                ui.label(format!("selection speed toward cursor: ×{m:.2}"));
            }
            ui.separator();
            ui.checkbox(toggles.contours, "contour lines");
            ui.checkbox(toggles.shadows, "shadows");
            ui.add_enabled(
                toggles.wireframe_supported,
                egui::Checkbox::new(toggles.wireframe, "wireframe terrain"),
            );
            if let Some(off) = toggles.offline {
                ui.checkbox(off.paths, "paths of selected units");
                ui.horizontal(|ui| {
                    ui.label("control seat:");
                    for s in 0..off.seats {
                        let name = if s == 0 { "0 (blue)" } else { "1 (red)" };
                        ui.radio_value(off.seat, s, name);
                    }
                    if off.seats < 2 {
                        ui.label("(red: AI)");
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("opponent:");
                    ui.radio_value(off.opponent, Opponent::Ai, "AI");
                    ui.radio_value(off.opponent, Opponent::None, "none");
                });
                if ui
                    .button("Restart match")
                    .on_hover_text("Starts over. A changed opponent takes effect here.")
                    .clicked()
                {
                    *off.restart = true;
                }
                ui.checkbox(off.tuning, "tuning window (F2)");
            }
            if ui.button("Leave match").clicked() {
                *toggles.leave = true;
            }
        });
}

/// The live tuning window. Edits a copy of the config; "Apply" hands it
/// back to be sent to the server.
pub struct TuningPanel {
    pub open: bool,
    edit: SimConfig,
    error: Option<String>,
}

impl TuningPanel {
    pub fn new(config: &SimConfig) -> Self {
        Self {
            open: false,
            edit: config.clone(),
            error: None,
        }
    }

    /// Shows the window. Returns a validated config when "Apply" is
    /// pressed. `current` is the config in force.
    pub fn show(&mut self, ctx: &egui::Context, current: &SimConfig) -> Option<SimConfig> {
        let mut applied = None;
        let mut open = self.open;
        egui::Window::new("Tuning")
            .open(&mut open)
            .default_pos([12.0, 420.0])
            .resizable(false)
            .show(ctx, |ui| {
                let e = &mut self.edit;
                let row = |ui: &mut egui::Ui, name: &str, v: &mut f32, lo: f32, hi: f32| {
                    ui.add(egui::Slider::new(v, lo..=hi).text(name));
                };
                ui.strong("Unit");
                row(ui, "max HP", &mut e.unit.max_hp, 10.0, 500.0);
                row(ui, "base damage", &mut e.unit.base_damage, 0.0, 100.0);
                row(ui, "attack range (m)", &mut e.unit.attack_range, 2.0, 60.0);
                row(ui, "cooldown (s)", &mut e.unit.attack_cooldown, 0.1, 5.0);
                row(ui, "move speed (m/s)", &mut e.unit.move_speed, 0.5, 20.0);
                row(
                    ui,
                    "projectile speed (m/s)",
                    &mut e.unit.projectile_speed,
                    5.0,
                    100.0,
                );
                row(ui, "radius (m)", &mut e.unit.radius, 0.2, 2.0);
                ui.strong("Slope");
                row(ui, "uphill penalty", &mut e.slope.uphill_penalty, 0.0, 5.0);
                row(ui, "downhill bonus", &mut e.slope.downhill_bonus, 0.0, 3.0);
                row(ui, "min speed ×", &mut e.slope.min_speed_mult, 0.05, 1.0);
                row(ui, "max speed ×", &mut e.slope.max_speed_mult, 1.0, 3.0);
                ui.strong("Combat");
                row(ui, "hit slack (m)", &mut e.combat.hit_slack, 0.0, 3.0);
                row(
                    ui,
                    "full bonus height (m)",
                    &mut e.combat.full_bonus_height,
                    0.5,
                    20.0,
                );
                row(
                    ui,
                    "max elevation bonus",
                    &mut e.combat.max_elevation_bonus,
                    0.0,
                    0.9,
                );
                row(
                    ui,
                    "muzzle height (m)",
                    &mut e.combat.muzzle_height,
                    0.0,
                    3.0,
                );
                row(ui, "aim height (m)", &mut e.combat.aim_height, 0.0, 3.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Apply").clicked() {
                        match self.edit.validate() {
                            Ok(()) => {
                                self.error = None;
                                applied = Some(self.edit.clone());
                            }
                            Err(msg) => self.error = Some(msg),
                        }
                    }
                    if ui.button("Revert").clicked() {
                        self.edit = current.clone();
                        self.error = None;
                    }
                    if ui.button("Defaults").clicked() {
                        self.edit = SimConfig {
                            terrain: current.terrain.clone(),
                            ..SimConfig::default()
                        };
                        self.error = None;
                    }
                });
                if self.edit != *current {
                    ui.label("(unapplied changes)");
                }
                if let Some(msg) = &self.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, msg);
                }
            });
        self.open = open;
        applied
    }
}

/// What the player chose on the match-over banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverChoice {
    None,
    Restart,
    Leave,
}

fn team_name(team: Team) -> &'static str {
    match team {
        Team::A => "Blue",
        Team::B => "Red",
    }
}

/// The match-over banner. Offering "Restart" only makes sense offline.
pub fn match_over(
    ctx: &egui::Context,
    outcome: Outcome,
    reason: EndReason,
    me: Option<Team>,
    can_restart: bool,
) -> OverChoice {
    let text = match outcome {
        Outcome::Ongoing => return OverChoice::None,
        Outcome::Draw => "Draw".to_string(),
        Outcome::Won(team) => {
            let you = if me == Some(team) {
                "you win"
            } else {
                "you lose"
            };
            format!("{} wins ({you})", team_name(team))
        }
    };
    let mut choice = OverChoice::None;
    egui::Window::new("Match over")
        .anchor(egui::Align2::CENTER_TOP, [0.0, 40.0])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.heading(text);
            match (reason, outcome) {
                (EndReason::Forfeit, Outcome::Won(team)) => {
                    ui.label(format!("{} left the match.", team_name(team.opponent())));
                }
                (EndReason::TimeUp, Outcome::Won(_)) => {
                    ui.label("Time is up. The army with more health left wins.");
                }
                (EndReason::TimeUp, _) => {
                    ui.label("Time is up, with both armies equally healthy.");
                }
                _ => {}
            }
            ui.horizontal(|ui| {
                if can_restart && ui.button("Restart").clicked() {
                    choice = OverChoice::Restart;
                }
                if ui.button("Back to menu").clicked() {
                    choice = OverChoice::Leave;
                }
            });
        });
    choice
}

/// A plain line of status at the top of the screen (waiting, countdown).
pub fn status(ctx: &egui::Context, lines: &[String]) {
    egui::Window::new("status")
        .title_bar(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 40.0])
        .resizable(false)
        .show(ctx, |ui| {
            for (i, line) in lines.iter().enumerate() {
                if i == 0 {
                    ui.heading(line);
                } else {
                    ui.label(line);
                }
            }
        });
}
