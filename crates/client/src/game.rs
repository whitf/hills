//! Client-side game state, independent of the window: connections, the
//! interpolated view, camera, selection and what to draw.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glam::{Vec2, Vec3};
use hills_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg, UnitPath};
use hills_server::LocalConnection;
use hills_sim::{Command, Event, Map, PlayerId, ProjectileId, SimConfig, Team, UnitId, rules};

use crate::camera::{CameraParams, Projector, RtsCamera};
use crate::net::{ClockParams, SnapshotBuffer, View, ViewUnit};
use crate::picking::{self, PickParams};
use crate::render::{MeshInstance, OverlayVertex, overlay};
use crate::selection::{ScreenRect, Selection};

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

fn age(now: Instant, born: Instant, life: Duration) -> f32 {
    now.saturating_duration_since(born).as_secs_f32() / life.as_secs_f32()
}

pub struct Game {
    pub map: Map,
    /// One connection per local seat. Snapshots from seat 0 drive the view
    /// (all seats see the same world); commands go out on the active seat.
    pub conns: Vec<LocalConnection>,
    active: usize,
    pub buffer: SnapshotBuffer,
    pub view: View,
    pub camera: RtsCamera,
    pub selection: Selection,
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
    /// Says hello on every connection and waits for the welcomes, calling
    /// `pump` between polls (to tick a server, or to sleep). Regenerates the
    /// terrain and checks it against the server's hash.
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
                    match msg {
                        ServerMsg::Welcome { .. } => welcomes[i] = Some(msg),
                        ServerMsg::Snapshot(s) if i == 0 => early.push(s),
                        // Offline, the match is always playing (M4b reads
                        // these for network matches).
                        ServerMsg::Snapshot(_)
                        | ServerMsg::DebugPaths { .. }
                        | ServerMsg::Refused { .. }
                        | ServerMsg::Match(_) => {}
                    }
                }
            }
        }
        let Some(Some(ServerMsg::Welcome {
            map_seed,
            map_hash,
            config,
            ..
        })) = welcomes.first().cloned()
        else {
            bail!("no welcome from the server");
        };
        if welcomes.iter().any(Option::is_none) {
            bail!("not every seat was welcomed");
        }
        let map = Map::generate(map_seed, &config.terrain, &config.map);
        if map.content_hash() != map_hash {
            bail!(
                "map mismatch: server hash {map_hash:016x}, ours {:016x}",
                map.content_hash()
            );
        }
        let start = config.terrain.spawn_center(Team::A) + Vec2::new(25.0, 0.0);
        let camera = RtsCamera::new(CameraParams::default(), start, 80.0, map.terrain());
        let mut game = Self {
            map,
            conns,
            active: 0,
            buffer: SnapshotBuffer::new(ClockParams::default()),
            view: View::default(),
            camera,
            selection: Selection::default(),
            markers: Vec::new(),
            config: *config,
            dying: Vec::new(),
            flashes: Vec::new(),
            shot_starts: HashMap::new(),
            picking: PickParams::default(),
            contours: true,
            shadows: true,
            show_paths: false,
            paths: Vec::new(),
            wireframe: false,
        };
        let now = Instant::now();
        for s in early {
            game.push(s, now);
        }
        Ok(game)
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
        self.conns[self.active].player()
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

    /// Drains every connection. Returns `false` once the server is gone.
    pub fn poll(&mut self, now: Instant) -> bool {
        let mut alive = true;
        let mut snapshots = Vec::new();
        for (i, c) in self.conns.iter().enumerate() {
            loop {
                match c.try_recv_checked() {
                    Ok(Some(ServerMsg::Snapshot(s))) if i == 0 => snapshots.push(s),
                    Ok(Some(ServerMsg::DebugPaths { paths, .. })) if i == self.active => {
                        self.paths = paths;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        alive = false;
                        break;
                    }
                }
            }
        }
        for s in snapshots {
            self.push(s, now);
        }
        alive
    }

    /// Refreshes the interpolated view, starts effects for its new events,
    /// and drops stale selection, markers and effects.
    pub fn update_view(&mut self, now: Instant) {
        let prev = std::mem::take(&mut self.view);
        self.view = self.buffer.sample(now);
        for e in &self.view.events {
            match *e {
                Event::Died { unit } => {
                    if let Some(u) = prev.units.iter().find(|u| u.id == unit) {
                        self.dying.push(Dying {
                            unit: u.clone(),
                            born: now,
                        });
                    }
                }
                Event::Hit { target, .. } => self.flashes.push((target, now)),
                _ => {}
            }
        }
        self.prune(now);
    }

    fn prune(&mut self, now: Instant) {
        let me = self.me();
        let view = &self.view;
        self.selection
            .retain(|id| view.units.iter().any(|u| u.id == id && u.owner == me));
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

    pub fn click_select(&mut self, proj: &Projector, cursor: Vec2, add: bool) {
        let hit = picking::pick_unit(
            proj,
            self.map.terrain(),
            cursor,
            self.own_units(),
            &self.picking,
        );
        self.selection.click(hit, add);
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
        self.conns[self.active]
            .send(ClientMsg::Command(cmd))
            .is_ok()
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
    pub fn order_battle(&self) -> Result<()> {
        let center = self.map.terrain().center();
        for (seat, conn) in self.conns.iter().enumerate() {
            let player = conn.player();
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
    pub fn send_debug(&self, msg: ClientMsg) -> Result<()> {
        Ok(self.conns[self.active].send(msg)?)
    }

    /// Sends a command as an arbitrary local seat (screenshot setup).
    pub fn send_as(&self, seat: usize, cmd: Command) -> Result<()> {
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
        let game = Game::connect(conns, || server.tick()).expect("connect");
        assert_eq!(game.me(), PlayerId(0));
        for _ in 0..40 {
            server.tick();
        }
        assert_ne!(red(&server), start, "the AI didn't move red");
    }
}
