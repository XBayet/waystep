// SPDX-License-Identifier: GPL-3.0-or-later
//! Geometry of the work area: usable area (screen minus the layer-shell bars
//! and the dock),
//! placement of new windows, maximization and fullscreen.
//!
//! # Place in the whole
//!
//! This module answers "where does this window go, and what size do we
//! impose on it?". It comes in two parts:
//!
//! - free functions, pure computation (`dock_columns`, `smart_place`,
//!   `snap_rect`, `drop_zone`, `cascade`), tested by the `tests` module at
//!   the bottom of the file;
//! - `Waystep` methods that apply these computations to windows: placement
//!   when first shown (called by `handlers/compositor.rs` and
//!   `xwayland.rs`), maximization, fullscreen, snapping to a half or a
//!   quarter of the screen (called by the menus, the shortcuts, client
//!   requests and the move grab `grabs/move_grab.rs`).
//!
//! The state of each window (maximized, snapped, fullscreen, geometry to
//! restore) is stored in its `WindowData` (`shell.rs`).
//!
//! # Wayland notions
//!
//! - *Exclusive zone*: a strip that a layer-shell bar (waybar…) reserves at
//!   the edge of a screen; windows must not cover it.
//! - *Pending state* (`with_pending_state`) then `send_pending_configure`:
//!   Smithay accumulates the changes (size, `Maximized`, `Fullscreen`,
//!   `Tiled…` states) and sends them to the client in a single *configure*.
//!   The client then chooses its actual size; we can only propose it. Before
//!   the very first configure (`is_initial_configure_sent`), nothing is
//!   sent: Smithay takes care of it at the first commit.
//! - An X11 window, on the contrary, receives its geometry directly
//!   (`x.configure(rect)`), with an absolute position.
//!
//! # Rust notions met here
//!
//! - `impl Fn(Point) -> bool` as a parameter: "any function or closure with
//!   this signature". This allows testing `drop_zone` with simple closures
//!   instead of a real `Space`.
//! - Chained iterators (`once(…).chain(…).collect()`,
//!   `skip_while(…).skip(1)`): each step transforms the previous sequence,
//!   nothing is computed before `collect()`.
//! - `drop(data)` explicitly releases a `RefCell` borrow before the end of
//!   the block, so that it can be borrowed again afterwards.

use smithay::{
    backend::renderer::element::solid::SolidColorBuffer,
    desktop::Window,
    output::Output,
    reexports::wayland_protocols::xdg::{
        decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        shell::server::xdg_toplevel,
    },
    utils::{Logical, Point, Rectangle, Size},
    wayland::{compositor, shell::xdg::SurfaceCachedState},
};
use waystep_config::{Placement, SnapZone};

use crate::{
    shell::{has_ssd, window_data},
    Waystep,
};

/// Number of columns taken by `tiles` tiles of `tile` points on an output
/// `out_h` points tall (see [`crate::shell::dock_slot`]).
pub fn dock_columns(tiles: usize, tile: i32, out_h: i32) -> i32 {
    if tiles == 0 {
        return 0;
    }
    let per_column = (out_h / tile).max(1) as usize;
    tiles.div_ceil(per_column) as i32
}

/// Window Maker's "smart" placement: the first position, top to bottom then
/// left to right, where a frame of size `size` fits in `area` without
/// overlapping `others`. Candidate positions are the edges of the area and
/// the right/bottom edges of existing windows.
///
/// `None` if the window is larger than the area or no free slot fits: the
/// caller then falls back to cascading.
pub fn smart_place(
    area: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
    others: &[Rectangle<i32, Logical>],
) -> Option<Point<i32, Logical>> {
    if size.w > area.size.w || size.h > area.size.h {
        return None;
    }
    // Candidate x and y coordinates, sorted and deduplicated (`dedup`
    // removes adjacent duplicates, hence the sort beforehand).
    let mut xs: Vec<i32> = std::iter::once(area.loc.x)
        .chain(others.iter().map(|r| r.loc.x + r.size.w))
        .collect();
    let mut ys: Vec<i32> = std::iter::once(area.loc.y)
        .chain(others.iter().map(|r| r.loc.y + r.size.h))
        .collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    // Row-by-row scan: the first slot that fits in the area and touches no
    // window wins. `for &y in &ys` borrows the list and copies each integer
    // into `y`.
    for &y in &ys {
        for &x in &xs {
            let candidate = Rectangle::new((x, y).into(), size);
            if area.contains_rect(candidate) && !others.iter().any(|o| o.overlaps(candidate)) {
                return Some(candidate.loc);
            }
        }
    }
    None
}

/// Content size that keeps a new window's frame inside a usable area of
/// size `area`: the content `size` shrunk to the area (minus the `deco`
/// height of the titlebar and resizebar), but never below the
/// application's `min` size (zero: no minimum).
///
/// Window Maker does the same when a window opens larger than the screen.
/// A window whose minimum size is still too large keeps that minimum: the
/// placement then sticks it to the top-left corner so that its titlebar
/// stays in reach.
pub fn fit_in_area(
    area: Size<i32, Logical>,
    size: Size<i32, Logical>,
    deco: i32,
    min: Size<i32, Logical>,
) -> Size<i32, Logical> {
    // The cap is the area, raised to the minimum; the size only ever
    // goes down to it (a window already smaller is left alone, even
    // below its own minimum).
    (
        size.w.min(area.w.max(min.w)).max(1),
        size.h.min((area.h - deco).max(min.h)).max(1),
    )
        .into()
}

/// xdg states removed all at once when a window gets its free size back.
/// Fixed-size array (`[T; 5]`), known at compile time.
const TILED_OR_MAXIMIZED: [xdg_toplevel::State; 5] = [
    xdg_toplevel::State::Maximized,
    xdg_toplevel::State::TiledLeft,
    xdg_toplevel::State::TiledRight,
    xdg_toplevel::State::TiledTop,
    xdg_toplevel::State::TiledBottom,
];

/// Rectangle of a snap zone inside the usable area `area`.
///
/// Each axis is handled separately: start half, end half, or the full
/// length. For an odd dimension, the end half gets the extra point, so that
/// the two halves cover the whole area.
pub fn snap_rect(area: Rectangle<i32, Logical>, zone: SnapZone) -> Rectangle<i32, Logical> {
    let (left, right, top, bottom) = zone.edges();
    let half_w = area.size.w / 2;
    let half_h = area.size.h / 2;
    let (x, w) = match (left, right) {
        (true, false) => (area.loc.x, half_w),
        (false, true) => (area.loc.x + half_w, area.size.w - half_w),
        _ => (area.loc.x, area.size.w),
    };
    let (y, h) = match (top, bottom) {
        (true, false) => (area.loc.y, half_h),
        (false, true) => (area.loc.y + half_h, area.size.h - half_h),
        _ => (area.loc.y, area.size.h),
    };
    Rectangle::new((x, y).into(), (w, h).into())
}

/// Axis of a partial maximization (Window Maker's "Maximize vertically" and
/// "Maximize horizontally").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaxAxis {
    /// Full height of the usable area; the width stays.
    Vertical,
    /// Full width of the usable area; the height stays.
    Horizontal,
}

/// Rectangle of a window maximized along `axis`: the usable `area` along
/// that axis, the free geometry `free` along the other.
pub fn axis_rect(
    area: Rectangle<i32, Logical>,
    free: Rectangle<i32, Logical>,
    axis: MaxAxis,
) -> Rectangle<i32, Logical> {
    match axis {
        MaxAxis::Vertical => Rectangle::new(
            (free.loc.x, area.loc.y).into(),
            (free.size.w, area.size.h).into(),
        ),
        MaxAxis::Horizontal => Rectangle::new(
            (area.loc.x, free.loc.y).into(),
            (area.size.w, free.size.h).into(),
        ),
    }
}

/// What happens to a window dropped against a screen edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZone {
    /// Top edge: the window is maximized.
    Maximize,
    /// Left or right edge (and corners): the window is snapped.
    Snap(SnapZone),
}

/// Distance (points) from the screen edge that triggers snapping.
const EDGE: f64 = 4.0;

/// Snap zone designated by pointer `pos` on an output with geometry `out`;
/// `outer(p)` tells whether `p` lies outside every output (edges shared
/// between two screens do not snap: the pointer crosses them).
pub fn drop_zone(
    out: Rectangle<i32, Logical>,
    pos: Point<f64, Logical>,
    outer: impl Fn(Point<i32, Logical>) -> bool,
) -> Option<DropZone> {
    // Edges touched: the pointer is less than `EDGE` points from the edge,
    // and the point just beyond belongs to no output.
    let (x0, y0) = (out.loc.x as f64, out.loc.y as f64);
    let (x1, y1) = (x0 + out.size.w as f64, y0 + out.size.h as f64);
    let (px, py) = (pos.x as i32, pos.y as i32);
    let left = pos.x - x0 < EDGE && outer((out.loc.x - 1, py).into());
    let right = x1 - pos.x <= EDGE && outer((out.loc.x + out.size.w, py).into());
    let top = pos.y - y0 < EDGE && outer((px, out.loc.y - 1).into());
    // Corners: along a side edge, near the top or the bottom.
    let corner = (out.size.h as f64 / 8.0).max(48.0);
    let near_top = pos.y - y0 < corner;
    let near_bottom = y1 - pos.y <= corner;
    // Side edge first (half or quarter depending on the height), then top edge.
    // `_ => return None` leaves the function from inside the `match`.
    Some(match (left, right) {
        (true, _) if near_top => DropZone::Snap(SnapZone::TopLeft),
        (true, _) if near_bottom => DropZone::Snap(SnapZone::BottomLeft),
        (true, _) => DropZone::Snap(SnapZone::Left),
        (_, true) if near_top => DropZone::Snap(SnapZone::TopRight),
        (_, true) if near_bottom => DropZone::Snap(SnapZone::BottomRight),
        (_, true) => DropZone::Snap(SnapZone::Right),
        _ if top => DropZone::Maximize,
        _ => return None,
    })
}

/// Preview of the snap zone during a move: a veil and a border in the
/// accent colours.
#[derive(Debug, Default)]
pub struct SnapPreview {
    /// Displayed zone; `None`: no preview.
    pub rect: Option<Rectangle<i32, Logical>>,
    /// Veil, then the top, bottom, left and right borders.
    pub buffers: [SolidColorBuffer; 5],
}

impl SnapPreview {
    /// Border thickness, in points.
    const BORDER: i32 = 2;
    /// Premultiplied colours (blue accent, veil at 25 %, border at 80 %).
    const FILL: [f32; 4] = [0.052, 0.13, 0.224, 0.25];
    const LINE: [f32; 4] = [0.166, 0.414, 0.715, 0.8];

    /// Changes the displayed zone; called by the move grab on every motion.
    /// The solid-colour buffers are resized only if there is a zone;
    /// `let … else { return }` leaves otherwise.
    pub fn set(&mut self, rect: Option<Rectangle<i32, Logical>>) {
        self.rect = rect;
        let Some(r) = rect else { return };
        let b = Self::BORDER;
        self.buffers[0].update(r.size, Self::FILL);
        self.buffers[1].update((r.size.w, b), Self::LINE);
        self.buffers[2].update((r.size.w, b), Self::LINE);
        self.buffers[3].update((b, r.size.h), Self::LINE);
        self.buffers[4].update((b, r.size.h), Self::LINE);
    }

    /// (Logical) position of each buffer, for `render.rs`: the borders
    /// first, the veil last (the list goes from front to back). `vec![…]` is
    /// a macro that builds a `Vec` from a list.
    pub fn parts(&self) -> Vec<(&SolidColorBuffer, Point<i32, Logical>)> {
        let Some(r) = self.rect else {
            return Vec::new();
        };
        let b = Self::BORDER;
        let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
        vec![
            (&self.buffers[1], (x, y).into()),
            (&self.buffers[2], (x, y + h - b).into()),
            (&self.buffers[3], (x, y).into()),
            (&self.buffers[4], (x + w - b, y).into()),
            (&self.buffers[0], (x, y).into()),
        ]
    }
}

/// Cascade position of the `n`-th window (corner of the frame).
///
/// Offset of 32 points per window, on a cycle of 10, clamped so that the
/// frame stays inside the area (stuck to the edge if it is too large).
fn cascade(area: Rectangle<i32, Logical>, n: i32, size: Size<i32, Logical>) -> Point<i32, Logical> {
    let step = 32;
    let offset = 48 + step * (n % 10);
    let x = (area.loc.x + offset).min(area.loc.x + (area.size.w - size.w).max(0));
    let y = (area.loc.y + offset).min(area.loc.y + (area.size.h - size.h).max(0));
    (x, y).into()
}

/// Minimum and maximum content sizes declared by an application (zero: no
/// limit). A Wayland window declares them in its surface state
/// (`set_min_size`, `set_max_size`), an X11 window in its size hints.
pub fn size_limits(window: &Window) -> (Size<i32, Logical>, Size<i32, Logical>) {
    match (window.toplevel(), window.x11_surface()) {
        (Some(t), _) => compositor::with_states(t.wl_surface(), |states| {
            let mut guard = states.cached_state.get::<SurfaceCachedState>();
            let data = guard.current();
            (data.min_size, data.max_size)
        }),
        (None, Some(x)) => (
            x.min_size().unwrap_or_default(),
            x.max_size().unwrap_or_default(),
        ),
        (None, None) => (Size::default(), Size::default()),
    }
}

// `Waystep` methods related to window geometry.
impl Waystep {
    /// Heights of a window's titlebar and resizebar (zero without
    /// decorations or in fullscreen; the resizebar only when it is not
    /// removed by the `no-resizebar` attribute).
    pub fn decoration_heights(&self, window: &Window) -> (i32, i32) {
        if self.decorated(window) {
            let resize_bar = !window_data(window).borrow().no_resizebar;
            (
                self.theme.title_height.round() as i32,
                if resize_bar {
                    self.theme.resizebar_height.round() as i32
                } else {
                    0
                },
            )
        } else {
            (0, 0)
        }
    }

    /// Does Waystep draw this window's frame?
    pub fn decorated(&self, window: &Window) -> bool {
        let data = window_data(window).borrow();
        has_ssd(window) && data.fullscreen.is_none() && !data.no_titlebar
    }

    /// Like [`Self::decorated`], but based on the state that will be sent to
    /// the client (the window may not have accepted its decorations yet).
    fn will_be_decorated(&self, window: &Window) -> bool {
        window.toplevel().is_some_and(|t| {
            t.with_pending_state(|s| s.decoration_mode) == Some(DecorationMode::ServerSide)
        }) && {
            let data = window_data(window).borrow();
            data.fullscreen.is_none() && !data.no_titlebar
        }
    }

    /// Rectangle of a window including its frame (titlebar only if shaded).
    pub fn framed_rect(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let (th, rh) = self.decoration_heights(window);
        let h = if window_data(window).borrow().shaded {
            th
        } else {
            size.h + th + rh
        };
        Some(Rectangle::new(
            (loc.x, loc.y - th).into(),
            (size.w, h).into(),
        ))
    }

    /// Output containing the window's centre, otherwise the first one. This
    /// is the output on which it maximizes or snaps.
    pub fn output_of(&self, window: &Window) -> Option<Output> {
        let center = self.space.element_location(window).map(|loc| {
            let size = window.geometry().size;
            Point::<i32, Logical>::from((loc.x + size.w / 2, loc.y + size.h / 2))
        });
        center
            .and_then(|c| {
                self.space
                    .outputs()
                    .find(|o| self.space.output_geometry(o).is_some_and(|g| g.contains(c)))
                    .cloned()
            })
            .or_else(|| self.space.outputs().next().cloned())
    }

    /// Usable area of an output: the output minus the exclusive zones of the
    /// layer-shell bars and, on the primary output, the dock columns.
    /// Windows are placed and maximized within it.
    ///
    /// The "primary output" is the first one of the space: it carries the
    /// dock. Dock-apps occupy dock tiles and therefore count in the number of
    /// columns.
    pub fn usable_area(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let mut area = self.non_exclusive_zone(output)?;
        if self.space.outputs().next() == Some(output) {
            let tile = self.theme.tile_size.round() as i32;
            let columns = dock_columns(self.dock.len() + self.dockapps.len(), tile, area.size.h);
            area.size.w = (area.size.w - columns * tile).max(tile);
        }
        Some(area)
    }

    /// Places a new window when it is first shown, according to the
    /// configured policy.
    ///
    /// Computations are done on the full frame (titlebar and resizebar
    /// included); the final position is the content's, hence shifted by the
    /// title height. Windows that are already maximized, fullscreen or
    /// unmanaged keep their position.
    pub fn place_new_window(&mut self, window: &Window) {
        // Step 1: excluded cases. The block limits the lifetime of the `data` borrow.
        {
            let data = window_data(window).borrow();
            if data.maximized || data.fullscreen.is_some() || data.unmanaged {
                return;
            }
        }
        let Some(area) = self.output_of(window).and_then(|o| self.usable_area(&o)) else {
            return;
        };
        // Step 2: frame size, shrunk if the window opens larger than the
        // usable area, and rectangles of the other windows.
        let (th, rh) = self.decoration_heights(window);
        let mut size = window.geometry().size;
        let fitted = fit_in_area(area.size, size, th + rh, size_limits(window).0);
        if fitted != size {
            tracing::debug!(
                ?size,
                ?fitted,
                "new window larger than the usable area: shrunk"
            );
            self.propose_size(window, fitted);
            size = fitted;
        }
        let framed: Size<i32, Logical> = (size.w, size.h + th + rh).into();
        let others: Vec<_> = self
            .space
            .elements()
            .filter(|w| *w != window)
            .filter_map(|w| self.framed_rect(w))
            .collect();
        // Step 3: configured policy; if it finds nothing (or is `Cascade`),
        // fall back to cascading.
        let corner = match self.config.placement {
            Placement::Smart => smart_place(area, framed, &others),
            Placement::Center => Some(
                (
                    area.loc.x + (area.size.w - framed.w).max(0) / 2,
                    area.loc.y + (area.size.h - framed.h).max(0) / 2,
                )
                    .into(),
            ),
            Placement::Cascade => None,
        }
        .unwrap_or_else(|| cascade(area, others.len() as i32, framed));
        self.relocate(window, (corner.x, corner.y + th).into());
    }

    /// Proposes a new content size to a window: a configure for a Wayland
    /// window (the client redraws at that size), the geometry itself for
    /// an X11 window.
    fn propose_size(&self, window: &Window, size: Size<i32, Logical>) {
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|state| state.size = Some(size));
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        } else if let Some(x) = window.x11_surface() {
            let _ = x.configure(Rectangle::new(x.geometry().loc, size));
        }
    }

    /// Largest content size a new window should take: the usable area of
    /// the primary output (where `new_toplevel` maps windows first) minus
    /// the titlebar and the resizebar. Sent as `configure_bounds` in the
    /// first configure, so that applications that honour it (GTK, Qt,
    /// Firefox) choose a size that fits before they draw.
    pub fn new_window_bounds(&self) -> Option<Size<i32, Logical>> {
        let output = self.space.outputs().next()?.clone();
        let area = self.usable_area(&output)?;
        let deco = (self.theme.title_height + self.theme.resizebar_height).round() as i32;
        Some((area.size.w.max(1), (area.size.h - deco).max(1)).into())
    }

    /// Moves a window without changing the stacking order.
    ///
    /// `Space::map_element` puts the window back on top of the stack: we
    /// first record the windows above it, then raise them one by one to
    /// restore the order.
    pub fn relocate(&mut self, window: &Window, location: Point<i32, Logical>) {
        if self.space.element_location(window) == Some(location) {
            return;
        }
        let above: Vec<Window> = self
            .space
            .elements()
            .skip_while(|w| *w != window)
            .skip(1)
            .cloned()
            .collect();
        self.space.map_element(window.clone(), location, false);
        for w in &above {
            self.space.raise_element(w, false);
        }
        self.sync_x11_geometry(window);
    }

    /// An X11 window must know its actual position and size (its menus are
    /// placed in absolute coordinates).
    pub fn sync_x11_geometry(&self, window: &Window) {
        if let (Some(x), Some(loc)) = (window.x11_surface(), self.space.element_location(window)) {
            let rect = Rectangle::new(loc, x.geometry().size);
            if x.geometry() != rect {
                let _ = x.configure(rect);
            }
        }
    }

    /// Imposed content geometry (maximized or fullscreen), if any.
    ///
    /// Fullscreen: the whole output. Maximized: the usable area. Snapped: the
    /// snap zone within the usable area. In these last two cases, the room
    /// for the frame is removed at the top and bottom.
    fn imposed_geometry(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let (fullscreen, maximized) = {
            let data = window_data(window).borrow();
            (data.fullscreen.clone(), data.maximized)
        };
        if let Some(output) = fullscreen {
            return self
                .space
                .output_geometry(&output)
                .or_else(|| self.space.output_geometry(&self.output_of(window)?));
        }
        let (snap, axis, restore) = {
            let data = window_data(window).borrow();
            (data.snap, data.axis_max, data.restore)
        };
        if !maximized && snap.is_none() && axis.is_none() {
            return None;
        }
        let mut area = self.usable_area(&self.output_of(window)?)?;
        let no_resize = window_data(window).borrow().no_resizebar;
        // `full-maximize` (Window Maker's FullMaximize): the maximized
        // window covers everything, the dock columns and the layer-shell
        // bars included. Fullscreen already does, and the snap and partial
        // maximizations stay within the usable area.
        if maximized && window_data(window).borrow().full_maximize {
            area = self.space.output_geometry(&self.output_of(window)?)?;
        }
        let (th, rh) = if self.will_be_decorated(window) {
            (
                self.theme.title_height.round() as i32,
                if no_resize {
                    0
                } else {
                    self.theme.resizebar_height.round() as i32
                },
            )
        } else {
            (0, 0)
        };
        if let (false, Some(zone)) = (maximized, snap) {
            area = snap_rect(area, zone);
        } else if let (false, None, Some(axis)) = (maximized, snap, axis) {
            // Partial maximization: the free geometry (frame included)
            // along the other axis; without one, the current geometry.
            let free = restore
                .or_else(|| {
                    let loc = self.space.element_location(window)?;
                    Some(Rectangle::new(loc, window.geometry().size))
                })
                .map(|r| {
                    Rectangle::new(
                        (r.loc.x, r.loc.y - th).into(),
                        (r.size.w, r.size.h + th + rh).into(),
                    )
                })?;
            area = axis_rect(area, free, axis);
        }
        Some(Rectangle::new(
            (area.loc.x, area.loc.y + th).into(),
            (area.size.w, (area.size.h - th - rh).max(1)).into(),
        ))
    }

    /// Sends the imposed size and states to the client, and places the
    /// window.
    ///
    /// Common path for maximization, fullscreen, snapping and
    /// `refit_windows`.
    fn apply_geometry(&mut self, window: &Window) {
        // X11 case: states and geometry are applied directly.
        if let Some(x) = window.x11_surface().cloned() {
            let (fullscreen, maximized) = {
                let data = window_data(window).borrow();
                (data.fullscreen.is_some(), data.maximized)
            };
            let _ = x.set_fullscreen(fullscreen);
            let _ = x.set_maximized(maximized && !fullscreen);
            if let Some(rect) = self.imposed_geometry(window) {
                if x.geometry() != rect {
                    let _ = x.configure(rect);
                }
                self.relocate(window, rect.loc);
            }
            return;
        }
        // Wayland case: the xdg states are put in the pending state, along
        // with the imposed size, then sent in a single configure.
        let Some(toplevel) = window.toplevel().cloned() else {
            return;
        };
        let (fullscreen, maximized) = {
            let data = window_data(window).borrow();
            (data.fullscreen.is_some(), data.maximized)
        };
        let imposed = self.imposed_geometry(window);
        // Snapped window: the edges stuck to the screen are "tiled" (the
        // client removes shadows and rounded corners there).
        let (tl, tr, tt, tb) = {
            let data = window_data(window).borrow();
            match (data.snap, data.axis_max) {
                _ if maximized || fullscreen => (false, false, false, false),
                (Some(zone), _) => zone.edges(),
                // Partial maximization: the two edges against the screen.
                (None, Some(MaxAxis::Vertical)) => (false, false, true, true),
                (None, Some(MaxAxis::Horizontal)) => (true, true, false, false),
                (None, None) => (false, false, false, false),
            }
        };
        toplevel.with_pending_state(|s| {
            for (state, on) in [
                (xdg_toplevel::State::Fullscreen, fullscreen),
                (xdg_toplevel::State::Maximized, maximized && !fullscreen),
                (xdg_toplevel::State::TiledLeft, tl),
                (xdg_toplevel::State::TiledRight, tr),
                (xdg_toplevel::State::TiledTop, tt),
                (xdg_toplevel::State::TiledBottom, tb),
            ] {
                if on {
                    s.states.set(state);
                } else {
                    s.states.unset(state);
                }
            }
            if let Some(rect) = imposed {
                s.size = Some(rect.size);
            }
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
        if let Some(rect) = imposed {
            self.relocate(window, rect.loc);
        }
    }

    /// Remembers the "normal" geometry before leaving it. Nothing is recorded
    /// if the window is already maximized, snapped or fullscreen: we keep the
    /// free geometry remembered the first time.
    fn save_restore_geometry(&self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        if data.maximized
            || data.fullscreen.is_some()
            || data.snap.is_some()
            || data.axis_max.is_some()
        {
            return;
        }
        data.restore = self
            .space
            .element_location(window)
            .map(|loc| Rectangle::new(loc, window.geometry().size));
    }

    /// Goes back to the remembered geometry (size left to the client if
    /// unknown). For a Wayland window, `s.size = None` lets the client choose.
    fn restore_geometry(&mut self, window: &Window) {
        let restore = window_data(window).borrow_mut().restore.take();
        if let Some(x) = window.x11_surface().cloned() {
            let _ = x.set_fullscreen(false);
            let _ = x.set_maximized(false);
            if let Some(r) = restore.filter(|r| r.size.w > 0 && r.size.h > 0) {
                let _ = x.configure(r);
                self.relocate(window, r.loc);
            }
            return;
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                s.size = restore.map(|r| r.size).filter(|s| s.w > 0 && s.h > 0);
            });
        }
        self.apply_geometry(window);
        if let Some(r) = restore {
            self.relocate(window, r.loc);
        }
    }

    /// Maximizes (`on`) a window or gives it back its free size.
    ///
    /// If the window is also fullscreen, fullscreen keeps priority: the
    /// imposed geometry is reapplied instead of restoring.
    pub fn set_maximized(&mut self, window: &Window, on: bool) {
        if window_data(window).borrow().maximized == on {
            return;
        }
        self.save_restore_geometry(window);
        {
            let mut data = window_data(window).borrow_mut();
            data.maximized = on;
            if on {
                data.shaded = false;
                // Maximizing a snapped window: restoring it afterwards gives
                // back its free geometry, not the snap.
                data.snap = None;
                data.axis_max = None;
            }
        }
        if on || window_data(window).borrow().fullscreen.is_some() {
            self.apply_geometry(window);
        } else {
            self.restore_geometry(window);
        }
        self.refresh_pointer_focus();
        // Event for the sound daemon (wssound); the axis maximization goes
        // through here too.
        crate::ipc::emit(if on { "maximize" } else { "unmaximize" });
    }

    /// Maximizes a window along one axis, or restores it (Window Maker's
    /// "Maximize vertically / horizontally").
    ///
    /// Already maximized along that axis: restored. Maximized along the
    /// other axis: becomes fully maximized (both axes). Fully maximized:
    /// restored. Snapped: the snap is dropped first (the free geometry
    /// comes back along the other axis).
    pub fn toggle_axis_maximized(&mut self, window: &Window, axis: MaxAxis) {
        let (maximized, current, fullscreen) = {
            let data = window_data(window).borrow();
            (data.maximized, data.axis_max, data.fullscreen.is_some())
        };
        if fullscreen {
            return;
        }
        if maximized {
            self.set_maximized(window, false);
            return;
        }
        match current {
            Some(a) if a == axis => {
                window_data(window).borrow_mut().axis_max = None;
                self.restore_geometry(window);
            }
            Some(_) => self.set_maximized(window, true),
            None => {
                if window_data(window).borrow().snap.is_some() {
                    self.set_snap(window, None);
                }
                self.save_restore_geometry(window);
                {
                    let mut data = window_data(window).borrow_mut();
                    data.shaded = false;
                    data.axis_max = Some(axis);
                }
                self.apply_geometry(window);
            }
        }
        self.refresh_pointer_focus();
    }

    /// Puts a window in fullscreen or takes it out.
    ///
    /// `output`: output requested by the client, otherwise the window's.
    /// When leaving fullscreen, a window still maximized or snapped gets that
    /// state back; otherwise it returns to its free geometry.
    pub fn set_fullscreen(&mut self, window: &Window, on: bool, output: Option<Output>) {
        if window_data(window).borrow().fullscreen.is_some() == on {
            return;
        }
        self.save_restore_geometry(window);
        let output = output.or_else(|| self.output_of(window));
        {
            let mut data = window_data(window).borrow_mut();
            data.fullscreen = if on { output } else { None };
            if on {
                data.shaded = false;
            }
        }
        if on || {
            let data = window_data(window).borrow();
            data.maximized || data.snap.is_some() || data.axis_max.is_some()
        } {
            self.apply_geometry(window);
        } else {
            self.restore_geometry(window);
        }
        self.refresh_pointer_focus();
    }

    /// Snaps the window to a zone of the screen (`None`: releases it, it goes
    /// back to its previous geometry).
    ///
    /// No effect in fullscreen. Snapping a maximized window removes its
    /// maximization.
    pub fn set_snap(&mut self, window: &Window, zone: Option<SnapZone>) {
        let current = {
            let data = window_data(window).borrow();
            if data.fullscreen.is_some() {
                return;
            }
            data.snap
        };
        if current == zone && !window_data(window).borrow().maximized {
            return;
        }
        match zone {
            Some(zone) => {
                self.save_restore_geometry(window);
                {
                    let mut data = window_data(window).borrow_mut();
                    data.maximized = false;
                    data.shaded = false;
                    data.snap = Some(zone);
                    data.axis_max = None;
                }
                if let Some(x) = window.x11_surface() {
                    let _ = x.set_maximized(false);
                }
                self.apply_geometry(window);
            }
            None => {
                window_data(window).borrow_mut().snap = None;
                if window_data(window).borrow().maximized {
                    self.apply_geometry(window);
                } else {
                    self.restore_geometry(window);
                }
            }
        }
        self.refresh_pointer_focus();
    }

    /// Gives a maximized or snapped window its free geometry back.
    pub fn restore_window(&mut self, window: &Window) {
        if window_data(window).borrow().maximized {
            self.set_maximized(window, false);
        } else {
            self.set_snap(window, None);
        }
    }

    /// Snap zone under the pointer during a move, with the rectangle the
    /// window (frame included) would occupy.
    ///
    /// Called by the move grab on every motion, for the preview and for
    /// snapping on release. Disabled by the `edge_snapping` configuration
    /// option.
    pub fn drop_zone_at(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(DropZone, Rectangle<i32, Logical>)> {
        if !self.config.edge_snapping {
            return None;
        }
        let output = self.space.output_under(pos).next()?.clone();
        let geo = self.space.output_geometry(&output)?;
        let outer = |p: Point<i32, Logical>| {
            !self
                .space
                .outputs()
                .any(|o| self.space.output_geometry(o).is_some_and(|g| g.contains(p)))
        };
        let zone = drop_zone(geo, pos, outer)?;
        let area = self.usable_area(&output)?;
        Some((
            zone,
            match zone {
                DropZone::Maximize => area,
                DropZone::Snap(z) => snap_rect(area, z),
            },
        ))
    }

    /// Window dropped on a snap zone (`rect`: the zone, on the target
    /// output). `origin`: position before the move, where the window returns
    /// when it is restored.
    pub fn drop_window(
        &mut self,
        window: &Window,
        (zone, rect): (DropZone, Rectangle<i32, Logical>),
        origin: Rectangle<i32, Logical>,
    ) {
        // The window is first centred on the target zone: maximization and
        // snapping follow the output containing its centre.
        let size = window.geometry().size;
        self.relocate(
            window,
            (
                rect.loc.x + (rect.size.w - size.w) / 2,
                rect.loc.y + (rect.size.h - size.h) / 2,
            )
                .into(),
        );
        match zone {
            DropZone::Maximize => self.set_maximized(window, true),
            DropZone::Snap(z) => self.set_snap(window, Some(z)),
        }
        window_data(window).borrow_mut().restore = Some(origin);
    }

    /// Maximized or snapped window that starts being moved: it gets its free
    /// size back, under the pointer (`grab`: the grabbed point, kept at the
    /// same proportion of the width). Returns its new position and its free
    /// geometry (position before snapping, restored size).
    pub fn detach_for_move(
        &mut self,
        window: &Window,
        grab: Point<f64, Logical>,
    ) -> Option<(Point<i32, Logical>, Rectangle<i32, Logical>)> {
        // Step 1: the imposed state is forgotten, the free geometry retrieved.
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let restore = {
            let mut data = window_data(window).borrow_mut();
            data.maximized = false;
            data.snap = None;
            data.axis_max = None;
            data.restore.take()
        };
        // Unknown free size (maximized from the start): the client chooses
        // it; meanwhile, half of the current size serves as a reference.
        let known = restore.map(|r| r.size).filter(|s| s.w > 0 && s.h > 0);
        let free = known.unwrap_or((size.w / 2, size.h / 2).into());
        // Step 2: new position, so that the grabbed point stays under the
        // pointer at the same proportion of the width.
        let ratio = if size.w > 0 {
            ((grab.x - loc.x as f64) / size.w as f64).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let new_loc: Point<i32, Logical> =
            ((grab.x - ratio * free.w as f64).round() as i32, loc.y).into();
        // Step 3: the client is notified (X11: direct geometry; Wayland:
        // states removed and free size proposed, or left to its choice).
        if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
            let _ = x.configure(Rectangle::new(new_loc, free));
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for state in TILED_OR_MAXIMIZED {
                    s.states.unset(state);
                }
                s.size = known;
            });
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        }
        self.relocate(window, new_loc);
        Some((
            new_loc,
            Rectangle::new(restore.map_or(new_loc, |r| r.loc), free),
        ))
    }

    /// Leaves the maximized or snapped state when the user resizes the
    /// window: it keeps its current size.
    pub fn drop_imposed(&mut self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        if !data.maximized && data.snap.is_none() && data.axis_max.is_none() {
            return;
        }
        data.maximized = false;
        data.snap = None;
        data.axis_max = None;
        data.restore = None;
        drop(data);
        if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for state in TILED_OR_MAXIMIZED {
                    s.states.unset(state);
                }
            });
            if t.is_initial_configure_sent() {
                t.send_pending_configure();
            }
        }
    }

    /// Readjusts maximized or fullscreen windows when the usable area changes
    /// (screen resized, dock-app added or removed, decorations accepted by
    /// the client…). Does nothing if everything is already in place.
    ///
    /// Layer-shell surfaces and X11 dock-apps are repositioned first, since
    /// they determine the usable area. The window list is copied
    /// (`cloned().collect()`) before the loop: `apply_geometry` modifies the
    /// space, which cannot be iterated at the same time.
    pub fn refit_windows(&mut self) {
        self.arrange_layers();
        self.place_x11_dockapps();
        self.clamp_desktop_icons();
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| {
                let d = window_data(w).borrow();
                d.maximized || d.snap.is_some() || d.axis_max.is_some() || d.fullscreen.is_some()
            })
            .cloned()
            .collect();
        for window in windows {
            // Fullscreen output gone: the window follows the output containing it.
            let gone = window_data(&window)
                .borrow()
                .fullscreen
                .as_ref()
                .is_some_and(|o| self.space.output_geometry(o).is_none());
            if gone {
                let output = self.output_of(&window);
                window_data(&window).borrow_mut().fullscreen = output;
            }
            self.apply_geometry(&window);
        }
    }

    /// Number of windows, from the top of the stack, drawn above the dock: up
    /// to and including the highest fullscreen window. Used by `render.rs`
    /// and `target_at` (`shell.rs`) to keep the same order for display and
    /// clicks.
    pub fn windows_above_dock(&self) -> usize {
        self.space
            .elements()
            .rev()
            .position(|w| window_data(w).borrow().fullscreen.is_some())
            .map_or(0, |i| i + 1)
    }
}

// Tests of the pure computation functions: no compositor needed, only
// rectangles. `use super::*` imports the whole parent module.
#[cfg(test)]
mod tests {
    use super::*;

    /// Shorthand to build a logical rectangle from its four coordinates.
    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    /// The number of dock columns follows the filling (12 tiles of 64 fit in
    /// 800 points), and a screen that is too short gives one column per
    /// tile.
    #[test]
    fn dock_columns_count() {
        assert_eq!(dock_columns(0, 64, 800), 0);
        assert_eq!(dock_columns(12, 64, 800), 1);
        assert_eq!(dock_columns(13, 64, 800), 2);
        assert_eq!(dock_columns(3, 64, 40), 3);
    }

    /// Smart placement fills the free space row by row, then gives up when
    /// nothing fits.
    #[test]
    fn smart_place_fills_free_space() {
        let area = rect(0, 0, 1216, 800);
        let size = (500, 400).into();
        assert_eq!(smart_place(area, size, &[]), Some((0, 0).into()));
        // To the right of the first window.
        let first = rect(0, 0, 500, 400);
        assert_eq!(smart_place(area, size, &[first]), Some((500, 0).into()));
        // No more room on the first row: below the first window.
        let second = rect(500, 0, 500, 400);
        assert_eq!(
            smart_place(area, size, &[first, second]),
            Some((0, 400).into())
        );
        // Full screen or window too large: no room.
        let third = rect(0, 400, 1216, 400);
        assert_eq!(smart_place(area, size, &[first, second, third]), None);
        assert_eq!(smart_place(area, (2000, 10).into(), &[]), None);
    }

    /// Partial maximization: full usable area along one axis, free
    /// geometry along the other.
    #[test]
    fn axis_rects_keep_the_other_axis() {
        let area = rect(0, 0, 1216, 800);
        let free = rect(100, 50, 300, 230);
        assert_eq!(
            axis_rect(area, free, MaxAxis::Vertical),
            rect(100, 0, 300, 800)
        );
        assert_eq!(
            axis_rect(area, free, MaxAxis::Horizontal),
            rect(0, 50, 1216, 230)
        );
    }

    /// Splitting the usable area into halves and quarters.
    #[test]
    fn snap_rects_split_area() {
        let area = rect(10, 20, 1001, 801);
        assert_eq!(snap_rect(area, SnapZone::Left), rect(10, 20, 500, 801));
        assert_eq!(snap_rect(area, SnapZone::Right), rect(510, 20, 501, 801));
        assert_eq!(snap_rect(area, SnapZone::Top), rect(10, 20, 1001, 400));
        assert_eq!(
            snap_rect(area, SnapZone::BottomRight),
            rect(510, 420, 501, 401)
        );
        assert_eq!(snap_rect(area, SnapZone::TopLeft), rect(10, 20, 500, 400));
    }

    /// Only the outer edges of the set of screens snap; the bottom of the
    /// screen never snaps.
    #[test]
    fn drop_zones_on_outer_edges_only() {
        let out = rect(0, 0, 1280, 800);
        let single = |p: Point<i32, Logical>| !out.contains(p);
        let at = |x: f64, y: f64| Point::<f64, Logical>::from((x, y));
        assert_eq!(
            drop_zone(out, at(0.0, 400.0), single),
            Some(DropZone::Snap(SnapZone::Left))
        );
        assert_eq!(
            drop_zone(out, at(1279.0, 400.0), single),
            Some(DropZone::Snap(SnapZone::Right))
        );
        assert_eq!(
            drop_zone(out, at(600.0, 0.0), single),
            Some(DropZone::Maximize)
        );
        assert_eq!(
            drop_zone(out, at(0.0, 10.0), single),
            Some(DropZone::Snap(SnapZone::TopLeft))
        );
        assert_eq!(
            drop_zone(out, at(1279.0, 790.0), single),
            Some(DropZone::Snap(SnapZone::BottomRight))
        );
        assert_eq!(drop_zone(out, at(600.0, 400.0), single), None);
        assert_eq!(drop_zone(out, at(600.0, 799.0), single), None);
        // A second screen on the right: the shared edge does not snap.
        let right = rect(1280, 0, 1280, 800);
        let dual = |p: Point<i32, Logical>| !out.contains(p) && !right.contains(p);
        assert_eq!(drop_zone(out, at(1279.0, 400.0), dual), None);
        assert_eq!(drop_zone(right, at(1280.0, 400.0), dual), None);
        assert_eq!(
            drop_zone(right, at(2559.0, 400.0), dual),
            Some(DropZone::Snap(SnapZone::Right))
        );
    }

    /// A window that opens larger than the usable area is shrunk to it.
    #[test]
    fn fit_in_area_shrinks_oversized_windows() {
        let area: Size<i32, Logical> = (1216, 800).into();
        let none = Size::default();
        // The live-run case: Firefox at 1264 x 812 in a 1216 x 800 output,
        // with a 22 + 8 point frame.
        assert_eq!(
            fit_in_area(area, (1264, 812).into(), 30, none),
            (1216, 770).into()
        );
        // A window that fits is left alone.
        assert_eq!(
            fit_in_area(area, (640, 480).into(), 30, none),
            (640, 480).into()
        );
        // The application's minimum wins over the area.
        assert_eq!(
            fit_in_area(area, (1400, 900).into(), 30, (1300, 780).into()),
            (1300, 780).into()
        );
        // Never enlarged, not even up to the minimum.
        assert_eq!(
            fit_in_area(area, (100, 100).into(), 30, (200, 200).into()),
            (100, 100).into()
        );
        // Degenerate area: never a zero size.
        assert_eq!(
            fit_in_area((0, 10).into(), (100, 100).into(), 30, none),
            (1, 1).into()
        );
    }

    /// Cascading shifts each new window and keeps large windows inside the
    /// area.
    #[test]
    fn cascade_stays_in_area() {
        let area = rect(0, 0, 1216, 800);
        assert_eq!(cascade(area, 0, (500, 400).into()), (48, 48).into());
        assert_eq!(cascade(area, 1, (500, 400).into()), (80, 80).into());
        // Large window: stuck to the edge to stay visible.
        assert_eq!(cascade(area, 3, (1200, 790).into()), (16, 10).into());
    }
}
