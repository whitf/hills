//! The egui debug panel.

use glam::Vec3;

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
}

/// Settings the panel can change.
pub struct DebugToggles<'a> {
    pub contours: &'a mut bool,
    pub wireframe: &'a mut bool,
    pub wireframe_supported: bool,
    pub seat: &'a mut usize,
    pub seats: usize,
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
            ui.label(format!("units: {}", stats.units));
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
            ui.separator();
            match stats.cursor {
                Some((p, slope)) => ui.label(format!(
                    "cursor: ({:.1}, {:.1})  height {:.2} m  slope {:.1}°",
                    p.x, p.z, p.y, slope
                )),
                None => ui.label("cursor: off the map"),
            };
            ui.separator();
            ui.checkbox(toggles.contours, "contour lines");
            ui.add_enabled(
                toggles.wireframe_supported,
                egui::Checkbox::new(toggles.wireframe, "wireframe terrain"),
            );
            ui.horizontal(|ui| {
                ui.label("control seat:");
                for s in 0..toggles.seats {
                    let name = if s == 0 { "0 (blue)" } else { "1 (red)" };
                    ui.radio_value(toggles.seat, s, name);
                }
            });
        });
}
