//! Snapshot buffering and interpolation (the clock model).
//!
//! Each snapshot's server time is `tick × TICK_DT` (computed in `f64`). On every arrival we take
//! `offset_sample = arrival_local − server_time` and smooth it with an EMA,
//! snapping on the first snapshot or when the error exceeds
//! [`ClockParams::snap_threshold`]. The client renders at
//! `render_server_time = (now_local − offset) − interp_delay` by
//! interpolating the two snapshots that bracket it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use hills_proto::Snapshot;
use hills_sim::{
    Event, OrderKind, Outcome, PlayerId, ProjectileId, TICK_HZ, UnitId, unit::wrap_angle,
};

#[derive(Clone, Debug)]
pub struct ClockParams {
    /// Snapshots kept.
    pub capacity: usize,
    /// EMA weight of each new offset sample.
    pub alpha: f64,
    /// Offset error beyond which the clock snaps (seconds).
    pub snap_threshold: f64,
    /// How far behind the estimated server time we render (seconds). With
    /// `adaptive`, the least.
    pub interp_delay: f64,
    /// Grow the delay when snapshots arrive late or go missing, and shrink
    /// it back when the link is clean. For network play; offline snapshots
    /// are never late.
    pub adaptive: bool,
    /// The most the adaptive delay grows to (seconds).
    pub max_interp_delay: f64,
    /// How fast the memory of lateness and loss fades: the factor applied
    /// per snapshot (0.99 halves it in about 3.5 s).
    pub trouble_decay: f64,
    /// How fast the delay grows and shrinks, as a fraction of real time.
    /// Growing slows what's on screen by that much; shrinking speeds it up.
    pub grow_rate: f64,
    pub shrink_rate: f64,
}

impl ClockParams {
    /// For a match over the network.
    pub fn networked() -> Self {
        Self {
            adaptive: true,
            ..Self::default()
        }
    }
}

impl Default for ClockParams {
    fn default() -> Self {
        Self {
            capacity: 16,
            alpha: 0.1,
            snap_threshold: 0.25,
            interp_delay: 2.0 / TICK_HZ as f64,
            adaptive: false,
            max_interp_delay: 0.25,
            trouble_decay: 0.99,
            grow_rate: 0.10,
            shrink_rate: 0.02,
        }
    }
}

/// One unit at render time.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewUnit {
    pub id: UnitId,
    pub owner: PlayerId,
    pub pos: Vec2,
    pub facing: f32,
    pub hp: f32,
    pub order: OrderKind,
}

/// One projectile at render time, on the sim's straight flight line.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewProjectile {
    pub id: ProjectileId,
    pub owner: PlayerId,
    pub pos: Vec3,
    pub aim: Vec3,
}

/// The interpolated world at one render time.
#[derive(Clone, Debug)]
pub struct View {
    pub units: Vec<ViewUnit>,
    pub projectiles: Vec<ViewProjectile>,
    pub outcome: Outcome,
    /// Events whose tick render time passed since the previous
    /// [`SnapshotBuffer::sample`], oldest first. Each event is handed out
    /// once.
    pub events: Vec<Event>,
    /// Server time (seconds) this view shows.
    pub server_time: f64,
}

impl Default for View {
    fn default() -> Self {
        Self {
            units: Vec::new(),
            projectiles: Vec::new(),
            outcome: Outcome::Ongoing,
            events: Vec::new(),
            server_time: 0.0,
        }
    }
}

pub struct SnapshotBuffer {
    params: ClockParams,
    /// Ordered by tick, oldest first.
    snapshots: VecDeque<Snapshot>,
    /// Local time zero: the first arrival.
    epoch: Option<Instant>,
    /// Smoothed `arrival_local − server_time` (seconds).
    offset: f64,
    /// The last render time handed out, so render time never goes backward
    /// except when the clock snaps.
    last_render_time: f64,
    in_underrun: bool,
    /// The newest tick whose events were handed out.
    events_through: Option<u32>,
    /// The delay in use now; `params.interp_delay` unless adaptive.
    delay: f64,
    /// How late (seconds, against the smoothed clock) recent snapshots
    /// have been at worst, fading.
    lateness: f64,
    /// How many snapshots in a row have recently gone missing at worst,
    /// fading.
    missing: f64,
    /// Local time of the last [`SnapshotBuffer::sample`].
    last_sample: Option<f64>,
    /// Times the render time ran past the newest snapshot.
    pub underruns: u64,
    /// Times the clock offset snapped.
    pub snaps: u64,
}

fn server_time(tick: u32) -> f64 {
    tick as f64 / TICK_HZ as f64
}

impl SnapshotBuffer {
    pub fn new(params: ClockParams) -> Self {
        Self {
            snapshots: VecDeque::new(),
            epoch: None,
            offset: 0.0,
            last_render_time: f64::NEG_INFINITY,
            in_underrun: false,
            events_through: None,
            delay: params.interp_delay,
            lateness: 0.0,
            missing: 0.0,
            last_sample: None,
            underruns: 0,
            snaps: 0,
            params,
        }
    }

    /// How far behind the server the view is being rendered now (seconds).
    pub fn delay(&self) -> f64 {
        self.delay
    }

    /// The delay the link currently calls for: the base, plus how late
    /// snapshots have been running, plus a tick for each one that has been
    /// going missing in a row.
    fn wanted_delay(&self) -> f64 {
        let p = &self.params;
        if !p.adaptive {
            return p.interp_delay;
        }
        (p.interp_delay + self.lateness + self.missing / TICK_HZ as f64)
            .clamp(p.interp_delay, p.max_interp_delay.max(p.interp_delay))
    }

    #[cfg(test)]
    pub fn params(&self) -> &ClockParams {
        &self.params
    }

    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    pub fn latest(&self) -> Option<&Snapshot> {
        self.snapshots.back()
    }

    fn local(&self, t: Instant) -> f64 {
        self.epoch
            .map_or(0.0, |e| t.saturating_duration_since(e).as_secs_f64())
    }

    /// Adds a snapshot that arrived at `arrival`. Duplicates and snapshots
    /// older than the buffer are dropped.
    pub fn push(&mut self, snapshot: Snapshot, arrival: Instant) {
        if self.epoch.is_none() {
            self.epoch = Some(arrival);
        }
        let sample = self.local(arrival) - server_time(snapshot.tick);
        if self.snapshots.is_empty() || (sample - self.offset).abs() > self.params.snap_threshold {
            self.offset = sample;
            self.last_render_time = f64::NEG_INFINITY;
            self.snaps += 1;
            self.lateness = 0.0;
            self.missing = 0.0;
        } else {
            let decay = self.params.trouble_decay;
            self.lateness = (self.lateness * decay).max(sample - self.offset);
            let newest = self.snapshots.back().map_or(snapshot.tick, |s| s.tick);
            let skipped = snapshot.tick.saturating_sub(newest).saturating_sub(1);
            self.missing = (self.missing * decay).max(f64::from(skipped));
            self.offset += self.params.alpha * (sample - self.offset);
        }

        let pos = self.snapshots.partition_point(|s| s.tick < snapshot.tick);
        if self
            .snapshots
            .get(pos)
            .is_some_and(|s| s.tick == snapshot.tick)
        {
            return;
        }
        if pos == 0 && self.snapshots.len() >= self.params.capacity {
            return;
        }
        self.snapshots.insert(pos, snapshot);
        while self.snapshots.len() > self.params.capacity {
            self.snapshots.pop_front();
        }
    }

    /// The server time to render at local time `now`.
    pub fn render_time(&self, now: Instant) -> f64 {
        (self.local(now) - self.offset) - self.delay
    }

    /// How far the rendered time trails the newest snapshot.
    pub fn lag(&self, now: Instant) -> Duration {
        let latest = self.latest().map_or(0.0, |s| server_time(s.tick));
        Duration::from_secs_f64((latest - self.render_time(now)).max(0.0))
    }

    /// The interpolated world at local time `now`, with the events that
    /// render time has passed since the last call.
    pub fn sample(&mut self, now: Instant) -> View {
        // Ease the delay toward what the link calls for.
        let local = self.local(now);
        let dt = self.last_sample.map_or(0.0, |last| (local - last).max(0.0));
        self.last_sample = Some(local);
        let wanted = self.wanted_delay();
        self.delay = if self.delay < wanted {
            (self.delay + self.params.grow_rate * dt).min(wanted)
        } else {
            (self.delay - self.params.shrink_rate * dt).max(wanted)
        };

        let (Some(oldest), Some(newest)) = (self.snapshots.front(), self.snapshots.back()) else {
            return View::default();
        };
        let t = self.render_time(now).max(self.last_render_time);
        self.last_render_time = t;
        let (oldest_t, newest_t) = (server_time(oldest.tick), server_time(newest.tick));

        let mut view = if t >= newest_t {
            // Underrun: hold the newest state, don't extrapolate.
            if t > newest_t && !self.in_underrun {
                self.underruns += 1;
            }
            self.in_underrun = t > newest_t;
            view_of(newest, newest_t)
        } else if t <= oldest_t {
            self.in_underrun = false;
            view_of(oldest, oldest_t)
        } else {
            self.in_underrun = false;
            // First snapshot newer than t; the one before it is at or before t.
            let i = self.snapshots.partition_point(|s| server_time(s.tick) <= t);
            let (a, b) = (&self.snapshots[i - 1], &self.snapshots[i]);
            let (ta, tb) = (server_time(a.tick), server_time(b.tick));
            interpolate(a, b, ((t - ta) / (tb - ta)) as f32, t)
        };

        // Events of every snapshot at or before render time, once each.
        let through = self.events_through;
        let mut newest_passed = through;
        for s in &self.snapshots {
            if server_time(s.tick) > t {
                break;
            }
            if through.is_none_or(|e| s.tick > e) {
                // A snapshot repeats earlier ticks' events (in case their
                // own snapshots were lost); take only the ones not yet
                // handed out.
                view.events.extend(
                    s.events
                        .iter()
                        .filter(|e| newest_passed.is_none_or(|p| e.tick > p))
                        .map(|e| e.event),
                );
                newest_passed = Some(s.tick);
            }
        }
        self.events_through = newest_passed;
        view
    }
}

/// The world between snapshots `a` and `b`, a fraction `f` of the way.
/// Units and projectiles that are gone in `b` stay where `a` had them.
fn interpolate(a: &Snapshot, b: &Snapshot, f: f32, server_time: f64) -> View {
    let mut view = view_of(a, server_time);
    for u in &mut view.units {
        if let Some(ub) = b.units.iter().find(|ub| ub.id == u.id) {
            u.pos = u.pos.lerp(ub.pos, f);
            u.facing = lerp_angle(u.facing, ub.facing, f);
        }
    }
    for p in &mut view.projectiles {
        // A projectile gone in `b` landed on its aim point.
        let next = b
            .projectiles
            .iter()
            .find(|pb| pb.id == p.id)
            .map_or(p.aim, |pb| pb.pos);
        p.pos = p.pos.lerp(next, f);
    }
    view
}

/// The un-interpolated view of one snapshot, without events.
pub fn view_of(s: &Snapshot, server_time: f64) -> View {
    View {
        units: s
            .units
            .iter()
            .map(|u| ViewUnit {
                id: u.id,
                owner: u.owner,
                pos: u.pos,
                facing: u.facing,
                hp: u.hp,
                order: u.order,
            })
            .collect(),
        projectiles: s
            .projectiles
            .iter()
            .map(|p| ViewProjectile {
                id: p.id,
                owner: p.owner,
                pos: p.pos,
                aim: p.aim,
            })
            .collect(),
        outcome: s.outcome,
        events: Vec::new(),
        server_time,
    }
}

/// Interpolates between headings along the shorter arc.
pub fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    wrap_angle(a + wrap_angle(b - a) * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hills_proto::{TimedEvent, UnitSnapshot};
    use std::f32::consts::PI;

    fn snap(tick: u32, x: f32, facing: f32) -> Snapshot {
        Snapshot {
            tick,
            units: vec![UnitSnapshot {
                id: UnitId::new(0, 0),
                owner: PlayerId(0),
                pos: Vec2::new(x, 0.0),
                facing,
                hp: 100.0,
                order: hills_sim::OrderKind::Idle,
            }],
            ..Snapshot::empty(tick)
        }
    }

    fn ms(n: f64) -> Duration {
        Duration::from_secs_f64(n / 1000.0)
    }

    #[test]
    fn steady_stream_interpolates_linearly() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        // Unit moves 1 m per tick; snapshots arrive exactly every 50 ms.
        for tick in 0..10 {
            buf.push(snap(tick, tick as f32, 0.0), t0 + ms(50.0 * tick as f64));
        }
        // At local 475 ms, render time is 475 - 100 = 375 ms server, tick 7.5.
        let v = buf.sample(t0 + ms(475.0));
        assert!((v.server_time - 0.375).abs() < 1e-9);
        assert!(
            (v.units[0].pos.x - 7.5).abs() < 1e-4,
            "{}",
            v.units[0].pos.x
        );
        assert_eq!(buf.underruns, 0);
        assert_eq!(buf.snaps, 1);
        assert!((buf.lag(t0 + ms(475.0)).as_secs_f64() - 0.075).abs() < 1e-6);
    }

    #[test]
    fn jittered_arrivals_render_monotonically() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        // Deterministic ±15 ms jitter.
        let jitter = |i: u32| ((i * 7919) % 31) as f64 - 15.0;
        let mut next_tick = 0;
        let mut last = f64::NEG_INFINITY;
        for frame in 0..600 {
            let now = 20.0 + frame as f64 * 4.0;
            while 50.0 * next_tick as f64 + 20.0 + jitter(next_tick) <= now {
                buf.push(snap(next_tick, next_tick as f32, 0.0), t0 + ms(now));
                next_tick += 1;
            }
            let v = buf.sample(t0 + ms(now));
            if !v.units.is_empty() {
                assert!(v.server_time >= last, "went back at frame {frame}");
                last = v.server_time;
            }
        }
        assert_eq!(buf.snaps, 1);
    }

    #[test]
    fn underrun_holds_the_last_state() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        for tick in 0..4 {
            buf.push(snap(tick, tick as f32, 0.0), t0 + ms(50.0 * tick as f64));
        }
        // Stream stops. Far past the last snapshot we still show tick 3.
        let v = buf.sample(t0 + ms(1000.0));
        assert_eq!(v.units[0].pos.x, 3.0);
        assert_eq!(buf.underruns, 1);
        buf.sample(t0 + ms(1100.0));
        assert_eq!(buf.underruns, 1, "one underrun episode");
        // Overrun: before the oldest snapshot, use the oldest.
        let mut fresh = SnapshotBuffer::new(ClockParams::default());
        fresh.push(snap(10, 10.0, 0.0), t0);
        fresh.push(snap(11, 11.0, 0.0), t0 + ms(50.0));
        assert_eq!(fresh.sample(t0).units[0].pos.x, 10.0);
    }

    #[test]
    fn big_clock_jump_snaps_the_offset() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        for tick in 0..5 {
            buf.push(snap(tick, tick as f32, 0.0), t0 + ms(50.0 * tick as f64));
        }
        let before = buf.render_time(t0 + ms(250.0));
        // The server restarts its tick counter far ahead (e.g. a long stall
        // on our side, then a burst): the offset must snap, not drift.
        buf.push(snap(400, 400.0, 0.0), t0 + ms(250.0));
        assert_eq!(buf.snaps, 2);
        let after = buf.render_time(t0 + ms(250.0));
        assert!((after - (20.0 - 0.1)).abs() < 1e-6, "{before} -> {after}");
    }

    #[test]
    fn small_offset_errors_are_smoothed() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        buf.push(snap(0, 0.0, 0.0), t0);
        // Arrives 20 ms late: offset moves 10% of the way.
        buf.push(snap(1, 1.0, 0.0), t0 + ms(70.0));
        assert_eq!(buf.snaps, 1);
        let t = buf.render_time(t0 + ms(70.0));
        assert!((t - (0.070 - 0.002 - 0.1)).abs() < 1e-9, "{t}");
    }

    #[test]
    fn facing_interpolates_across_the_wrap() {
        let a = PI - 0.1;
        let b = -PI + 0.1;
        let mid = lerp_angle(a, b, 0.5);
        assert!((mid.abs() - PI).abs() < 1e-5, "{mid}");
        let q = lerp_angle(a, b, 0.25);
        assert!((q - (PI - 0.05)).abs() < 1e-5, "{q}");
        assert!((lerp_angle(0.2, 0.6, 0.5) - 0.4).abs() < 1e-6);

        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        buf.push(snap(0, 0.0, a), t0);
        buf.push(snap(1, 0.0, b), t0 + ms(50.0));
        buf.push(snap(2, 0.0, b), t0 + ms(100.0));
        let v = buf.sample(t0 + ms(125.0));
        assert!((v.units[0].facing.abs() - PI).abs() < 1e-4);
    }

    fn died(tick: u32) -> Event {
        Event::Died {
            unit: UnitId::new(tick, 0),
        }
    }

    /// Plays `ticks` snapshots through a link (`delay_ms` ± `jitter_ms`,
    /// `loss` of them dropped) while sampling at 60 Hz, starting at local
    /// time `from_ms` and tick `first`. Returns the underruns it caused.
    fn play_link(
        buf: &mut SnapshotBuffer,
        t0: Instant,
        first: u32,
        ticks: u32,
        (delay_ms, jitter_ms, loss): (f64, f64, f64),
    ) -> u64 {
        let mut state = 0x2545_F491_4F6C_DD1D_u64 ^ u64::from(first);
        let mut rand = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        // Arrival time of each snapshot that makes it, in order of arrival.
        let mut arrivals: Vec<(f64, u32)> = (first..first + ticks)
            .filter_map(|tick| {
                let (lost, jitter) = (rand() < loss, (2.0 * rand() - 1.0) * jitter_ms);
                (!lost).then_some((50.0 * tick as f64 + delay_ms + jitter, tick))
            })
            .collect();
        arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let before = buf.underruns;
        let mut next = 0;
        let (start, end) = (50.0 * first as f64, 50.0 * (first + ticks) as f64);
        let mut frame = start;
        while frame < end {
            while next < arrivals.len() && arrivals[next].0 <= frame {
                let (at, tick) = arrivals[next];
                buf.push(snap(tick, tick as f32, 0.0), t0 + ms(at));
                next += 1;
            }
            buf.sample(t0 + ms(frame));
            frame += 1000.0 / 60.0;
        }
        buf.underruns - before
    }

    #[test]
    fn the_adaptive_delay_grows_on_a_bad_link_and_shrinks_back() {
        let t0 = Instant::now();
        let bad = (100.0, 30.0, 0.05);
        let base = ClockParams::default().interp_delay;

        // A minute of bad link with the fixed delay: it stutters.
        let mut fixed = SnapshotBuffer::new(ClockParams::default());
        let fixed_underruns = play_link(&mut fixed, t0, 0, 1200, bad);
        assert_eq!(fixed.delay(), base);

        // The same minute, adaptive.
        let mut buf = SnapshotBuffer::new(ClockParams::networked());
        let underruns = play_link(&mut buf, t0, 0, 1200, bad);
        let (grown, max) = (buf.delay(), buf.params().max_interp_delay);
        assert!(grown > base + 0.04 && grown <= max, "{grown}");
        assert!(
            underruns * 5 <= fixed_underruns,
            "{underruns} underruns adaptive, {fixed_underruns} fixed"
        );
        assert_eq!(buf.snaps, 1, "the clock never jumped");

        // The link clears up: within a minute the delay is back down.
        let clean = play_link(&mut buf, t0, 1200, 1200, (100.0, 0.0, 0.0));
        assert_eq!(clean, 0);
        assert!(buf.delay() < base + 0.005, "{}", buf.delay());
        println!(
            "bad link: {fixed_underruns} underruns fixed, {underruns} adaptive; the adaptive \
             delay ended the bad minute at {:.0} ms",
            grown * 1000.0
        );
    }

    #[test]
    fn the_delay_stays_fixed_offline() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        play_link(&mut buf, t0, 0, 400, (100.0, 30.0, 0.05));
        assert_eq!(buf.delay(), ClockParams::default().interp_delay);
    }

    fn timed(tick: u32) -> TimedEvent {
        TimedEvent {
            tick,
            event: died(tick),
        }
    }

    #[test]
    fn repeated_events_are_handed_out_once_and_cover_lost_snapshots() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        // Every snapshot carries its own event and the three before it.
        // Ticks 3 and 4 never arrive.
        for tick in (0..8u32).filter(|t| ![3, 4].contains(t)) {
            let mut s = snap(tick, 0.0, 0.0);
            s.events.extend((tick.saturating_sub(3)..=tick).map(timed));
            buf.push(s, t0 + ms(50.0 * tick as f64));
        }
        let v = buf.sample(t0 + ms(2000.0));
        assert_eq!(v.events, (0..8).map(died).collect::<Vec<_>>());
        assert!(buf.sample(t0 + ms(2100.0)).events.is_empty());
    }

    #[test]
    fn events_are_handed_out_once_when_render_time_passes_them() {
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        for tick in 0..10 {
            let mut s = snap(tick, 0.0, 0.0);
            s.events.push(timed(tick));
            buf.push(s, t0 + ms(50.0 * tick as f64));
        }
        // Render tick 7.5: events of ticks 0..=7, in order.
        let v = buf.sample(t0 + ms(475.0));
        assert_eq!(v.events, (0..=7).map(died).collect::<Vec<_>>());
        // Same render time again: nothing new.
        assert!(buf.sample(t0 + ms(475.0)).events.is_empty());
        // Past tick 9 (underrun): the rest.
        let v = buf.sample(t0 + ms(2000.0));
        assert_eq!(v.events, vec![died(8), died(9)]);

        // A clock snap moves render time backward; nothing repeats.
        let mut s = snap(10, 0.0, 0.0);
        s.events.push(timed(10));
        buf.push(s, t0 + ms(5000.0));
        assert_eq!(buf.snaps, 2);
        let v = buf.sample(t0 + ms(5000.0));
        assert!(v.events.is_empty(), "{:?}", v.events);
        assert_eq!(buf.sample(t0 + ms(5200.0)).events, vec![died(10)]);
    }

    #[test]
    fn projectiles_interpolate_and_land_on_their_aim() {
        use hills_proto::ProjectileSnapshot;
        let shot = |pos: Vec3| ProjectileSnapshot {
            id: ProjectileId(1),
            owner: PlayerId(0),
            pos,
            aim: Vec3::new(10.0, 0.0, 0.0),
        };
        let t0 = Instant::now();
        let mut buf = SnapshotBuffer::new(ClockParams::default());
        let mut a = snap(0, 0.0, 0.0);
        a.projectiles.push(shot(Vec3::new(6.0, 0.0, 0.0)));
        let mut b = snap(1, 0.0, 0.0);
        b.projectiles.push(shot(Vec3::new(8.0, 0.0, 0.0)));
        let c = snap(2, 0.0, 0.0); // landed
        buf.push(a, t0);
        buf.push(b, t0 + ms(50.0));
        buf.push(c, t0 + ms(100.0));
        let v = buf.sample(t0 + ms(125.0)); // tick 0.5
        assert!((v.projectiles[0].pos.x - 7.0).abs() < 1e-4);
        let v = buf.sample(t0 + ms(175.0)); // tick 1.5: halfway to the aim
        assert!((v.projectiles[0].pos.x - 9.0).abs() < 1e-4);
        let v = buf.sample(t0 + ms(300.0));
        assert!(v.projectiles.is_empty());
    }
}
