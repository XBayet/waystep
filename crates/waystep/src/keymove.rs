// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving and resizing a window with the keyboard, as Window Maker does
//! from its window menu or its `MoveResizeKey` shortcut.
//!
//! While the mode is active, every key goes to it (the application does
//! not receive them), as for an open menu or the Alt-Tab switcher:
//!
//! - arrows: move the window by 10 points (1 point with Shift);
//! - Ctrl + arrows: resize it from its right and bottom edges, by the same
//!   steps;
//! - Return: keep the new geometry; Escape: put the window back where it
//!   was, at its old size. A mouse click also ends the mode (kept).
//!
//! A help balloon shows the position and size as they change.
//!
//! The mode lives in `Waystep::key_move` (an `Option`: `None` = inactive).
//! `input.rs` checks it before the shortcuts and hands the keys over to
//! [`Waystep::key_move_key`].

use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{IsAlive, Logical, Point, Rectangle, Size},
};

use crate::{shell::window_data, Waystep};

/// Normal step, in points.
const STEP: i32 = 10;
/// Smallest content size reachable with the keyboard.
const MIN_SIZE: i32 = 32;

/// State of the keyboard move/resize mode.
pub struct KeyMove {
    pub window: Window,
    /// Content geometry when the mode started (restored by Escape).
    origin: Rectangle<i32, Logical>,
    /// Requested content size (the client applies it asynchronously, so
    /// the window's current size may lag behind).
    size: Size<i32, Logical>,
}

/// Displacement (`dx`, `dy`) for an arrow key, or `None` for another key.
pub fn arrow(keysym: u32, step: i32) -> Option<(i32, i32)> {
    use smithay::input::keyboard::keysyms as k;
    match keysym {
        k::KEY_Left | k::KEY_KP_Left => Some((-step, 0)),
        k::KEY_Right | k::KEY_KP_Right => Some((step, 0)),
        k::KEY_Up | k::KEY_KP_Up => Some((0, -step)),
        k::KEY_Down | k::KEY_KP_Down => Some((0, step)),
        _ => None,
    }
}

/// New content size after a resize step, never below [`MIN_SIZE`].
pub fn grown(size: Size<i32, Logical>, (dx, dy): (i32, i32)) -> Size<i32, Logical> {
    ((size.w + dx).max(MIN_SIZE), (size.h + dy).max(MIN_SIZE)).into()
}

impl Waystep {
    /// Starts the mode on a window. A maximized, snapped or partially
    /// maximized window first keeps its current geometry as a free one.
    pub fn start_key_move(&mut self, window: &Window) {
        if window_data(window).borrow().fullscreen.is_some() || self.is_locked() {
            return;
        }
        let Some(loc) = self.space.element_location(window) else {
            return;
        };
        self.drop_imposed(window);
        let size = window.geometry().size;
        self.key_move = Some(KeyMove {
            window: window.clone(),
            origin: Rectangle::new(loc, size),
            size,
        });
        self.show_key_move_balloon();
    }

    /// A key while the mode is active.
    pub fn key_move_key(&mut self, keysym: u32, ctrl: bool, shift: bool) {
        use smithay::input::keyboard::keysyms as k;
        let Some(km) = self.key_move.as_ref() else {
            return;
        };
        let window = km.window.clone();
        if !window.alive() {
            self.end_key_move(true);
            return;
        }
        match keysym {
            k::KEY_Return | k::KEY_KP_Enter => self.end_key_move(true),
            k::KEY_Escape => self.end_key_move(false),
            _ => {
                let step = if shift { 1 } else { STEP };
                let Some(delta) = arrow(keysym, step) else {
                    return;
                };
                if ctrl {
                    let size = grown(km.size, delta);
                    if let Some(km) = self.key_move.as_mut() {
                        km.size = size;
                    }
                    self.request_size(&window, size);
                } else if let Some(loc) = self.space.element_location(&window) {
                    let to: Point<i32, Logical> = (loc.x + delta.0, loc.y + delta.1).into();
                    self.relocate(&window, to);
                }
                self.show_key_move_balloon();
                crate::udev::wake(self);
            }
        }
    }

    /// Ends the mode: `keep` = keep the new geometry, otherwise put the
    /// window back as it was.
    pub fn end_key_move(&mut self, keep: bool) {
        let Some(km) = self.key_move.take() else {
            return;
        };
        self.hide_balloon();
        if !keep && km.window.alive() {
            if km.size != km.origin.size {
                self.request_size(&km.window, km.origin.size);
            }
            self.relocate(&km.window, km.origin.loc);
        }
        self.refresh_pointer_focus();
        crate::udev::wake(self);
    }

    /// Asks the client for a new content size (Wayland: configure with the
    /// size; X11: configure of the X window at its current place).
    fn request_size(&mut self, window: &Window, size: Size<i32, Logical>) {
        if let Some(x) = window.x11_surface() {
            if let Some(loc) = self.space.element_location(window) {
                let _ = x.configure(Rectangle::new(loc, size));
            }
        } else if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                s.size = Some(size);
                s.states.unset(xdg_toplevel::State::Maximized);
            });
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        }
    }

    /// Balloon "x, y — w × h" under the window's title bar.
    fn show_key_move_balloon(&mut self) {
        let Some(km) = self.key_move.as_ref() else {
            return;
        };
        let Some(loc) = self.space.element_location(&km.window) else {
            return;
        };
        let size = km.size;
        let text = format!("{}, {} — {} × {}", loc.x, loc.y, size.w, size.h);
        let th = self.decoration_heights(&km.window).0;
        let anchor = Rectangle::new((loc.x, loc.y - th).into(), (size.w, th).into());
        let at = (loc.x as f64 + size.w as f64 / 2.0, loc.y as f64).into();
        self.show_balloon(text, anchor, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::input::keyboard::keysyms as k;

    #[test]
    fn arrows_and_steps() {
        assert_eq!(arrow(k::KEY_Left, 10), Some((-10, 0)));
        assert_eq!(arrow(k::KEY_Down, 1), Some((0, 1)));
        assert_eq!(arrow(k::KEY_a, 10), None);
    }

    /// Resizing never goes below the minimum size.
    #[test]
    fn resize_has_a_floor() {
        let s: Size<i32, Logical> = (40, 300).into();
        assert_eq!(grown(s, (-10, 10)), (32, 310).into());
        assert_eq!(grown(s, (10, 0)), (50, 300).into());
    }
}
