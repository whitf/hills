//! What a match shows on top of the field: the HUD, the lobby before the
//! start, and the result after the end.

use hills_proto::{EndReason, MatchState, Roster, SeatStatus};
use hills_sim::{Outcome, PlayerId, TICK_HZ, Team};

use crate::net::View;

const BLUE: egui::Color32 = egui::Color32::from_rgb(110, 160, 255);
const RED: egui::Color32 = egui::Color32::from_rgb(255, 120, 100);
const DIM: egui::Color32 = egui::Color32::from_gray(170);
const GOOD: egui::Color32 = egui::Color32::from_rgb(120, 255, 140);
/// The clock turns red when this little time is left (seconds).
const CLOCK_WARNING_SECS: u32 = 30;
/// Where the lobby and result windows sit, below the HUD bar (points).
const WINDOW_TOP: f32 = 52.0;

pub fn team_name(team: Team) -> &'static str {
    match team {
        Team::A => "Blue",
        Team::B => "Red",
    }
}

fn team_color(team: Team) -> egui::Color32 {
    match team {
        Team::A => BLUE,
        Team::B => RED,
    }
}

/// A team's living units and their health, added up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub units: usize,
    pub hp: f32,
}

/// Both teams' tallies in a view, team A's first.
pub fn tally(view: &View) -> [Tally; 2] {
    let mut out = [Tally::default(); 2];
    for u in &view.units {
        if let Some(team) = u.owner.team() {
            let t = &mut out[team.player().0 as usize];
            t.units += 1;
            t.hp += u.hp;
        }
    }
    out
}

/// The match clock as `m:ss`. A started second counts as whole, so the
/// clock reads `0:00` only when time is up.
pub fn clock_text(ticks_left: u32) -> String {
    let secs = ticks_left.div_ceil(TICK_HZ);
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub struct Hud {
    pub tallies: [Tally; 2],
    /// Ticks left on the clock, if the match has a time limit.
    pub ticks_left: Option<u32>,
    pub selected: usize,
    /// The team we play, shown first.
    pub me: Option<Team>,
}

/// The bar at the top (each army's strength and the clock) and the
/// selection count at the bottom.
pub fn hud(ctx: &egui::Context, hud: &Hud) {
    let frame = egui::Frame::NONE
        .fill(egui::Color32::from_black_alpha(170))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(10, 5));
    egui::Area::new(egui::Id::unique("hud-top"))
        .anchor(egui::Align2::CENTER_TOP, [0.0, 8.0])
        .interactable(false)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let side = |ui: &mut egui::Ui, team: Team| {
                        let t = hud.tallies[team.player().0 as usize];
                        let mut name = egui::RichText::new(team_name(team))
                            .color(team_color(team))
                            .size(16.0);
                        if hud.me == Some(team) {
                            name = name.strong();
                        }
                        ui.label(name);
                        ui.label(
                            egui::RichText::new(format!("{} units  {:.0} HP", t.units, t.hp))
                                .color(egui::Color32::WHITE)
                                .size(16.0),
                        );
                    };
                    // Our own side reads first.
                    let first = hud.me.unwrap_or(Team::A);
                    side(ui, first);
                    ui.add_space(14.0);
                    if let Some(ticks) = hud.ticks_left {
                        let low = ticks <= CLOCK_WARNING_SECS * TICK_HZ;
                        ui.label(
                            egui::RichText::new(clock_text(ticks))
                                .monospace()
                                .size(18.0)
                                .color(if low { RED } else { egui::Color32::WHITE }),
                        );
                        ui.add_space(14.0);
                    }
                    side(ui, first.opponent());
                });
            });
        });
    if hud.selected > 0 {
        egui::Area::new(egui::Id::unique("hud-selection"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -10.0])
            .interactable(false)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(format!("{} selected", hud.selected))
                            .color(egui::Color32::WHITE)
                            .size(15.0),
                    );
                });
            });
    }
}

/// What the lobby shows.
pub struct Lobby<'a> {
    pub roster: &'a Roster,
    pub me: Option<Team>,
    pub map_seed: u64,
    pub state: MatchState,
    /// Seconds to the start, during the countdown.
    pub starts_in: Option<f32>,
    /// Where the other player can join, when we host.
    pub share: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LobbyChoice {
    None,
    Ready(bool),
    Reroll,
    Leave,
}

/// The window before a network match: who is in, the map, ready buttons.
pub fn lobby(ctx: &egui::Context, lobby: &Lobby) -> LobbyChoice {
    let mut choice = LobbyChoice::None;
    let counting = matches!(lobby.state, MatchState::Starting { .. });
    let i_am_ready = lobby.me.is_some_and(|me| lobby.roster.seat(me).ready);
    egui::Window::new("Match")
        .anchor(egui::Align2::CENTER_TOP, [0.0, WINDOW_TOP])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(300.0);
            match lobby.starts_in {
                Some(secs) if counting => {
                    ui.heading(format!("Starting in {:.0}", secs.ceil().max(1.0)));
                }
                _ if lobby.state == MatchState::Waiting => {
                    ui.heading("Waiting for the other player");
                }
                _ => {
                    ui.heading("Ready?");
                }
            }
            ui.add_space(4.0);
            egui::Grid::new("seats").num_columns(2).show(ui, |ui| {
                for team in [Team::A, Team::B] {
                    let seat = lobby.roster.seat(team);
                    let mut name = team_name(team).to_string();
                    if lobby.me == Some(team) {
                        name += " (you)";
                    }
                    ui.label(egui::RichText::new(name).color(team_color(team)).strong());
                    let (text, color) = match (seat.status, seat.ready) {
                        (SeatStatus::Empty, _) => ("nobody yet", DIM),
                        (SeatStatus::Ai, _) => ("the computer", DIM),
                        (SeatStatus::Away { .. }, _) => ("dropped out", DIM),
                        (SeatStatus::Here, true) => ("ready", GOOD),
                        (SeatStatus::Here, false) => ("not ready", DIM),
                    };
                    ui.label(egui::RichText::new(text).color(color));
                    ui.end_row();
                }
            });
            if let (Some(share), MatchState::Waiting) = (lobby.share, lobby.state) {
                ui.label(format!("They can join at {share}"));
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(format!("Map {}", lobby.map_seed));
                // Blue chooses, and not once the countdown runs.
                if lobby.me == Some(Team::A)
                    && ui
                        .add_enabled(!counting, egui::Button::new("Another map"))
                        .clicked()
                {
                    choice = LobbyChoice::Reroll;
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let label = if i_am_ready {
                    "Not ready after all"
                } else {
                    "Ready"
                };
                if ui.button(label).clicked() {
                    choice = LobbyChoice::Ready(!i_am_ready);
                }
                if ui.button("Back to menu").clicked() {
                    choice = LobbyChoice::Leave;
                }
            });
        });
    choice
}

/// What the result window shows.
pub struct MatchResult<'a> {
    pub outcome: Outcome,
    pub reason: EndReason,
    pub roster: &'a Roster,
    /// The players we control: one, or both in the offline sandbox.
    pub mine: &'a [PlayerId],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultChoice {
    None,
    Rematch(bool),
    Leave,
}

/// The headline of a finished match, from the point of view of `me`.
pub fn result_text(outcome: Outcome, me: Option<Team>) -> Option<String> {
    Some(match outcome {
        Outcome::Ongoing => return None,
        Outcome::Draw => "Draw".to_string(),
        Outcome::Won(team) => match me {
            Some(me) if me == team => format!("{} wins (you win)", team_name(team)),
            Some(_) => format!("{} wins (you lose)", team_name(team)),
            None => format!("{} wins", team_name(team)),
        },
    })
}

/// The window after a match: how it ended, and playing again.
pub fn result(ctx: &egui::Context, result: &MatchResult) -> ResultChoice {
    // With both seats ours there is no "you".
    let me = match result.mine {
        [one] => one.team(),
        _ => None,
    };
    let Some(text) = result_text(result.outcome, me) else {
        return ResultChoice::None;
    };
    let is_mine = |team: Team| result.mine.contains(&team.player());
    let mut choice = ResultChoice::None;
    egui::Window::new("Match over")
        .anchor(egui::Align2::CENTER_TOP, [0.0, WINDOW_TOP])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(300.0);
            ui.heading(text);
            match (result.reason, result.outcome) {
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
            // Where the rematch stands. Only another person has a say.
            let asked = [Team::A, Team::B]
                .into_iter()
                .any(|t| is_mine(t) && result.roster.seat(t).rematch);
            let mut can_ask = true;
            for team in [Team::A, Team::B] {
                let seat = result.roster.seat(team);
                if is_mine(team) {
                    continue;
                }
                let name = team_name(team);
                match (seat.status, seat.rematch) {
                    (SeatStatus::Ai, _) => {}
                    (SeatStatus::Here, true) if !asked => {
                        ui.label(
                            egui::RichText::new(format!("{name} wants to play again.")).color(GOOD),
                        );
                    }
                    (SeatStatus::Here, false) if asked => {
                        ui.label(format!("Waiting for {name} to answer…"));
                    }
                    (SeatStatus::Here, _) => {}
                    (SeatStatus::Empty | SeatStatus::Away { .. }, _) => {
                        ui.label(format!("{name} has left."));
                        can_ask = false;
                    }
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                let label = if asked { "Not after all" } else { "Play again" };
                if ui
                    .add_enabled(can_ask || asked, egui::Button::new(label))
                    .clicked()
                {
                    choice = ResultChoice::Rematch(!asked);
                }
                if ui.button("Back to menu").clicked() {
                    choice = ResultChoice::Leave;
                }
            });
        });
    choice
}

/// The line shown while the other player has dropped out mid-match.
pub fn away_text(team: Team, forfeits_in: f32) -> [String; 2] {
    [
        format!("{} lost their connection", team_name(team)),
        format!(
            "They forfeit in {:.0} s unless they come back",
            forfeits_in.ceil()
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::ViewUnit;
    use glam::Vec2;
    use hills_sim::{OrderKind, UnitId};

    #[test]
    fn the_clock_counts_started_seconds() {
        assert_eq!(clock_text(480 * TICK_HZ), "8:00");
        assert_eq!(clock_text(480 * TICK_HZ - 1), "8:00");
        assert_eq!(clock_text(479 * TICK_HZ), "7:59");
        assert_eq!(clock_text(61 * TICK_HZ), "1:01");
        assert_eq!(clock_text(1), "0:01");
        assert_eq!(clock_text(0), "0:00");
    }

    #[test]
    fn tallies_add_up_each_side() {
        let unit = |i: u32, owner: u8, hp: f32| ViewUnit {
            id: UnitId::new(i, 0),
            owner: PlayerId(owner),
            pos: Vec2::ZERO,
            facing: 0.0,
            hp,
            order: OrderKind::Idle,
        };
        let view = View {
            units: vec![unit(0, 0, 100.0), unit(1, 1, 40.0), unit(2, 1, 35.5)],
            ..View::default()
        };
        assert_eq!(
            tally(&view),
            [
                Tally {
                    units: 1,
                    hp: 100.0
                },
                Tally { units: 2, hp: 75.5 }
            ]
        );
    }

    #[test]
    fn the_headline_takes_your_side() {
        let won = Outcome::Won(Team::B);
        assert_eq!(result_text(Outcome::Ongoing, Some(Team::A)), None);
        assert_eq!(result_text(Outcome::Draw, None).unwrap(), "Draw");
        assert_eq!(
            result_text(won, Some(Team::B)).unwrap(),
            "Red wins (you win)"
        );
        assert_eq!(
            result_text(won, Some(Team::A)).unwrap(),
            "Red wins (you lose)"
        );
        assert_eq!(result_text(won, None).unwrap(), "Red wins");
    }
}
