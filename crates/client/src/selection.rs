//! Which of your units are selected.

use std::time::{Duration, Instant};

use glam::Vec2;
use hills_sim::UnitId;

/// The selected unit ids, in selection order, without duplicates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    ids: Vec<UnitId>,
}

impl Selection {
    pub fn ids(&self) -> &[UnitId] {
        &self.ids
    }

    pub fn contains(&self, id: UnitId) -> bool {
        self.ids.contains(&id)
    }

    pub fn clear(&mut self) {
        self.ids.clear();
    }

    /// Click: select just `hit` (or nothing), or with `add`, toggle `hit`
    /// in the current selection.
    pub fn click(&mut self, hit: Option<UnitId>, add: bool) {
        match (hit, add) {
            (Some(id), true) => {
                if let Some(i) = self.ids.iter().position(|&s| s == id) {
                    self.ids.remove(i);
                } else {
                    self.ids.push(id);
                }
            }
            (Some(id), false) => self.ids = vec![id],
            (None, true) => {}
            (None, false) => self.ids.clear(),
        }
    }

    /// Box select: replace the selection with `ids`, or with `add`, add them.
    pub fn set(&mut self, ids: impl IntoIterator<Item = UnitId>, add: bool) {
        if !add {
            self.ids.clear();
        }
        for id in ids {
            if !self.ids.contains(&id) {
                self.ids.push(id);
            }
        }
    }

    /// Drops ids that are no longer valid (e.g. not yours).
    pub fn retain(&mut self, keep: impl Fn(UnitId) -> bool) {
        self.ids.retain(|&id| keep(id));
    }
}

/// Two presses of a group's key this close together center the camera on
/// the group.
pub const DOUBLE_TAP: Duration = Duration::from_millis(350);

/// How many control groups there are (keys `1` to `9`).
pub const GROUPS: usize = 9;

/// The control groups: `Ctrl+1..9` stores the selection, `1..9` selects it
/// again. They live in the client only; the server never hears of them.
#[derive(Clone, Debug, Default)]
pub struct ControlGroups {
    groups: [Vec<UnitId>; GROUPS],
    /// The last group key pressed and when, to tell a double tap.
    last_tap: Option<(usize, Instant)>,
}

impl ControlGroups {
    /// Makes `ids` group `n` (0 is the `1` key), replacing what it held.
    pub fn set(&mut self, n: usize, ids: &[UnitId]) {
        if let Some(group) = self.groups.get_mut(n) {
            *group = ids.to_vec();
        }
    }

    pub fn get(&self, n: usize) -> &[UnitId] {
        self.groups.get(n).map_or(&[], Vec::as_slice)
    }

    /// Drops units that are gone from every group.
    pub fn retain(&mut self, keep: impl Fn(UnitId) -> bool) {
        for group in &mut self.groups {
            group.retain(|&id| keep(id));
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Notes a press of group `n`'s key. True if it is the second within
    /// [`DOUBLE_TAP`]; a third press then starts over.
    pub fn tap(&mut self, n: usize, now: Instant) -> bool {
        let double = self
            .last_tap
            .is_some_and(|(m, at)| m == n && now.saturating_duration_since(at) <= DOUBLE_TAP);
        self.last_tap = (!double).then_some((n, now));
        double
    }
}

/// An axis-aligned screen rectangle from two corners (physical pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenRect {
    pub min: Vec2,
    pub max: Vec2,
}

impl ScreenRect {
    pub fn from_corners(a: Vec2, b: Vec2) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    pub fn contains(&self, p: Vec2) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(i: u32) -> UnitId {
        UnitId::new(i, 0)
    }

    #[test]
    fn click_and_shift_click() {
        let mut s = Selection::default();
        s.click(Some(id(1)), false);
        s.click(Some(id(2)), true);
        assert_eq!(s.ids(), [id(1), id(2)]);
        s.click(Some(id(1)), true);
        assert_eq!(s.ids(), [id(2)]);
        s.click(None, true);
        assert_eq!(s.ids(), [id(2)]);
        s.click(Some(id(3)), false);
        assert_eq!(s.ids(), [id(3)]);
        s.click(None, false);
        assert!(s.ids().is_empty());
    }

    #[test]
    fn box_select_replaces_or_adds() {
        let mut s = Selection::default();
        s.set([id(1), id(2)], false);
        s.set([id(2), id(3)], true);
        assert_eq!(s.ids(), [id(1), id(2), id(3)]);
        s.set([id(4)], false);
        assert_eq!(s.ids(), [id(4)]);
        s.retain(|i| i != id(4));
        assert!(s.ids().is_empty());
    }

    #[test]
    fn rect_from_any_corners() {
        let r = ScreenRect::from_corners(Vec2::new(10.0, 50.0), Vec2::new(30.0, 20.0));
        assert_eq!(r.min, Vec2::new(10.0, 20.0));
        assert!(r.contains(Vec2::new(10.0, 50.0)));
        assert!(!r.contains(Vec2::new(31.0, 30.0)));
    }

    #[test]
    fn groups_store_recall_and_lose_the_dead() {
        let mut g = ControlGroups::default();
        assert!(g.get(0).is_empty());
        g.set(0, &[id(1), id(2), id(3)]);
        g.set(8, &[id(3), id(4)]);
        // Out of range: ignored, and reads as empty.
        g.set(9, &[id(5)]);
        assert!(g.get(9).is_empty());
        assert_eq!(g.get(0), [id(1), id(2), id(3)]);
        // A unit may be in several groups; setting replaces.
        g.set(0, &[id(2), id(3)]);
        assert_eq!(g.get(0), [id(2), id(3)]);
        g.retain(|i| i != id(3));
        assert_eq!((g.get(0), g.get(8)), (&[id(2)][..], &[id(4)][..]));
        g.clear();
        assert!(g.get(0).is_empty() && g.get(8).is_empty());
    }

    #[test]
    fn a_double_tap_is_two_quick_presses_of_the_same_key() {
        let mut g = ControlGroups::default();
        let t = Instant::now();
        let ms = Duration::from_millis;
        assert!(!g.tap(0, t));
        assert!(g.tap(0, t + ms(200)));
        // The third press starts over.
        assert!(!g.tap(0, t + ms(300)));
        // Too slow.
        assert!(!g.tap(0, t + ms(900)));
        // Another key in between.
        assert!(!g.tap(1, t + ms(1000)));
        assert!(!g.tap(0, t + ms(1100)));
        assert!(g.tap(0, t + ms(1200)));
    }
}
