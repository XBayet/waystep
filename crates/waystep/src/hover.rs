// SPDX-License-Identifier: GPL-3.0-or-later
//! What depends on where the pointer is: focus on hover (and delayed
//! raising), hot corners, help balloons.
//!
//! # Role in the whole
//!
//! `input.rs` calls [`Waystep::pointer_moved`] on every pointer motion. This
//! module then decides, from what is under the pointer (a [`Target`]
//! computed by `shell.rs`), on three behaviours:
//! - focus on hover ("sloppy"): the hovered window gets keyboard focus at
//!   once, and is raised after a configurable delay;
//! - hot corners: a configured action fires if the pointer stays for a
//!   while in a corner of the screen;
//! - help balloons: after a short delay, a balloon describes the hovered
//!   tile, appicon or truncated title. `render.rs` draws it.
//!
//! # calloop timers
//!
//! All three behaviours are delayed. Each registers a timer in the calloop
//! event loop (`insert_source`) and keeps the returned token
//! (`RegistrationToken`), so that it can cancel it (`loop_handle.remove`) if
//! the pointer moves before the deadline. The timer's closure receives the
//! compositor's `state` at the deadline; it is `move`, meaning it carries
//! away a copy of the values it uses, because it will run long after the
//! function that created it has returned. It returns `TimeoutAction::Drop`
//! to fire only once. Removing an already-expired token has no effect:
//! calloop checks that the token still refers to the same source.

use std::time::Duration;

use smithay::{
    desktop::Window,
    reexports::calloop::{
        timer::{TimeoutAction, Timer},
        RegistrationToken,
    },
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};
use waystep_config::FocusMode;

use crate::{
    shell::{title_and_app_id, window_data, Cached, Part, Target},
    Waystep,
};

/// Delay before a balloon appears (ms).
const BALLOON_DELAY: u64 = 600;
/// Size (pt) of a hot corner's area.
///
/// A band of two logical units along each edge: the pointer is stopped at
/// the screen's edge, so it gets there without precise aiming.
const CORNER: f64 = 2.0;

/// Help balloon being shown.
///
/// Created by `show_balloon` when the delay expires, with an empty cache;
/// `render.rs` draws it and fills the cache (key: the scale).
pub struct Balloon {
    pub text: String,
    /// Top-left corner (logical).
    pub at: Point<i32, Logical>,
    pub width: i32,
    pub cache: Option<Cached<f64>>,
}

/// Hover state, stored in `state.hover`.
///
/// `#[derive(Default)]` generates an initial state where every field has its
/// default value (`None` for an `Option`). Private fields (without `pub`)
/// can only be modified from this module.
#[derive(Default)]
pub struct Hover {
    /// Scheduled raise (focus on hover).
    raise: Option<(Window, RegistrationToken)>,
    /// Corner where the pointer is, its timer, and whether it has already acted.
    corner: Option<(usize, Option<RegistrationToken>)>,
    /// What the balloon would describe, its timer.
    balloon_target: Option<(String, Rectangle<i32, Logical>, RegistrationToken)>,
    pub balloon: Option<Balloon>,
}

/// Corner (index in `HotCorners::NAMES`) where `pos` lies on an output of
/// geometry `out`.
///
/// Index order: 0 top left, 1 top right, 2 bottom left, 3 bottom right. The
/// `match` on the four booleans uses `_` for conditions that do not matter;
/// cases are tried in order.
pub fn corner_at(out: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> Option<usize> {
    let (x0, y0) = (out.loc.x as f64, out.loc.y as f64);
    let (x1, y1) = (x0 + out.size.w as f64, y0 + out.size.h as f64);
    let left = pos.x - x0 < CORNER;
    let right = x1 - pos.x <= CORNER;
    let top = pos.y - y0 < CORNER;
    let bottom = y1 - pos.y <= CORNER;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(0),
        (_, true, true, _) => Some(1),
        (true, _, _, true) => Some(2),
        (_, true, _, true) => Some(3),
        _ => None,
    }
}

impl Waystep {
    /// The pointer moved (outside a grab): focus on hover, corners, balloons.
    ///
    /// Locked session: everything is cancelled. During a grab (window move,
    /// drag), or when a menu or the Alt-Tab switcher is open, neither focus
    /// on hover nor balloon. A pointer grab is the state where the
    /// compositor captures all pointer events for an ongoing operation, until
    /// the button is released. Hot corners, on the other hand, are always
    /// tracked (and disabled during a grab).
    pub fn pointer_moved(&mut self, pos: Point<f64, Logical>) {
        if self.is_locked() {
            self.clear_hover();
            return;
        }
        let grabbed = self.seat.get_pointer().is_some_and(|p| p.is_grabbed());
        let target = self.target_at(pos);
        // The keyboard move/resize mode and the workspace-name prompt use
        // the balloon themselves: hovering must not replace it.
        if self.key_move.is_some() || self.prompt.is_some() {
            self.update_hot_corner(pos, grabbed);
            return;
        }
        if !grabbed && !self.menu_open() && self.switcher.is_none() {
            if self.config.focus_mode == FocusMode::Sloppy {
                if let Target::Window(w, _) = &target {
                    self.sloppy_focus(w);
                }
            }
            self.update_balloon(&target, pos);
        } else {
            self.hide_balloon();
        }
        self.update_hot_corner(pos, grabbed);
    }

    /// Cancels the balloon, the scheduled raise and the corner timer.
    /// `Option::take()` empties the field while returning its contents,
    /// which allows removing the token at the same time.
    fn clear_hover(&mut self) {
        self.hide_balloon();
        if let Some((_, token)) = self.hover.raise.take() {
            self.loop_handle.remove(token);
        }
        if let Some((_, Some(token))) = self.hover.corner.take() {
            self.loop_handle.remove(token);
        }
    }

    // --- Focus on hover ------------------------------------------------------

    /// Focus on hover: the window gets keyboard focus right away, without
    /// being raised (last argument `false` of `set_focus`). If `raise_delay`
    /// is not zero, a timer raises it later, provided it still has the focus
    /// at that time. Unmanaged windows (X11 menus…) and the already-active
    /// window are ignored. Only one raise is pending at a time.
    fn sloppy_focus(&mut self, window: &Window) {
        if window_data(window).borrow().unmanaged || self.focused_window().as_ref() == Some(window)
        {
            return;
        }
        self.set_focus(Some(window), SERIAL_COUNTER.next_serial(), false);
        if let Some((_, token)) = self.hover.raise.take() {
            self.loop_handle.remove(token);
        }
        let delay = self.config.raise_delay;
        if delay == 0 {
            return;
        }
        let w = window.clone();
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(delay as u64)),
            move |_, _, state| {
                state.hover.raise = None;
                // Still the active window: it is raised.
                if w.alive() && state.focused_window().as_ref() == Some(&w) {
                    state.space.raise_element(&w, true);
                    crate::udev::wake(state);
                }
                TimeoutAction::Drop
            },
        );
        if let Ok(token) = inserted {
            self.hover.raise = Some((window.clone(), token));
        }
    }

    // --- Hot corners ---------------------------------------------------------

    /// Hot corners: tracks the corner occupied by the pointer.
    ///
    /// Step 1: determine the corner (only if it has an action). Step 2: if it
    /// is the same as before, do nothing, the timer is already running or
    /// has already acted. Step 3: otherwise cancel the old timer and, if the
    /// pointer is in a corner, start a new one. At the deadline, the token is
    /// reset to `None` but the corner stays remembered: the action does not
    /// repeat until the pointer leaves the corner.
    fn update_hot_corner(&mut self, pos: Point<f64, Logical>, grabbed: bool) {
        let corners = &self.config.hot_corners;
        let corner = if grabbed || !corners.any() {
            None
        } else {
            self.space
                .output_under(pos)
                .next()
                .and_then(|o| self.space.output_geometry(o))
                .and_then(|g| corner_at(g, pos))
                .filter(|&c| corners.actions[c].is_some())
        };
        if self.hover.corner.as_ref().map(|(c, _)| *c) == corner {
            return;
        }
        if let Some((_, Some(token))) = self.hover.corner.take() {
            self.loop_handle.remove(token);
        }
        let Some(c) = corner else {
            return;
        };
        let delay = self.config.hot_corners.delay as u64;
        // If the timer could not be registered, the corner is remembered
        // without a token (`inserted.ok()` is `None`): the action will not fire.
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(delay)),
            move |_, _, state| {
                // Only once while the pointer stays in the corner.
                if let Some((current, token)) = state.hover.corner.as_mut() {
                    if *current == c {
                        *token = None;
                        if let Some(action) = state.config.hot_corners.actions[c].clone() {
                            state.run_action(action);
                            crate::udev::wake(state);
                        }
                    }
                }
                TimeoutAction::Drop
            },
        );
        self.hover.corner = Some((c, inserted.ok()));
    }

    // --- Balloons --------------------------------------------------------------

    /// Balloon text for what is under the pointer, and the area it describes
    /// (the balloon goes below it).
    ///
    /// Depending on the target: workspace number and name for the Clip,
    /// drawer name, a launcher's command, a dock-app's app_id, a miniaturized
    /// window's title, etc. For a title bar, the balloon only serves to show
    /// a title too long to be read in full. Each `?` returns `None` (no
    /// balloon) if the target has disappeared in the meantime. `&mut self` is
    /// needed to measure the text.
    fn balloon_text(&mut self, target: &Target) -> Option<(String, Rectangle<i32, Logical>)> {
        match target {
            Target::DockTile(i) => {
                let rect = self.dock_tile_rect(*i)?;
                let tile = self.dock.get(*i)?;
                let text = if tile.clip {
                    let n = self.current_workspace;
                    let name = self
                        .workspaces
                        .get(n)
                        .map(|w| crate::i18n::workspace_name(&w.name))
                        .unwrap_or_default();
                    format!("{} — {name}", n + 1)
                } else if let Some(d) = tile.launcher.as_ref().and_then(|l| l.drawer.as_ref()) {
                    d.name.clone()
                } else if let Some(l) = &tile.launcher {
                    l.command.join(" ")
                } else {
                    "Waystep".into()
                };
                Some((text, rect))
            }
            Target::DockApp(j) => {
                let rect = self.dock_tile_rect(self.dock.len() + j)?;
                Some((self.dockapps.get(*j)?.app_id.clone(), rect))
            }
            Target::AppIcon(i) => {
                let rect = self.appicon_rect(*i)?;
                let (title, app_id) = title_and_app_id(&self.miniaturized.get(*i)?.window);
                Some((if title.is_empty() { app_id } else { title }, rect))
            }
            Target::App(j) => {
                let rect = self.app_icon_rect(*j)?;
                let id = self.app_icons.get(*j)?.id.clone();
                let label = self
                    .app_windows(&id)
                    .first()
                    .map(|w| title_and_app_id(w).1)
                    .unwrap_or(id);
                Some((label, rect))
            }
            Target::Row(row, k) => {
                let rect = self.row_rect(*row, *k)?;
                let text = match self.row_items(*row).get(*k)? {
                    crate::rows::RowItem::Launcher(l) => l.command.join(" "),
                    crate::rows::RowItem::Attracted(id) => id.clone(),
                };
                Some((text, rect))
            }
            Target::Window(w, Part::Title) => {
                // Only a title truncated in its bar.
                let frame = self.frame(w)?;
                let (title, _) = title_and_app_id(w);
                // Room available for the title (between the buttons), minus a
                // small margin, compared with the width of the bold text.
                let room = self
                    .theme
                    .titlebar_layout(frame.title.size.w as f64)
                    .title
                    .w
                    - 8.0;
                let width = self.text.measure(
                    &title,
                    self.theme.title_font_size as f32,
                    &self.theme.title_face,
                );
                (width as f64 > room).then_some((title, frame.title))
            }
            _ => None,
        }
    }

    /// Schedules or cancels the balloon for the hovered target.
    ///
    /// If the wanted balloon (text and area) is the one already scheduled or
    /// shown, nothing changes: moving inside a tile does not restart the
    /// delay. Otherwise the old one disappears and, if a non-empty text is
    /// wanted, a timer will show it after `BALLOON_DELAY`. The timer rereads
    /// `balloon_target` at the deadline rather than capturing the text; it
    /// only captures the pointer position, which centres the balloon.
    fn update_balloon(&mut self, target: &Target, pos: Point<f64, Logical>) {
        let wanted = if self.config.balloons {
            self.balloon_text(target)
        } else {
            None
        };
        let same = match (&wanted, &self.hover.balloon_target) {
            (Some((t, r)), Some((t2, r2, _))) => t == t2 && r == r2,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.hide_balloon();
        let Some((text, rect)) = wanted.filter(|(t, _)| !t.is_empty()) else {
            return;
        };
        let at_pointer = pos;
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(BALLOON_DELAY)),
            move |_, _, state| {
                if let Some((text, rect, _)) = state.hover.balloon_target.as_ref() {
                    let (text, rect) = (text.clone(), *rect);
                    state.show_balloon(text, rect, at_pointer);
                }
                TimeoutAction::Drop
            },
        );
        if let Ok(token) = inserted {
            self.hover.balloon_target = Some((text, rect, token));
        }
    }

    /// Creates the balloon below the described area (above if it would go
    /// off screen), centred horizontally on the pointer and kept inside the
    /// output. `udev::wake` asks idle screens for a new render.
    pub(crate) fn show_balloon(
        &mut self,
        text: String,
        rect: Rectangle<i32, Logical>,
        pos: Point<f64, Logical>,
    ) {
        let width = waystep_render::balloon_width(&self.theme, &mut self.text, &text).ceil() as i32;
        let height = waystep_render::BALLOON_HEIGHT as i32;
        let Some(geo) = self
            .space
            .output_under(pos)
            .next()
            .and_then(|o| self.space.output_geometry(o))
        else {
            return;
        };
        // Below the described area, otherwise above; always on screen.
        let mut y = rect.loc.y + rect.size.h + 4;
        if y + height > geo.loc.y + geo.size.h {
            y = rect.loc.y - height - 4;
        }
        let x = (pos.x as i32 - width / 2)
            .clamp(geo.loc.x, (geo.loc.x + geo.size.w - width).max(geo.loc.x));
        self.hover.balloon = Some(Balloon {
            text,
            at: (x, y).into(),
            width,
            cache: None,
        });
        crate::udev::wake(self);
    }

    /// Hides the balloon and cancels its pending timer, if any. Also called
    /// by `menu.rs` when a menu opens.
    pub fn hide_balloon(&mut self) {
        if let Some((_, _, token)) = self.hover.balloon_target.take() {
            self.loop_handle.remove(token);
        }
        self.hover.balloon = None;
    }
}

// Test of hot corner detection, a pure function testable without a
// compositor.
#[cfg(test)]
mod tests {
    use super::*;

    /// The four corners are recognised up to the output's last pixel
    /// (1279, 799), and a point on the edge but outside the corners is not
    /// one.
    #[test]
    fn corners() {
        let out = Rectangle::new((0, 0).into(), (1280, 800).into());
        let at = |x: f64, y: f64| Point::<f64, Logical>::from((x, y));
        assert_eq!(corner_at(out, at(0.0, 0.0)), Some(0));
        assert_eq!(corner_at(out, at(1279.0, 0.5)), Some(1));
        assert_eq!(corner_at(out, at(0.0, 799.0)), Some(2));
        assert_eq!(corner_at(out, at(1279.0, 799.0)), Some(3));
        assert_eq!(corner_at(out, at(10.0, 0.0)), None);
        assert_eq!(corner_at(out, at(640.0, 400.0)), None);
    }
}
