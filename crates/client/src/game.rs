//! Client-side game state, independent of the window: connections, the
//! interpolated view, camera, selection and what to draw.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glam::{Vec2, Vec3};
use hills_net::NetStats;
use hills_proto::{
    ClientMsg, EndReason, MatchState, PROTOCOL_VERSION, Roster, SeatStatus, ServerMsg, UnitPath,
};
use hills_server::LocalConnection;
use hills_sim::{
    Command, Event, Map, Outcome, PlayerId, ProjectileId, SimConfig, TICK_HZ, Team, UnitId, rules,
};

use crate::conn::{Connection, Lost, Welcome};

use crate::audio::{Cue, Listener, Sound};
use crate::camera::{CameraParams, Projector, RtsCamera};
use crate::net::{ClockParams, SnapshotBuffer, View, ViewUnit};
use crate::picking::{self, PickParams};
use crate::render::{MeshInstance, OverlayVertex, overlay};
use crate::selection::{ControlGroups, ScreenRect, Selection};

/// Linear RGB team colors.
pub const TEAM_A_COLOR: [f32; 3] = [0.10, 0.28, 0.85];
pub const TEAM_B_COLOR: [f32; 3] = [0.80, 0.12, 0.08];
const RING_COLOR: [f32; 4] = [0.25, 1.0, 0.35, 0.9];
const MOVE_COLOR: [f32; 3] = [1.0, 0.95, 0.4];
const ATTACK_COLOR: [f32; 3] = [1.0, 0.25, 0.18];
/// The debug path overlay.
const PATH_COLOR: [f32; 4] = [0.2, 0.9, 1.0, 0.85];
const MARKER_LIFETIME: Duration = Duration::from_millis(800);
/// Dead units sink into the ground over this long.
const DEATH_FADE: Duration = Duration::from_millis(600);
const DEATH_SINK_M: f32 = 1.2;
/// Hit units flash toward white for this long.
const HIT_FLASH: Duration = Duration::from_millis(150);
/// Projectile streak size (meters) and how high its cosmetic arc peaks, as
/// a fraction of the flight's ground distance.
const SHOT_LENGTH: f32 = 0.9;
const SHOT_WIDTH: f32 = 0.12;
const SHOT_ARC: f32 = 0.12;
/// Health bars: height above the ground, width, thickness (meters).
const BAR_HEIGHT: f32 = 2.4;
const BAR_WIDTH: f32 = 1.6;
const BAR_THICKNESS: f32 = 0.3;
/// Projectile launch points are kept this many ticks after they were first
/// seen (a flight is under a second).
const SHOT_START_TTL_TICKS: u32 = 200;

fn team_color(owner: PlayerId) -> [f32; 3] {
    match owner.team() {
        Some(Team::B) => TEAM_B_COLOR,
        _ => TEAM_A_COLOR,
    }
}

fn shot_color(owner: PlayerId) -> [f32; 4] {
    match owner.team() {
        Some(Team::B) => [1.0, 0.72, 0.45, 1.0],
        _ => [0.65, 0.82, 1.0, 1.0],
    }
}

/// Health bar fill: green when healthy, through yellow, to red.
fn health_color(frac: f32) -> [f32; 4] {
    let f = frac.clamp(0.0, 1.0);
    [
        (2.0 * (1.0 - f)).min(1.0),
        (2.0 * f).min(1.0) * 0.85,
        0.1,
        1.0,
    ]
}

/// Where an order marker is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkerKind {
    /// A ring on the ground, in this color.
    Ground(Vec2, [f32; 3]),
    /// A ring around this unit, following it.
    Unit(UnitId),
}

pub struct Marker {
    pub kind: MarkerKind,
    pub born: Instant,
}

/// A unit that died, drawn sinking into the ground for a moment.
struct Dying {
    unit: ViewUnit,
    born: Instant,
}

/// How long `ticks` sim ticks take.
fn ticks_time(ticks: u32) -> Duration {
    Duration::from_secs_f64(f64::from(ticks) / f64::from(TICK_HZ))
}

fn age(now: Instant, born: Instant, life: Duration) -> f32 {
    now.saturating_duration_since(born).as_secs_f32() / life.as_secs_f32()
}

pub struct Game {
    pub map: Map,
    /// One connection per seat we play (two in the offline sandbox).
    /// Snapshots from the first drive the view (all seats see the same
    /// world); commands go out on the active seat.
    conns: Vec<Connection>,
    /// Who each seat plays, as its last welcome said (a rematch swaps
    /// sides).
    players: Vec<PlayerId>,
    active: usize,
    /// The seed of the map on screen.
    pub map_seed: u64,
    /// Counts the maps this game has shown: goes up when the server sets
    /// up a new match, so the renderer knows to rebuild.
    pub map_version: u32,
    /// Who is in the match, as the server last said.
    roster: Roster,
    /// When each team's dropped-out player forfeits.
    forfeits_at: [Option<Instant>; 2],
    /// Where the match stands, as the server last said.
    match_state: MatchState,
    /// When a counted-down start is due.
    starts_at: Option<Instant>,
    /// The last second of the countdown that was sounded.
    counted: Option<u32>,
    /// Sounds for what happened since they were last taken.
    cues: Vec<Cue>,
    pub buffer: SnapshotBuffer,
    pub view: View,
    pub camera: RtsCamera,
    pub selection: Selection,
    groups: ControlGroups,
    pub markers: Vec<Marker>,
    /// The match's tuning, as the server last confirmed or we last sent.
    pub config: SimConfig,
    dying: Vec<Dying>,
    flashes: Vec<(UnitId, Instant)>,
    /// Where each projectile was first seen and at which tick, for the
    /// cosmetic arc.
    shot_starts: HashMap<ProjectileId, (Vec3, u32)>,
    pub picking: PickParams,
    pub contours: bool,
    pub shadows: bool,
    /// Whether the server is sending our units' paths (debug overlay).
    show_paths: bool,
    /// The latest paths of the active seat's units.
    paths: Vec<UnitPath>,
    pub wireframe: bool,
}

impl Game {
    /// Says hello on every local connection and waits for the welcomes,
    /// calling `pump` between polls (to tick a server, or to sleep).
    pub fn connect(conns: Vec<LocalConnection>, mut pump: impl FnMut()) -> Result<Self> {
        if conns.is_empty() {
            bail!("no connections");
        }
        for c in &conns {
            c.send(ClientMsg::Hello {
                protocol_version: PROTOCOL_VERSION,
                name: format!("local {}", c.player().0),
            })?;
        }
        let mut welcomes = vec![None; conns.len()];
        let mut early = Vec::new();
        for _ in 0..1000 {
            if welcomes.iter().all(Option::is_some) {
                break;
            }
            pump();
            for (i, c) in conns.iter().enumerate() {
                while let Some(msg) = c
                    .try_recv_checked()
                    .context("server went away during handshake")?
                {
                    match Welcome::from_msg(&msg) {
                        Some(w) => welcomes[i] = Some(w),
                        None if i == 0 => early.push(msg),
                        None => {}
                    }
                }
            }
        }
        if welcomes.iter().any(Option::is_none) {
            bail!("not every seat was welcomed");
        }
        let players: Vec<PlayerId> = welcomes.iter().flatten().map(|w| w.player).collect();
        let welcome = welcomes
            .swap_remove(0)
            .context("no welcome from the server")?;
        let conns = conns.into_iter().map(Connection::Local).collect();
        let mut game = Self::start(conns, welcome, ClockParams::default())?;
        game.players = players;
        let now = Instant::now();
        for msg in early {
            game.handle(0, msg, now)?;
        }
        Ok(game)
    }

    /// A game on a connection the server has welcomed (see
    /// [`crate::conn::PendingJoin`]).
    pub fn joined(conn: Connection, welcome: Welcome) -> Result<Self> {
        Self::start(vec![conn], welcome, ClockParams::networked())
    }

    /// Regenerates the map a welcome describes and checks it against the
    /// server's hash.
    fn build_map(welcome: &Welcome) -> Result<Map, Lost> {
        let config = &welcome.config;
        let map = Map::generate(welcome.map_seed, &config.terrain, &config.map);
        if map.content_hash() != welcome.map_hash {
            return Err(Lost(format!(
                "this game builds a different map than the server's (hash {:016x}, server \
                 {:016x}): the two are different versions",
                map.content_hash(),
                welcome.map_hash
            )));
        }
        Ok(map)
    }

    /// A camera over `player`'s own army, from a little toward the middle.
    fn home_camera(map: &Map, config: &SimConfig, player: PlayerId) -> RtsCamera {
        let team = player.team().unwrap_or(Team::A);
        let home = config.terrain.spawn_center(team);
        let center = map.terrain().center();
        let start = home + (center - home).normalize_or_zero() * 25.0;
        RtsCamera::new(CameraParams::default(), start, 80.0, map.terrain())
    }

    fn start(conns: Vec<Connection>, welcome: Welcome, clock: ClockParams) -> Result<Self> {
        let map = Self::build_map(&welcome)?;
        let camera = Self::home_camera(&map, &welcome.config, welcome.player);
        Ok(Self {
            map,
            players: vec![welcome.player; conns.len()],
            conns,
            active: 0,
            map_seed: welcome.map_seed,
            map_version: 0,
            roster: Roster::default(),
            forfeits_at: [None; 2],
            match_state: MatchState::Playing,
            starts_at: None,
            counted: None,
            cues: Vec::new(),
            buffer: SnapshotBuffer::new(clock),
            view: View::default(),
            camera,
            selection: Selection::default(),
            groups: ControlGroups::default(),
            markers: Vec::new(),
            config: *welcome.config,
            dying: Vec::new(),
            flashes: Vec::new(),
            shot_starts: HashMap::new(),
            picking: PickParams::default(),
            contours: true,
            shadows: true,
            show_paths: false,
            paths: Vec::new(),
            wireframe: false,
        })
    }

    /// The server set up a new match on this connection (another map
    /// before the start, or a rematch): everything about the old one goes.
    fn new_match(&mut self, welcome: Welcome) -> Result<(), Lost> {
        log::info!(
            "new match: map {}, playing {:?}",
            welcome.map_seed,
            welcome.player.team()
        );
        self.map = Self::build_map(&welcome)?;
        self.map_seed = welcome.map_seed;
        self.map_version += 1;
        self.camera = Self::home_camera(&self.map, &welcome.config, welcome.player);
        self.config = *welcome.config;
        // Ticks start over, so the old snapshots mean nothing.
        self.buffer = SnapshotBuffer::new(self.buffer.params().clone());
        self.view = View::default();
        self.selection.clear();
        self.groups.clear();
        self.markers.clear();
        self.dying.clear();
        self.flashes.clear();
        self.shot_starts.clear();
        // The server forgot who was watching paths.
        self.show_paths = false;
        self.paths.clear();
        Ok(())
    }

    /// One message from the server on seat `seat`.
    fn handle(&mut self, seat: usize, msg: ServerMsg, now: Instant) -> Result<(), Lost> {
        match msg {
            ServerMsg::Welcome { .. } => {
                let Some(welcome) = Welcome::from_msg(&msg) else {
                    return Ok(());
                };
                self.players[seat] = welcome.player;
                if seat == 0 {
                    self.new_match(welcome)?;
                }
            }
            ServerMsg::Snapshot(s) if seat == 0 => self.push(s, now),
            ServerMsg::Match(state) if seat == 0 => {
                self.starts_at = match state {
                    MatchState::Starting { ticks } => Some(now + ticks_time(ticks)),
                    _ => None,
                };
                if state != self.match_state {
                    log::info!("match: {state:?}");
                    self.sound_for_state(state);
                }
                self.match_state = state;
            }
            ServerMsg::Roster(roster) if seat == 0 => {
                for (at, seat) in self.forfeits_at.iter_mut().zip(&roster.seats) {
                    *at = match seat.status {
                        SeatStatus::Away { ticks_left } => Some(now + ticks_time(ticks_left)),
                        _ => None,
                    };
                }
                self.roster = roster;
            }
            ServerMsg::DebugPaths { paths, .. } if seat == self.active => self.paths = paths,
            _ => {}
        }
        Ok(())
    }

    /// The sound of the match moving to `state`.
    fn sound_for_state(&mut self, state: MatchState) {
        let sound = match (self.match_state, state) {
            (MatchState::Starting { .. }, MatchState::Playing) => Sound::Start,
            (_, MatchState::Over { outcome, .. }) => match (outcome, self.players.as_slice()) {
                (Outcome::Won(team), [me]) if me.team() == Some(team) => Sound::Win,
                (Outcome::Won(_), [_]) => Sound::Lose,
                // A draw, or both sides are ours.
                _ => Sound::Draw,
            },
            _ => return,
        };
        self.cue(sound, None);
    }

    fn cue(&mut self, sound: Sound, at: Option<Vec2>) {
        // Nobody may be listening (screenshots, tests): don't pile up.
        if self.cues.len() < 256 {
            self.cues.push(Cue { sound, at });
        }
    }

    /// The sounds queued since the last call.
    pub fn take_cues(&mut self) -> Vec<Cue> {
        std::mem::take(&mut self.cues)
    }

    /// Where sounds are heard from.
    pub fn listener(&self) -> Listener {
        Listener {
            focus: self.camera.focus,
            distance: self.camera.distance,
        }
    }

    /// Who is in the match.
    pub fn roster(&self) -> &Roster {
        &self.roster
    }

    /// Seconds until `team`'s dropped-out player forfeits, if they have
    /// dropped out.
    pub fn forfeits_in(&self, team: Team, now: Instant) -> Option<f32> {
        let at = self.forfeits_at[team.player().0 as usize]?;
        Some(at.saturating_duration_since(now).as_secs_f32())
    }

    /// Ticks left on the match clock, if there is a time limit.
    pub fn ticks_left(&self) -> Option<u32> {
        self.buffer.latest()?.ticks_left
    }

    /// Before the match: say we are ready, or not after all.
    pub fn set_ready(&mut self, ready: bool) -> Result<(), Lost> {
        self.send_all(ClientMsg::Ready(ready))
    }

    /// Before the match: ask for another map (only blue is listened to).
    pub fn reroll(&mut self) -> Result<(), Lost> {
        self.send_all(ClientMsg::Reroll)
    }

    /// After the match: ask for a rematch, or take that back.
    pub fn ask_rematch(&mut self, rematch: bool) -> Result<(), Lost> {
        self.send_all(ClientMsg::Rematch(rematch))
    }

    /// Sends on every seat we hold (both, in the offline sandbox).
    fn send_all(&mut self, msg: ClientMsg) -> Result<(), Lost> {
        for conn in &mut self.conns {
            conn.send(msg.clone())?;
        }
        Ok(())
    }

    /// Where the match stands.
    pub fn match_state(&self) -> MatchState {
        self.match_state
    }

    /// Seconds until a counted-down start.
    pub fn starts_in(&self, now: Instant) -> Option<f32> {
        Some(self.starts_at?.saturating_duration_since(now).as_secs_f32())
    }

    /// How the match ended, and why. The server's ruling if it has made
    /// one; otherwise what the view shows.
    pub fn result(&self) -> Option<(Outcome, EndReason)> {
        match (self.match_state, self.view.outcome) {
            (MatchState::Over { outcome, reason }, _) => Some((outcome, reason)),
            (_, Outcome::Ongoing) => None,
            (_, outcome) => Some((outcome, EndReason::WipedOut)),
        }
    }

    /// How many seats we play.
    pub fn seats(&self) -> usize {
        self.conns.len()
    }

    /// Link quality, in a match we joined over the network.
    pub fn net_stats(&self) -> Option<NetStats> {
        self.conns[0].stats()
    }

    fn push(&mut self, s: hills_proto::Snapshot, now: Instant) {
        for p in &s.projectiles {
            self.shot_starts.entry(p.id).or_insert((p.pos, s.tick));
        }
        let tick = s.tick;
        self.shot_starts
            .retain(|_, (_, seen)| seen.saturating_add(SHOT_START_TTL_TICKS) >= tick);
        self.buffer.push(s, now);
    }

    /// The player you're controlling.
    pub fn me(&self) -> PlayerId {
        self.players[self.active]
    }

    /// The players we hold seats for: one, or both in the offline sandbox.
    pub fn mine(&self) -> &[PlayerId] {
        &self.players
    }

    pub fn active_seat(&self) -> usize {
        self.active
    }

    /// Hands control to another local seat.
    pub fn set_active_seat(&mut self, seat: usize) {
        if seat < self.conns.len() && seat != self.active {
            // The path overlay follows the seat. A failed send means the
            // server is gone, which `poll` reports.
            let watching = self.show_paths;
            if watching {
                let _ = self.send_debug(ClientMsg::DebugShowPaths(false));
            }
            self.active = seat;
            self.selection.clear();
            self.paths.clear();
            if watching {
                let _ = self.send_debug(ClientMsg::DebugShowPaths(true));
            }
        }
    }

    /// Drains every connection. An error once the server is gone or has
    /// refused us, with the reason.
    pub fn poll(&mut self, now: Instant) -> Result<(), Lost> {
        for seat in 0..self.conns.len() {
            while let Some(msg) = self.conns[seat].try_recv()? {
                if let ServerMsg::Refused { reason } = msg {
                    return Err(Lost(reason));
                }
                self.handle(seat, msg, now)?;
            }
        }
        Ok(())
    }

    /// Refreshes the interpolated view, starts effects for its new events,
    /// and drops stale selection, markers and effects.
    pub fn update_view(&mut self, now: Instant) {
        let prev = std::mem::take(&mut self.view);
        self.view = self.buffer.sample(now);
        let mut cues = Vec::new();
        // A unit that just died is only in the previous view.
        let pos = |view: &View, id: UnitId| view.units.iter().find(|u| u.id == id).map(|u| u.pos);
        for e in &self.view.events {
            match *e {
                Event::Died { unit } => {
                    if let Some(u) = prev.units.iter().find(|u| u.id == unit) {
                        cues.push((Sound::Death, u.pos));
                        self.dying.push(Dying {
                            unit: u.clone(),
                            born: now,
                        });
                    }
                }
                Event::Hit { target, .. } => {
                    self.flashes.push((target, now));
                    if let Some(at) = pos(&self.view, target).or_else(|| pos(&prev, target)) {
                        cues.push((Sound::Hit, at));
                    }
                }
                Event::Fired { unit, .. } => {
                    if let Some(at) = pos(&self.view, unit).or_else(|| pos(&prev, unit)) {
                        cues.push((Sound::Shot, at));
                    }
                }
                Event::Missed { .. } => {}
            }
        }
        for (sound, at) in cues {
            self.cue(sound, Some(at));
        }
        // The countdown: a tick as each second begins.
        let second = self
            .starts_in(now)
            .map(|s| s.ceil() as u32)
            .filter(|&s| s >= 1);
        if second != self.counted {
            self.counted = second;
            if second.is_some() {
                self.cue(Sound::Tick, None);
            }
        }
        self.prune(now);
    }

    fn prune(&mut self, now: Instant) {
        let me = self.me();
        let view = &self.view;
        let mine = |id| view.units.iter().any(|u| u.id == id && u.owner == me);
        self.selection.retain(mine);
        // The view is empty for a moment at the start of a match; groups
        // can't have been made yet then.
        self.groups.retain(mine);
        self.markers
            .retain(|m| now.saturating_duration_since(m.born) < MARKER_LIFETIME);
        self.dying
            .retain(|d| now.saturating_duration_since(d.born) < DEATH_FADE);
        self.flashes
            .retain(|&(_, born)| now.saturating_duration_since(born) < HIT_FLASH);
    }

    /// Enemy units' ids and positions in the current view.
    pub fn enemy_units(&self) -> impl Iterator<Item = (UnitId, Vec2)> + '_ {
        let me = self.me();
        self.view
            .units
            .iter()
            .filter(move |u| u.owner != me)
            .map(|u| (u.id, u.pos))
    }

    /// The enemy unit under the cursor.
    pub fn enemy_at(&self, proj: &Projector, cursor: Vec2) -> Option<UnitId> {
        picking::pick_unit(
            proj,
            self.map.terrain(),
            cursor,
            self.enemy_units(),
            &self.picking,
        )
    }

    /// The damage bonus (a fraction) your selected units would get against
    /// `target`, averaged over the selection. `None` if nothing is selected
    /// or the target isn't in view.
    pub fn selection_bonus(&self, target: UnitId) -> Option<f32> {
        let target = self.view.units.iter().find(|u| u.id == target)?;
        let th = self.map.terrain().height_at(target.pos);
        let bonuses: Vec<f32> = self
            .view
            .units
            .iter()
            .filter(|u| self.selection.contains(u.id))
            .map(|u| {
                rules::elevation_bonus(
                    self.map.terrain().height_at(u.pos) - th,
                    &self.config.combat,
                )
            })
            .collect();
        (!bonuses.is_empty()).then(|| bonuses.iter().sum::<f32>() / bonuses.len() as f32)
    }

    /// The speed multiplier for walking over the ground at `at`, in the
    /// direction from the selection's centroid toward it.
    pub fn slope_multiplier_toward(&self, at: Vec2) -> Option<f32> {
        let selected: Vec<Vec2> = self
            .own_units()
            .filter(|(id, _)| self.selection.contains(*id))
            .map(|(_, pos)| pos)
            .collect();
        if selected.is_empty() {
            return None;
        }
        let centroid = selected.iter().sum::<Vec2>() / selected.len() as f32;
        let dir = (at - centroid).normalize_or_zero();
        if dir == Vec2::ZERO {
            return None;
        }
        let grade = self.map.terrain().gradient_at(at).dot(dir);
        Some(rules::slope_speed_multiplier(grade, &self.config.slope))
    }

    /// Your units' ids and positions in the current view.
    pub fn own_units(&self) -> impl Iterator<Item = (UnitId, Vec2)> + '_ {
        let me = self.me();
        self.view
            .units
            .iter()
            .filter(move |u| u.owner == me)
            .map(|u| (u.id, u.pos))
    }

    /// A click: selects the unit of yours under the cursor (or nothing).
    /// Returns that unit.
    pub fn click_select(&mut self, proj: &Projector, cursor: Vec2, add: bool) -> Option<UnitId> {
        let hit = picking::pick_unit(
            proj,
            self.map.terrain(),
            cursor,
            self.own_units(),
            &self.picking,
        );
        self.selection.click(hit, add);
        hit
    }

    /// A double click on a unit: selects all your units on screen.
    pub fn select_visible(&mut self, proj: &Projector, viewport: Vec2, add: bool) {
        self.box_select(proj, ScreenRect::from_corners(Vec2::ZERO, viewport), add);
    }

    /// `Ctrl+number`: the selection becomes control group `n`.
    pub fn set_group(&mut self, n: usize) {
        self.groups.set(n, self.selection.ids());
    }

    /// A number key: selects control group `n` (with `add`, adds it to the
    /// selection). Pressed twice quickly, the camera goes to the group. An
    /// empty group does nothing.
    pub fn select_group(&mut self, n: usize, add: bool, now: Instant) {
        let ids = self.groups.get(n).to_vec();
        if ids.is_empty() {
            return;
        }
        let double = self.groups.tap(n, now);
        self.selection.set(ids.iter().copied(), add);
        if double {
            let at: Vec<Vec2> = self
                .own_units()
                .filter(|(id, _)| ids.contains(id))
                .map(|(_, pos)| pos)
                .collect();
            if !at.is_empty() {
                let center = at.iter().sum::<Vec2>() / at.len() as f32;
                self.camera.focus = center;
                self.camera.focus_height = self.map.terrain().height_at(center);
            }
        }
    }

    /// The units in control group `n`.
    #[cfg(test)]
    pub fn group(&self, n: usize) -> &[UnitId] {
        self.groups.get(n)
    }

    pub fn box_select(&mut self, proj: &Projector, rect: ScreenRect, add: bool) {
        let hits: Vec<UnitId> = self
            .own_units()
            .filter(|&(_, pos)| {
                let center = picking::unit_center(self.map.terrain(), pos, &self.picking);
                proj.world_to_screen(center)
                    .is_some_and(|p| rect.contains(p))
            })
            .map(|(id, _)| id)
            .collect();
        self.selection.set(hits, add);
    }

    pub fn select_all(&mut self) {
        let ids: Vec<UnitId> = self.own_units().map(|(id, _)| id).collect();
        self.selection.set(ids, false);
    }

    /// The ground point under the cursor.
    pub fn ground_at(&self, proj: &Projector, cursor: Vec2) -> Option<Vec3> {
        let (origin, dir) = proj.ray(cursor);
        picking::pick_ground(self.map.terrain(), origin, dir, &self.picking)
    }

    /// Sends a command for the selected units. Returns `false` if nothing is
    /// selected or the server is gone.
    fn order(&mut self, make: impl FnOnce(Vec<UnitId>) -> Command) -> bool {
        if self.selection.ids().is_empty() {
            return false;
        }
        let cmd = make(self.selection.ids().to_vec());
        let sent = self.conns[self.active]
            .send(ClientMsg::Command(cmd))
            .is_ok();
        if sent {
            self.cue(Sound::Ack, None);
        }
        sent
    }

    fn mark(&mut self, kind: MarkerKind, now: Instant) {
        self.markers.push(Marker { kind, born: now });
    }

    /// Right click: attack the enemy under the cursor, or move to the
    /// ground under it.
    pub fn order_right_click(&mut self, proj: &Projector, cursor: Vec2, now: Instant) -> bool {
        if let Some(target) = self.enemy_at(proj, cursor) {
            let sent = self.order(|units| Command::Attack { units, target });
            if sent {
                self.mark(MarkerKind::Unit(target), now);
            }
            return sent;
        }
        match self.ground_at(proj, cursor) {
            Some(g) => self.order_move(Vec2::new(g.x, g.z), now),
            None => false,
        }
    }

    pub fn order_move(&mut self, target: Vec2, now: Instant) -> bool {
        let sent = self.order(|units| Command::Move { units, target });
        if sent {
            self.mark(MarkerKind::Ground(target, MOVE_COLOR), now);
        }
        sent
    }

    pub fn order_attack_move(&mut self, target: Vec2, now: Instant) -> bool {
        let sent = self.order(|units| Command::AttackMove { units, target });
        if sent {
            self.mark(MarkerKind::Ground(target, ATTACK_COLOR), now);
        }
        sent
    }

    pub fn order_stop(&mut self) -> bool {
        self.order(|units| Command::Stop { units })
    }

    pub fn order_hold(&mut self) -> bool {
        self.order(|units| Command::Hold { units })
    }

    /// Every local seat orders all its units to attack-move to the map
    /// center: a quick battle for testing, screenshots and `--battle`.
    pub fn order_battle(&mut self) -> Result<()> {
        let center = self.map.terrain().center();
        for seat in 0..self.conns.len() {
            let player = self.players[seat];
            let units = self
                .view
                .units
                .iter()
                .filter(|u| u.owner == player)
                .map(|u| u.id)
                .collect();
            self.send_as(
                seat,
                Command::AttackMove {
                    units,
                    target: center,
                },
            )?;
        }
        Ok(())
    }

    pub fn show_paths(&self) -> bool {
        self.show_paths
    }

    /// Turns the path overlay on or off: asks the server (on the active
    /// seat) to start or stop sending paths.
    pub fn set_show_paths(&mut self, on: bool) -> Result<()> {
        if on != self.show_paths {
            self.show_paths = on;
            self.paths.clear();
            self.send_debug(ClientMsg::DebugShowPaths(on))?;
        }
        Ok(())
    }

    /// Sends a debug message (tuning, restart) on the active seat.
    pub fn send_debug(&mut self, msg: ClientMsg) -> Result<()> {
        Ok(self.conns[self.active].send(msg)?)
    }

    /// Sends a command as an arbitrary local seat (screenshot setup).
    pub fn send_as(&mut self, seat: usize, cmd: Command) -> Result<()> {
        Ok(self.conns[seat].send(ClientMsg::Command(cmd))?)
    }

    /// Unit instances and overlay geometry for the current view, with
    /// camera-facing pieces turned toward `eye`.
    pub fn scene(&self, now: Instant, eye: Vec3) -> (Vec<MeshInstance>, Vec<OverlayVertex>) {
        let mut units = Vec::with_capacity(self.view.units.len() + self.dying.len());
        for u in &self.view.units {
            // A fresh hit flashes the unit brighter.
            let flash = self
                .flashes
                .iter()
                .rev()
                .find(|(id, _)| *id == u.id)
                .map_or(0.0, |&(_, born)| {
                    0.7 * (1.0 - age(now, born, HIT_FLASH)).clamp(0.0, 1.0)
                });
            let color = team_color(u.owner).map(|c| c + (1.0 - c) * flash);
            units.push(MeshInstance::unit(
                self.map.terrain().surface_point(u.pos),
                u.facing,
                color,
                1.0 + flash,
            ));
        }
        for d in &self.dying {
            let a = age(now, d.born, DEATH_FADE).clamp(0.0, 1.0);
            let ground =
                self.map.terrain().surface_point(d.unit.pos) - Vec3::Y * (DEATH_SINK_M * a);
            units.push(MeshInstance::unit(
                ground,
                d.unit.facing,
                team_color(d.unit.owner),
                1.0 - 0.7 * a,
            ));
        }

        let mut overlay = Vec::new();
        for u in &self.view.units {
            if self.selection.contains(u.id) {
                overlay::ring(
                    &mut overlay,
                    self.map.terrain(),
                    u.pos,
                    0.9,
                    0.16,
                    RING_COLOR,
                );
            }
        }
        if self.show_paths {
            for path in &self.paths {
                if !self.selection.contains(path.unit) {
                    continue;
                }
                let Some(u) = self.view.units.iter().find(|u| u.id == path.unit) else {
                    continue;
                };
                let points: Vec<Vec2> = std::iter::once(u.pos)
                    .chain(path.waypoints.iter().copied())
                    .collect();
                overlay::path(
                    &mut overlay,
                    self.map.terrain(),
                    &points,
                    0.14,
                    eye,
                    PATH_COLOR,
                );
                for w in &path.waypoints {
                    overlay::ring(&mut overlay, self.map.terrain(), *w, 0.3, 0.12, PATH_COLOR);
                }
            }
        }
        for m in &self.markers {
            let age = age(now, m.born, MARKER_LIFETIME);
            let alpha = (1.0 - age).clamp(0.0, 1.0);
            let (pos, radius, [r, g, b]) = match m.kind {
                MarkerKind::Ground(pos, color) => (pos, 1.6 * (1.0 - 0.6 * age), color),
                MarkerKind::Unit(id) => match self.view.units.iter().find(|u| u.id == id) {
                    Some(u) => (u.pos, 1.3, ATTACK_COLOR),
                    None => continue,
                },
            };
            overlay::ring(
                &mut overlay,
                self.map.terrain(),
                pos,
                radius,
                0.2,
                [r, g, b, alpha],
            );
        }
        for p in &self.view.projectiles {
            let start = self.shot_starts.get(&p.id).map_or(p.pos, |&(s, _)| s);
            let flight = start.distance(p.aim);
            if flight < 1e-3 {
                continue;
            }
            let ground = Vec2::new(p.aim.x - start.x, p.aim.z - start.z).length();
            // Progress along the sim's straight line, plus a cosmetic arc that
            // is zero at both ends, so shots land where the sim says.
            let at = |s: f32| {
                let s = s.clamp(0.0, 1.0);
                start.lerp(p.aim, s) + Vec3::Y * (SHOT_ARC * ground * 4.0 * s * (1.0 - s))
            };
            let s = 1.0 - p.pos.distance(p.aim) / flight;
            let tail = at(s - SHOT_LENGTH / flight);
            overlay::strip(
                &mut overlay,
                tail,
                at(s),
                SHOT_WIDTH,
                eye,
                shot_color(p.owner),
            );
        }
        let max_hp = self.config.unit.max_hp;
        for u in &self.view.units {
            if u.hp >= max_hp {
                continue;
            }
            let center = self.map.terrain().surface_point(u.pos) + Vec3::Y * BAR_HEIGHT;
            let left = center - Vec3::X * (BAR_WIDTH * 0.5);
            let frac = (u.hp / max_hp).clamp(0.0, 1.0);
            overlay::strip(
                &mut overlay,
                left,
                left + Vec3::X * BAR_WIDTH,
                BAR_THICKNESS,
                eye,
                [0.0, 0.0, 0.0, 0.65],
            );
            if frac > 0.0 {
                overlay::strip(
                    &mut overlay,
                    left,
                    left + Vec3::X * (BAR_WIDTH * frac),
                    BAR_THICKNESS * 0.65,
                    eye,
                    health_color(frac),
                );
            }
        }
        (units, overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hills_server::{AiConfig, LocalTransport, Seat, Server, ServerConfig};
    use hills_sim::PlayerId;

    use crate::conn::{Joining, PendingJoin};
    use hills_proto::{MatchState, SeatStatus};
    use hills_server::{MatchRules, NetConfig, NetServer, NetTransport};
    use hills_sim::Outcome;

    /// Joins the server at `addr`, ticking it until the welcome arrives.
    fn join(server: &mut Server<NetTransport>, addr: &str) -> Game {
        let mut pending = PendingJoin::start(addr, crate::settings::random_key(), None).unwrap();
        for _ in 0..2000 {
            server.tick();
            match pending.poll().expect("refused") {
                Joining::Waiting(p) => pending = p,
                Joining::Welcomed(conn, welcome) => return Game::joined(conn, welcome).unwrap(),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("never welcomed");
    }

    /// Ticks the server and polls the games until `done`.
    fn until(
        server: &mut Server<NetTransport>,
        games: &mut [&mut Game],
        what: &str,
        done: impl Fn(&[&mut Game]) -> bool,
    ) {
        for _ in 0..5000 {
            if done(games) {
                return;
            }
            server.tick();
            for game in games.iter_mut() {
                game.poll(Instant::now()).expect("connection lost");
                game.update_view(Instant::now());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("timed out waiting for {what}");
    }

    /// Two games join a server over UDP: each sees its own side, the
    /// stages of the match, and a forfeit when the other leaves.
    #[test]
    fn two_games_join_over_udp() {
        let net = NetServer::bind("127.0.0.1:0".parse().unwrap(), NetConfig::default()).unwrap();
        let transport = NetTransport::new(net, &[PlayerId(0), PlayerId(1)]);
        let addr = transport.local_addr().to_string();
        let config = ServerConfig {
            seed: 4,
            rules: MatchRules {
                countdown_ticks: 40,
                ..MatchRules::networked()
            },
            ..ServerConfig::default()
        };
        let mut server = Server::new(config, transport);

        let mut blue = join(&mut server, &addr);
        until(&mut server, &mut [&mut blue], "the field", |g| {
            !g[0].view.units.is_empty()
        });
        assert_eq!(blue.me(), PlayerId(0));
        assert_eq!(blue.match_state(), MatchState::Waiting);
        assert_eq!(blue.view.units.len(), 40);
        assert!(blue.net_stats().is_some());

        let mut red = join(&mut server, &addr);
        assert_eq!(red.me(), PlayerId(1));
        // Each camera starts over its own army: blue's in the west.
        assert!(blue.camera.focus.x < -20.0 && red.camera.focus.x > 20.0);

        // Both in the lobby; each sees the other get ready.
        until(&mut server, &mut [&mut blue, &mut red], "the lobby", |g| {
            g.iter().all(|g| g.match_state() == MatchState::Lobby)
        });
        assert_eq!(red.roster().seat(Team::A).status, SeatStatus::Here);
        blue.set_ready(true).unwrap();
        until(
            &mut server,
            &mut [&mut blue, &mut red],
            "blue's ready",
            |g| g[1].roster().seat(Team::A).ready,
        );
        assert_eq!(server.sim().tick(), 0);
        red.set_ready(true).unwrap();
        until(
            &mut server,
            &mut [&mut blue, &mut red],
            "the countdown",
            |g| {
                g.iter()
                    .all(|g| matches!(g.match_state(), MatchState::Starting { .. }))
            },
        );
        let secs = red.starts_in(Instant::now()).unwrap();
        assert!(secs > 0.5 && secs <= 2.0, "starts in {secs}");
        until(&mut server, &mut [&mut blue, &mut red], "the start", |g| {
            g.iter().all(|g| g.match_state() == MatchState::Playing)
        });
        assert_eq!(red.starts_in(Instant::now()), None);
        assert_eq!(red.result(), None);
        // The countdown ticked and the start sounded, from nowhere in
        // particular.
        let heard = red.take_cues();
        for sound in [Sound::Tick, Sound::Start] {
            assert!(heard.contains(&Cue { sound, at: None }), "no {sound:?}");
        }
        until(&mut server, &mut [&mut blue, &mut red], "the clock", |g| {
            g.iter().all(|g| g.ticks_left().is_some())
        });

        // Red selects and orders its own units, not blue's.
        red.select_all();
        assert_eq!(red.selection.ids().len(), 20);
        assert!(red.order_hold());
        assert_eq!(
            red.take_cues(),
            [Cue {
                sound: Sound::Ack,
                at: None
            }]
        );

        // Control groups: stored, recalled, and a double tap moves the
        // camera to the group.
        red.set_group(2);
        red.selection.clear();
        let now = Instant::now();
        red.select_group(5, false, now);
        assert!(
            red.selection.ids().is_empty(),
            "an empty group does nothing"
        );
        red.select_group(2, false, now);
        assert_eq!(red.selection.ids().len(), 20);
        assert_eq!(red.group(2).len(), 20);
        red.camera.focus = Vec2::ZERO;
        red.select_group(2, false, now + Duration::from_millis(100));
        assert!(
            red.camera.focus.x > 20.0,
            "the camera didn't go to the group"
        );

        // Blue closes the game: red wins by forfeit.
        drop(blue);
        until(&mut server, &mut [&mut red], "the forfeit", |g| {
            g[0].result().is_some()
        });
        assert_eq!(
            red.result(),
            Some((Outcome::Won(Team::B), EndReason::Forfeit))
        );
        assert!(red.take_cues().iter().any(|c| c.sound == Sound::Win));
    }

    /// A rematch through two games: sides swap, each game follows its new
    /// army onto the new map, and what it knew of the old match is gone.
    #[test]
    fn games_follow_a_rematch() {
        let net = NetServer::bind("127.0.0.1:0".parse().unwrap(), NetConfig::default()).unwrap();
        let transport = NetTransport::new(net, &[PlayerId(0), PlayerId(1)]);
        let addr = transport.local_addr().to_string();
        let mut config = ServerConfig {
            seed: 11,
            rules: MatchRules {
                countdown_ticks: 4,
                ..MatchRules::networked()
            },
            ..ServerConfig::default()
        };
        // Short matches that end on time.
        config.sim.limits.time_limit = 2.0;
        let mut server = Server::new(config, transport);
        let mut blue = join(&mut server, &addr);
        let mut red = join(&mut server, &addr);
        blue.set_ready(true).unwrap();
        red.set_ready(true).unwrap();
        until(&mut server, &mut [&mut blue, &mut red], "the start", |g| {
            g.iter()
                .all(|g| g.match_state() == MatchState::Playing && !g.view.units.is_empty())
        });
        blue.select_all();
        blue.set_group(0);
        until(&mut server, &mut [&mut blue, &mut red], "the end", |g| {
            g.iter().all(|g| g.result().is_some())
        });
        assert_eq!(blue.result(), Some((Outcome::Draw, EndReason::TimeUp)));
        assert_eq!((blue.map_seed, blue.map_version), (11, 0));

        blue.ask_rematch(true).unwrap();
        until(
            &mut server,
            &mut [&mut blue, &mut red],
            "blue's request",
            |g| g[1].roster().seat(Team::A).rematch,
        );
        assert_eq!(red.map_version, 0);
        red.ask_rematch(true).unwrap();
        until(
            &mut server,
            &mut [&mut blue, &mut red],
            "the rematch",
            |g| {
                g.iter()
                    .all(|g| g.map_version == 1 && g.match_state() == MatchState::Playing)
            },
        );
        // Sides swapped, on the next map.
        assert_eq!((blue.me(), red.me()), (PlayerId(1), PlayerId(0)));
        assert_eq!((blue.map_seed, red.map_seed), (12, 12));
        assert_eq!(blue.map.content_hash(), server.sim().map().content_hash());
        // The game that was blue now looks at the east and commands red's
        // army; its old selection and groups are gone.
        assert!(blue.camera.focus.x > 20.0 && red.camera.focus.x < -20.0);
        assert!(blue.selection.ids().is_empty() && blue.group(0).is_empty());
        assert_eq!(blue.result(), None);
        until(&mut server, &mut [&mut blue, &mut red], "the field", |g| {
            g.iter().all(|g| g.view.units.len() == 40)
        });
        blue.select_all();
        assert_eq!(blue.selection.ids().len(), 20);
        let mine = blue.view.units.iter().filter(|u| u.owner == PlayerId(1));
        assert!(mine.clone().count() == 20 && mine.clone().all(|u| u.pos.x > 0.0));
        assert!(blue.order_hold());
    }

    /// A server that goes away ends the game's connection with a reason.
    #[test]
    fn a_vanished_server_is_reported() {
        let net = NetServer::bind("127.0.0.1:0".parse().unwrap(), NetConfig::default()).unwrap();
        let transport = NetTransport::new(net, &[PlayerId(0)]);
        let addr = transport.local_addr().to_string();
        let mut server = Server::new(ServerConfig::default(), transport);
        let mut game = join(&mut server, &addr);
        drop(server);
        let lost = (0..2000).find_map(|_| {
            std::thread::sleep(Duration::from_millis(1));
            game.poll(Instant::now()).err()
        });
        assert_eq!(lost.unwrap().0, "the server closed the connection");
    }

    /// Offline play against the AI: the client holds only blue's seat, and
    /// the AI moves red.
    #[test]
    fn connects_with_an_ai_opponent() {
        let (transport, mut conns) = LocalTransport::new(&[PlayerId(0), PlayerId(1)]);
        conns.truncate(1);
        let config = ServerConfig {
            seed: 2,
            seats: [Seat::Human, Seat::Ai(AiConfig::default())],
            ..ServerConfig::default()
        };
        let mut server = Server::new(config, transport);
        let red = |s: &Server<LocalTransport>| -> Vec<Vec2> {
            s.sim()
                .units()
                .iter()
                .filter(|u| u.owner == PlayerId(1))
                .map(|u| u.pos)
                .collect()
        };
        let start = red(&server);
        let mut game = Game::connect(conns, || server.tick()).expect("connect");
        assert_eq!(game.me(), PlayerId(0));
        for _ in 0..40 {
            server.tick();
        }
        assert_ne!(red(&server), start, "the AI didn't move red");

        // Blue stands still and the AI wins: the fight is heard where it
        // happens, and the loss at the end.
        let mut heard = Vec::new();
        for _ in 0..6000 {
            server.tick();
            game.poll(Instant::now()).unwrap();
            if let Some(s) = game.buffer.latest() {
                // Step the view a snapshot at a time, as fast as the server
                // ticks, by pretending each arrives a tick after the last.
                let at = Instant::now() + Duration::from_secs(3600) + super::ticks_time(s.tick);
                game.update_view(at);
            }
            heard.extend(game.take_cues());
            if game.result().is_some() {
                break;
            }
        }
        assert_eq!(game.result().map(|r| r.0), Some(Outcome::Won(Team::B)));
        for sound in [Sound::Shot, Sound::Hit, Sound::Death] {
            let cue = heard.iter().find(|c| c.sound == sound);
            let at = cue.unwrap_or_else(|| panic!("no {sound:?}")).at;
            assert!(at.is_some(), "{sound:?} has no place");
        }
        // (The result arrives a moment before the view shows the last
        // deaths, so it isn't the last thing heard.)
        assert!(heard.iter().any(|c| c.sound == Sound::Lose));
    }
}
