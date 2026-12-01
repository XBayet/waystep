// SPDX-License-Identifier: GPL-3.0-or-later
//! Window switcher (Alt-Tab), Window Maker's "switch panel": as long as the
//! shortcut's modifier stays pressed, Tab moves to the next window in a
//! panel of icons; on release, the chosen window takes the focus (restored
//! if it was miniaturized). Escape cancels.
//!
//! # Role in the whole
//!
//! `input.rs` recognises the shortcut and calls [`Waystep::switch_window`],
//! then [`Waystep::switcher_commit`] or [`Waystep::switcher_cancel`] when the
//! modifiers are released or Escape is pressed. Meanwhile, `render.rs` draws
//! the panel from [`Waystep::switcher_layout`] and
//! [`Waystep::switcher_title`]. The state lives in `state.switcher`, an
//! `Option<Switcher>`: `None` when the switcher is closed.
//!
//! The window list is frozen when the switcher opens: a window closed during
//! the choice stays in the list, hence the `alive()` test at commit time.
//!
//! Rust notions: `Option::take()` (takes the value and leaves `None` in its
//! place, which closes the switcher and retrieves its contents in one go),
//! `a..b` ranges (`std::ops::Range`), the `?` operator on `Option`s, and a
//! test module for the two pure computation functions.

use smithay::{
    desktop::Window,
    output::Output,
    utils::{IsAlive, Logical, Rectangle, SERIAL_COUNTER},
};
use waystep_config::Modifiers;

use crate::{
    shell::{title_and_app_id, window_data, Cached},
    Waystep,
};

/// State of the open switcher.
///
/// `index` is the position of the chosen window in `windows`. The panel's
/// cache is keyed by (`index`, scale); `render.rs` redraws it when either
/// changes.
pub struct Switcher {
    /// Windows in cycle order (most recent first).
    pub windows: Vec<Window>,
    pub index: usize,
    /// Shortcut modifiers: the choice is committed when they are released.
    pub mods: Modifiers,
    /// Output where the panel is shown.
    pub output: Option<Output>,
    pub cache: Option<Cached<(usize, f64)>>,
}

/// Next (or previous) position in a cycle of `len` items.
///
/// Going back adds `len` before subtracting: `usize` integers are unsigned,
/// `0 - 1` would overflow. An empty list gives 0.
pub fn step(index: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

/// Slice of `len` items to show when only `capacity` fit, containing
/// `selected`.
///
/// The selection is kept in the middle of the slice as far as possible,
/// without overflowing at the ends. `saturating_sub` stops at 0 instead of
/// going below zero.
pub fn visible_range(len: usize, capacity: usize, selected: usize) -> std::ops::Range<usize> {
    if len <= capacity {
        return 0..len;
    }
    let start = selected.saturating_sub(capacity / 2).min(len - capacity);
    start..start + capacity
}

impl Waystep {
    /// Windows of the cycle: those of the current workspace, from topmost to
    /// bottommost (most recently active first), then the miniaturized ones.
    ///
    /// Unmanaged windows (X11 menus…) are excluded; windows of the other
    /// workspaces are not in the space, hence not in the cycle. The two
    /// sources are chained into a single iterator (`chain`), then copied
    /// into a vector (`cloned().collect()`) so that the list no longer
    /// depends on `self`.
    pub fn cycle_windows(&self) -> Vec<Window> {
        self.space
            .elements()
            .rev()
            .filter(|w| !window_data(w).borrow().unmanaged)
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .filter(|w| w.alive() && !window_data(w).borrow().skip_window_list)
            // `skip-focus` (Window Maker's SkipFocus): the window stays in
            // the window list, it is only skipped while cycling.
            .filter(|w| !window_data(w).borrow().skip_focus)
            .cloned()
            .collect()
    }

    /// Alt-Tab: opens the switcher or moves to the next window.
    ///
    /// `mods` are the shortcut's modifiers. Also called by the `FocusNext`
    /// and `FocusPrevious` actions with empty modifiers: the choice is then
    /// immediate, without a panel.
    ///
    /// The panel opens on the output under the pointer (otherwise the first
    /// output), with the next window already selected: a brief Alt-Tab thus
    /// brings back the previous window.
    pub fn switch_window(&mut self, forward: bool, mods: Modifiers) {
        // Switcher already open: move one step forward or back.
        if let Some(s) = self.switcher.as_mut() {
            s.index = step(s.index, s.windows.len(), forward);
            s.cache = None;
            return;
        }
        // Otherwise, opening: the behaviour depends on the number of windows.
        let windows = self.cycle_windows();
        match windows.len() {
            0 => {}
            // A single window: nothing to choose.
            1 => self.activate_window(&windows[0]),
            n => {
                // With no modifier to release (shortcut on a single key), the
                // choice is immediate.
                if !(mods.alt || mods.ctrl || mods.logo || mods.shift) {
                    let i = step(0, n, forward);
                    self.activate_window(&windows[i]);
                    return;
                }
                let pointer = self
                    .seat
                    .get_pointer()
                    .map(|p| p.current_location())
                    .unwrap_or_default();
                let output = self
                    .space
                    .output_under(pointer)
                    .next()
                    .or_else(|| self.space.outputs().next())
                    .cloned();
                self.switcher = Some(Switcher {
                    index: step(0, n, forward),
                    windows,
                    mods,
                    output,
                    cache: None,
                });
            }
        }
    }

    /// Modifiers released: the chosen window takes the focus.
    pub fn switcher_commit(&mut self) {
        let Some(s) = self.switcher.take() else {
            return;
        };
        if let Some(w) = s.windows.get(s.index) {
            if w.alive() {
                let w = w.clone();
                self.activate_window(&w);
            }
        }
    }

    /// Escape: closes the switcher without changing window.
    pub fn switcher_cancel(&mut self) {
        self.switcher = None;
    }

    /// Gives focus to a window and raises it, restoring it if it is
    /// miniaturized.
    ///
    /// A window that is neither miniaturized nor in the space (closed, or
    /// moved to another workspace in the meantime) is ignored. The Wayland
    /// serial goes along with the keyboard focus change.
    pub fn activate_window(&mut self, window: &Window) {
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(i) = self.miniaturized.iter().position(|m| &m.window == window) {
            self.restore(i, serial);
        } else if self.space.element_location(window).is_some() {
            self.focus_window(Some(window), serial);
        }
    }

    /// Title shown under the panel.
    ///
    /// Title of the selected window, or its app_id if it has no title; empty
    /// string if the switcher is closed.
    pub fn switcher_title(&self) -> String {
        self.switcher
            .as_ref()
            .and_then(|s| s.windows.get(s.index))
            .map(|w| {
                let (title, app_id) = title_and_app_id(w);
                if title.is_empty() {
                    app_id
                } else {
                    title
                }
            })
            .unwrap_or_default()
    }

    /// (Logical) rectangle of the panel on its output, and the slice shown.
    ///
    /// The panel is centred on its output and takes at most 90 % of its
    /// width; beyond that, only a slice of the windows is shown. Each `?`
    /// returns `None` if a link is missing (switcher closed, output gone).
    pub fn switcher_layout(&self) -> Option<(Rectangle<i32, Logical>, std::ops::Range<usize>)> {
        let s = self.switcher.as_ref()?;
        let geo = self.space.output_geometry(s.output.as_ref()?)?;
        let capacity = waystep_render::switch_panel_capacity(&self.theme, geo.size.w as f64 * 0.9);
        let range = visible_range(s.windows.len(), capacity, s.index);
        let (w, h) = waystep_render::switch_panel_size(&self.theme, range.len());
        let (w, h) = (w.round() as i32, h.round() as i32);
        let loc = (
            geo.loc.x + (geo.size.w - w) / 2,
            geo.loc.y + (geo.size.h - h) / 2,
        );
        Some((Rectangle::new(loc.into(), (w, h).into()), range))
    }
}

// Tests of the pure cycle and visible-slice computations.
#[cfg(test)]
mod tests {
    use super::*;

    /// The cycle wraps in both directions and tolerates an empty list.
    #[test]
    fn cycle_steps_wrap() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(0, 0, true), 0);
    }

    /// The visible slice contains the selection, centres it when possible
    /// and stays within bounds at the ends.
    #[test]
    fn visible_slice_follows_selection() {
        assert_eq!(visible_range(3, 10, 2), 0..3);
        assert_eq!(visible_range(20, 5, 0), 0..5);
        assert_eq!(visible_range(20, 5, 10), 8..13);
        assert_eq!(visible_range(20, 5, 19), 15..20);
    }
}
