//! Client-side game state, independent of the window: connections, the
//! interpolated view, camera, selection and what to draw.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glam::{Vec2, Vec3};
use hills_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
use hills_server::LocalConnection;
use hills_sim::{Command, PlayerId, Team, Terrain, UnitId};

use crate::camera::{CameraParams, Projector, RtsCamera};
use crate::net::{ClockParams, SnapshotBuffer, View};
use crate::picking::{self, PickParams};
use crate::render::{OverlayVertex, UnitInstance, overlay};
use crate::selection::{ScreenRect, Selection};

/// Linear RGB team colors.
pub const TEAM_A_COLOR: [f32; 3] = [0.10, 0.28, 0.85];
pub const TEAM_B_COLOR: [f32; 3] = [0.80, 0.12, 0.08];
const RING_COLOR: [f32; 4] = [0.25, 1.0, 0.35, 0.9];
const MARKER_COLOR: [f32; 3] = [1.0, 0.95, 0.4];
const MARKER_LIFETIME: Duration = Duration::from_millis(800);

fn team_color(owner: PlayerId) -> [f32; 3] {
    match owner.team() {
        Some(Team::B) => TEAM_B_COLOR,
        _ => TEAM_A_COLOR,
    }
}

pub struct MoveMarker {
    pub pos: Vec2,
    pub born: Instant,
}

pub struct Game {
    pub terrain: Terrain,
    /// One connection per local seat. Snapshots from seat 0 drive the view
    /// (all seats see the same world); commands go out on the active seat.
    pub conns: Vec<LocalConnection>,
    active: usize,
    pub buffer: SnapshotBuffer,
    pub view: View,
    pub camera: RtsCamera,
    pub selection: Selection,
    pub markers: Vec<MoveMarker>,
    pub picking: PickParams,
    pub contours: bool,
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
                        ServerMsg::Snapshot(_) => {}
                    }
                }
            }
        }
        let Some(Some(ServerMsg::Welcome {
            terrain_seed,
            terrain_params,
            terrain_hash,
            ..
        })) = welcomes.first().cloned()
        else {
            bail!("no welcome from the server");
        };
        if welcomes.iter().any(Option::is_none) {
            bail!("not every seat was welcomed");
        }
        let terrain = Terrain::generate_rolling_hills(terrain_seed, &terrain_params);
        if terrain.content_hash() != terrain_hash {
            bail!(
                "terrain mismatch: server hash {terrain_hash:016x}, ours {:016x}",
                terrain.content_hash()
            );
        }
        let start = terrain_params.spawn_center(Team::A) + Vec2::new(25.0, 0.0);
        let camera = RtsCamera::new(CameraParams::default(), start, 80.0, &terrain);
        let mut buffer = SnapshotBuffer::new(ClockParams::default());
        let now = Instant::now();
        for s in early {
            buffer.push(s, now);
        }
        Ok(Self {
            terrain,
            conns,
            active: 0,
            buffer,
            view: View::default(),
            camera,
            selection: Selection::default(),
            markers: Vec::new(),
            picking: PickParams::default(),
            contours: true,
            wireframe: false,
        })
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
            self.active = seat;
            self.selection.clear();
        }
    }

    /// Drains every connection. Returns `false` once the server is gone.
    pub fn poll(&mut self, now: Instant) -> bool {
        let mut alive = true;
        for (i, c) in self.conns.iter().enumerate() {
            loop {
                match c.try_recv_checked() {
                    Ok(Some(ServerMsg::Snapshot(s))) if i == 0 => self.buffer.push(s, now),
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        alive = false;
                        break;
                    }
                }
            }
        }
        alive
    }

    /// Refreshes the interpolated view and drops stale selection and markers.
    pub fn update_view(&mut self, now: Instant) {
        self.view = self.buffer.sample(now);
        self.prune(now);
    }

    fn prune(&mut self, now: Instant) {
        let me = self.me();
        let view = &self.view;
        self.selection
            .retain(|id| view.units.iter().any(|u| u.id == id && u.owner == me));
        self.markers
            .retain(|m| now.saturating_duration_since(m.born) < MARKER_LIFETIME);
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
        let hit = picking::pick_unit(proj, &self.terrain, cursor, self.own_units(), &self.picking);
        self.selection.click(hit, add);
    }

    pub fn box_select(&mut self, proj: &Projector, rect: ScreenRect, add: bool) {
        let hits: Vec<UnitId> = self
            .own_units()
            .filter(|&(_, pos)| {
                let center = picking::unit_center(&self.terrain, pos, &self.picking);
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
        picking::pick_ground(&self.terrain, origin, dir, &self.picking)
    }

    /// Orders the selected units to `target`. Returns `false` if nothing is
    /// selected or the server is gone.
    pub fn order_move(&mut self, target: Vec2, now: Instant) -> bool {
        if self.selection.ids().is_empty() {
            return false;
        }
        let cmd = Command::Move {
            units: self.selection.ids().to_vec(),
            target,
        };
        if self.conns[self.active]
            .send(ClientMsg::Command(cmd))
            .is_err()
        {
            return false;
        }
        self.markers.push(MoveMarker {
            pos: target,
            born: now,
        });
        true
    }

    /// Sends a command as an arbitrary local seat (screenshot setup).
    pub fn send_as(&self, seat: usize, cmd: Command) -> Result<()> {
        Ok(self.conns[seat].send(ClientMsg::Command(cmd))?)
    }

    /// Unit instances and overlay geometry for the current view.
    pub fn scene(&self, now: Instant) -> (Vec<UnitInstance>, Vec<OverlayVertex>) {
        let units = self
            .view
            .units
            .iter()
            .map(|u| {
                UnitInstance::new(
                    self.terrain.surface_point(u.pos),
                    u.facing,
                    team_color(u.owner),
                )
            })
            .collect();
        let mut overlay = Vec::new();
        let ring_radius = 0.9;
        for u in &self.view.units {
            if self.selection.contains(u.id) {
                overlay::ring(
                    &mut overlay,
                    &self.terrain,
                    u.pos,
                    ring_radius,
                    0.16,
                    RING_COLOR,
                );
            }
        }
        for m in &self.markers {
            let age =
                now.saturating_duration_since(m.born).as_secs_f32() / MARKER_LIFETIME.as_secs_f32();
            let alpha = (1.0 - age).clamp(0.0, 1.0);
            let [r, g, b] = MARKER_COLOR;
            overlay::ring(
                &mut overlay,
                &self.terrain,
                m.pos,
                1.6 * (1.0 - 0.6 * age),
                0.2,
                [r, g, b, alpha],
            );
        }
        (units, overlay)
    }
}
