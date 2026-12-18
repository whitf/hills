//! Which of your units are selected.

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
}
