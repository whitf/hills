//! The start menu and the "connecting" screen.

use hills_net::DEFAULT_PORT;

use crate::settings::Settings;

/// What the menu remembers between frames.
pub struct MenuState {
    /// The address box for joining.
    pub join_addr: String,
    /// The port box for hosting.
    pub host_port: String,
    /// Sound volume, 0 to 1.
    pub volume: f32,
    /// Why the last match or attempt ended, shown until the next one.
    pub notice: Option<String>,
}

impl From<&Settings> for MenuState {
    fn from(settings: &Settings) -> Self {
        Self {
            join_addr: settings.join_addr.clone(),
            host_port: settings.host_port.clone(),
            volume: settings.volume,
            notice: None,
        }
    }
}

impl MenuState {
    /// What to remember of the menu for the next run.
    pub fn settings(&self) -> Settings {
        Settings {
            join_addr: self.join_addr.clone(),
            host_port: self.host_port.clone(),
            volume: self.volume,
        }
    }
}

impl Default for MenuState {
    fn default() -> Self {
        Self::from(&Settings::default())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuChoice {
    PlayAi,
    Host(u16),
    Join(String),
    Quit,
}

/// Draws the menu. Returns what the player picked, if anything.
pub fn show(ctx: &egui::Context, state: &mut MenuState) -> Option<MenuChoice> {
    let mut choice = None;
    egui::Window::new("Hills")
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if let Some(notice) = &state.notice {
                ui.colored_label(egui::Color32::from_rgb(255, 190, 110), notice);
                ui.separator();
            }
            if ui.button("Play against the AI").clicked() {
                choice = Some(MenuChoice::PlayAi);
            }
            ui.separator();
            ui.horizontal(|ui| {
                let host = ui.button("Host a match");
                ui.label("on UDP port");
                ui.add(egui::TextEdit::singleline(&mut state.host_port).desired_width(60.0));
                if host.clicked() {
                    match state.host_port.trim().parse::<u16>() {
                        Ok(port) if port > 0 => choice = Some(MenuChoice::Host(port)),
                        _ => state.notice = Some("The port is a number from 1 to 65535.".into()),
                    }
                }
            });
            ui.label("You play blue. The other player joins with your address.");
            ui.separator();
            ui.horizontal(|ui| {
                let join = ui.button("Join a match");
                ui.label("at");
                let edit =
                    ui.add(egui::TextEdit::singleline(&mut state.join_addr).desired_width(200.0));
                let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if join.clicked() || entered {
                    choice = Some(MenuChoice::Join(state.join_addr.clone()));
                }
            });
            ui.label(format!(
                "The host's address, like 192.168.1.20 (port {DEFAULT_PORT} unless given)."
            ));
            ui.separator();
            volume_slider(ui, &mut state.volume);
            ui.separator();
            if ui.button("Quit").clicked() {
                choice = Some(MenuChoice::Quit);
            }
        });
    choice
}

/// The sound volume slider, shown as a percentage.
pub fn volume_slider(ui: &mut egui::Ui, volume: &mut f32) {
    ui.horizontal(|ui| {
        ui.label("Sound");
        let mut percent = (*volume * 100.0).round();
        ui.add(egui::Slider::new(&mut percent, 0.0..=100.0).suffix("%"));
        *volume = percent / 100.0;
    });
}

/// The screen shown while a join is in progress. `full`: the server said
/// the match is full and we are trying again. Returns `true` when "Cancel"
/// is clicked.
pub fn connecting(ctx: &egui::Context, addr: &str, full: bool) -> bool {
    let mut cancel = false;
    egui::Window::new("Joining")
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Connecting to {addr}…"));
            });
            if full {
                ui.label("The match is full. Trying again for a moment…");
            }
            cancel = ui.button("Cancel").clicked();
        });
    cancel
}
