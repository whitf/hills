//! Raw input state.
//!
//! **Everything here is in physical pixels.** winit already reports cursor
//! positions and window sizes in physical pixels; this is the one place they
//! enter the game, and everything downstream (picking, drag boxes, edge pan)
//! uses them unconverted. Only the egui drag-box drawing converts to points.

use std::collections::HashSet;

use glam::Vec2;
use winit::keyboard::KeyCode;

#[derive(Default)]
pub struct InputState {
    /// Cursor position in physical pixels, if it's over the window.
    pub cursor: Option<Vec2>,
    pub keys: HashSet<KeyCode>,
    pub shift: bool,
    /// Where the current left-button drag started.
    pub drag_start: Option<Vec2>,
    /// Scroll notches since the last frame; positive zooms in.
    pub scroll: f32,
    pub focused: bool,
}

/// A left-button press and release closer than this is a click, not a drag.
pub const DRAG_THRESHOLD_PX: f32 = 5.0;

impl InputState {
    pub fn cursor_moved(&mut self, x: f64, y: f64) {
        self.cursor = Some(Vec2::new(x as f32, y as f32));
    }

    /// Pan direction from the arrow keys and screen edges (letter keys are
    /// orders: `A`, `S`, `H`): `x` right, `y` up,
    /// each component in -1..=1.
    pub fn pan(&self, viewport: Vec2, edge_px: f32) -> Vec2 {
        let held = |codes: &[KeyCode]| codes.iter().any(|c| self.keys.contains(c));
        let mut dir = Vec2::ZERO;
        if held(&[KeyCode::ArrowLeft]) {
            dir.x -= 1.0;
        }
        if held(&[KeyCode::ArrowRight]) {
            dir.x += 1.0;
        }
        if held(&[KeyCode::ArrowUp]) {
            dir.y += 1.0;
        }
        if held(&[KeyCode::ArrowDown]) {
            dir.y -= 1.0;
        }
        if let (Some(c), true, None) = (self.cursor, self.focused, self.drag_start) {
            dir += edge_pan(c, viewport, edge_px);
        }
        dir.clamp(Vec2::NEG_ONE, Vec2::ONE)
    }
}

/// What the next left click does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClickMode {
    /// Select.
    #[default]
    Select,
    /// `A` was pressed: the next left click attack-moves.
    AttackMove,
}

impl ClickMode {
    /// `A`: arm attack-move, if there's something to order.
    pub fn arm(&mut self, has_selection: bool) {
        if has_selection {
            *self = ClickMode::AttackMove;
        }
    }

    /// `Esc`, a right click or losing the selection. Returns whether
    /// something was cancelled.
    pub fn cancel(&mut self) -> bool {
        std::mem::take(self) != ClickMode::Select
    }

    /// A left press. Returns the mode it acts in; attack-move is used up.
    pub fn left_press(&mut self) -> ClickMode {
        std::mem::take(self)
    }
}

/// Pan direction for a cursor near the window edge.
pub fn edge_pan(cursor: Vec2, viewport: Vec2, edge_px: f32) -> Vec2 {
    let mut dir = Vec2::ZERO;
    if cursor.x <= edge_px {
        dir.x -= 1.0;
    }
    if cursor.x >= viewport.x - 1.0 - edge_px {
        dir.x += 1.0;
    }
    if cursor.y <= edge_px {
        dir.y += 1.0;
    }
    if cursor.y >= viewport.y - 1.0 - edge_px {
        dir.y -= 1.0;
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_pan_directions() {
        let vp = Vec2::new(1000.0, 500.0);
        assert_eq!(edge_pan(Vec2::new(500.0, 250.0), vp, 6.0), Vec2::ZERO);
        assert_eq!(
            edge_pan(Vec2::new(0.0, 250.0), vp, 6.0),
            Vec2::new(-1.0, 0.0)
        );
        assert_eq!(
            edge_pan(Vec2::new(999.0, 0.0), vp, 6.0),
            Vec2::new(1.0, 1.0)
        );
        assert_eq!(
            edge_pan(Vec2::new(500.0, 499.0), vp, 6.0),
            Vec2::new(0.0, -1.0)
        );
    }

    #[test]
    fn keys_pan() {
        let mut input = InputState::default();
        input.keys.insert(KeyCode::ArrowUp);
        input.keys.insert(KeyCode::ArrowRight);
        assert_eq!(input.pan(Vec2::new(100.0, 100.0), 6.0), Vec2::new(1.0, 1.0));
    }

    #[test]
    fn attack_move_arms_fires_once_and_cancels() {
        let mut m = ClickMode::default();
        m.arm(false);
        assert_eq!(m, ClickMode::Select, "nothing selected, nothing to arm");
        m.arm(true);
        assert_eq!(m.left_press(), ClickMode::AttackMove);
        assert_eq!(m.left_press(), ClickMode::Select, "used up");
        m.arm(true);
        assert!(m.cancel());
        assert!(!m.cancel());
        assert_eq!(m.left_press(), ClickMode::Select);
    }

    #[test]
    fn letter_keys_do_not_pan() {
        let mut input = InputState::default();
        input.keys.insert(KeyCode::KeyA);
        input.keys.insert(KeyCode::KeyS);
        assert_eq!(input.pan(Vec2::new(800.0, 600.0), 6.0), Vec2::ZERO);
        input.keys.insert(KeyCode::ArrowLeft);
        assert_eq!(input.pan(Vec2::new(800.0, 600.0), 6.0), Vec2::NEG_X);
    }
}
