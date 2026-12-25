// SPDX-License-Identifier: GPL-3.0-or-later
//! Window Maker-style window management: frames (titlebar, resizebar),
//! shade, miniaturization into appicons, dock and focus.
//!
//! # Place in the whole
//!
//! This module is the "window manager" core of Waystep. It provides:
//!
//! - the data Waystep attaches to each window (`WindowData`: shaded,
//!   maximized, fullscreen, stacking layer…) and the small free functions
//!   that query a `Window` (title, surface, focus target, server-side
//!   decorations);
//! - the *hit test* (`target_at`): which element lies under the pointer —
//!   menus, layer-shell bars, dock, appicons or windows — in display order.
//!   `input.rs` uses it on every click and motion;
//! - the handling of left clicks on Waystep's elements
//!   (`handle_left_press`): titlebar buttons, double-click, start of a move
//!   or a resize, dragging towards the dock;
//! - keyboard focus (`focus_window`, `set_focus`) and stacking (`restack`);
//!   miniaturization and restoration.
//!
//! Geometry (usable area, placement, maximization) is in `layout.rs`,
//! drawing in `render.rs`, the interactive dock in `dock.rs`, mouse moves in
//! `grabs/`.
//!
//! # Wayland notions
//!
//! - A Smithay `Window` wraps either a Wayland window (surface with the
//!   `xdg_toplevel` role) or an X11 window coming from XWayland; hence the
//!   many `if let Some(x) = window.x11_surface()`.
//! - *Configure*: the message through which the compositor proposes a state
//!   to a window (size, activated, maximized…); the client applies it and
//!   answers with a *commit* of its surface.
//! - *Serial* (`Serial`): a unique number attached to an input event;
//!   requests that depend on it (focus, grab) quote it to prove they answer
//!   a real user action.
//! - *Pointer grab*: during a move or a resize, an object
//!   (`MoveSurfaceGrab`, `ResizeSurfaceGrab`) receives all pointer events
//!   instead of the clients, until the button is released.
//! - *SSD* (server-side decorations): the compositor draws the frame;
//!   conversely, with CSD, the client draws its own decorations.
//!
//! # Rust notions met here
//!
//! - `RefCell<T>`: *interior mutability*. A `Window` is shared (cloning it
//!   copies a pointer), and the data attached to it is only reachable
//!   through a shared reference `&`. `RefCell` still allows modifying it:
//!   `borrow()` to read, `borrow_mut()` to write, with a runtime check (two
//!   simultaneous `borrow_mut` make the program panic).
//! - Generics: `Cached<K>` is a structure parameterized by the type of its
//!   key, which serves several different caches.
//! - `match` with guards (`Target::DockTile(i) if …`) and nested patterns
//!   (`Target::Window(window, Part::Content)`).
//! - `pub(crate)`: visible in the whole crate, but not outside it.

use std::{cell::RefCell, time::Instant};

use smithay::{
    backend::renderer::element::memory::MemoryRenderBuffer,
    desktop::{Window, WindowSurfaceType},
    input::pointer::{Focus, GrabStartData as PointerGrabStartData, MotionEvent},
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
            shell::server::xdg_toplevel,
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{IsAlive, Logical, Point, Rectangle, Serial, SERIAL_COUNTER},
    wayland::{
        compositor::with_states,
        shell::{wlr_layer::Layer, xdg::XdgToplevelSurfaceData},
    },
};
use waystep_config::Launcher;

use crate::{
    grabs::{resize_grab::ResizeEdge, MoveSurfaceGrab, ResizeSurfaceGrab},
    Waystep,
};

/// A cached texture, together with the key that produced it.
///
/// Drawing a titlebar or a tile is expensive (software rendering): the image
/// is kept as long as its key (width, title, scale…) does not change. `K` is
/// a type parameter: each cache picks its own key.
pub struct Cached<K> {
    pub key: K,
    pub buffer: MemoryRenderBuffer,
    pub size: (u32, u32),
}

/// Key of the decoration cache: whatever changes the appearance.
#[derive(Debug, Clone, PartialEq)]
pub struct DecoKey {
    pub width: i32,
    pub title: String,
    pub focused: bool,
    pub scale: f64,
    /// Titlebar buttons hidden (`no-close-button`, `no-miniaturize-button`
    /// or `no-titlebar-buttons`): part of the cache key, so that toggling
    /// the attributes redraws the bar.
    pub hide_miniaturize: bool,
    pub hide_close: bool,
}

/// Data that Waystep attaches to each window.
///
/// Stored in the `Window`'s `user_data` (see [`window_data`]): this way it
/// follows the window everywhere, including on other workspaces or while it
/// is miniaturized, and disappears with it.
#[derive(Default)]
pub struct WindowData {
    /// Shaded: only the titlebar remains visible.
    pub shaded: bool,
    /// Unmanaged window (X11 menu…): no frame, no placement, no focus.
    pub unmanaged: bool,
    /// One entry per scale: a window straddling two screens with different
    /// scales does not redraw its titlebar on every frame.
    pub title_cache: Vec<Cached<DecoKey>>,
    /// Cached resizebar, key (width, scale).
    pub resize_cache: Vec<Cached<(i32, f64)>>,
    /// Maximized within the usable area of its output.
    pub maximized: bool,
    /// Fullscreen on this output (no decorations, above the dock).
    pub fullscreen: Option<smithay::output::Output>,
    /// Always on top (1), normal (0) or always below (-1).
    pub stacking: i8,
    /// Visible on all workspaces.
    pub omnipresent: bool,
    /// Snapped to a half or a quarter of its output's usable area.
    pub snap: Option<waystep_config::SnapZone>,
    /// Content geometry before maximization, snapping or fullscreen.
    pub restore: Option<Rectangle<i32, Logical>>,
    /// Maximized along one axis only (vertically or horizontally).
    pub axis_max: Option<crate::layout::MaxAxis>,
    /// No titlebar nor resizebar (application attribute, or window menu).
    pub no_titlebar: bool,
    /// Left out of the window list menu and of Alt-Tab.
    pub skip_window_list: bool,
    /// Titlebar buttons removed (application attributes `no-close-button`
    /// and `no-miniaturize-button`, both set from `no-titlebar-buttons`).
    /// The titlebar itself stays: clicks in the freed slots act as clicks
    /// on the title, exactly like Window Maker's NoCloseButton and
    /// NoTitlebarButtons attributes.
    pub no_close_button: bool,
    pub no_miniaturize_button: bool,
    /// Resizebar removed, titlebar kept (`no-resizebar`): the window keeps
    /// its frame, only the bottom strip vanishes.
    pub no_resizebar: bool,
    /// Left out of the Alt-Tab switcher, but kept in the window list
    /// (Window Maker's `SkipFocus`).
    pub skip_focus: bool,
    /// Maximize covers the whole output, ignoring the dock columns and the
    /// layer-shell bars (`full-maximize`).
    pub full_maximize: bool,
}

/// Waystep data of a window, created empty on first access.
///
/// The returned value is a *borrow* (`&`) tied to `window`: the compiler
/// forbids keeping it longer than the window itself. The `unwrap()` cannot
/// fail, since the previous line has just inserted the data if it was
/// missing.
pub fn window_data(window: &Window) -> &RefCell<WindowData> {
    window
        .user_data()
        .insert_if_missing(|| RefCell::new(WindowData::default()));
    window.user_data().get::<RefCell<WindowData>>().unwrap()
}

/// Main surface of a window (Wayland, or X11 once associated).
pub fn toplevel_surface(window: &Window) -> Option<WlSurface> {
    smithay::wayland::seat::WaylandFocus::wl_surface(window).map(|s| s.into_owned())
}

/// Politely asks a window to close.
pub fn close_window(window: &Window) {
    if let Some(t) = window.toplevel() {
        t.send_close();
    } else if let Some(x) = window.x11_surface() {
        let _ = x.close();
    }
}

/// Keyboard target for a window.
pub fn focus_target(window: &Window) -> Option<crate::focus::FocusTarget> {
    match window.x11_surface() {
        Some(x) => Some(crate::focus::FocusTarget::X11(x.clone())),
        None => toplevel_surface(window).map(crate::focus::FocusTarget::Surface),
    }
}

/// Is this window the keyboard target?
pub fn is_focus_of(window: &Window, focus: &crate::focus::FocusTarget) -> bool {
    match focus {
        crate::focus::FocusTarget::X11(x) => window.x11_surface() == Some(x),
        crate::focus::FocusTarget::Surface(s) => toplevel_surface(window).as_ref() == Some(s),
    }
}

/// Title and app_id of a window.
///
/// For an X11 window, the app_id is the WM_CLASS class. For a Wayland
/// window, title and app_id are read from the surface data, kept behind a
/// `Mutex` by Smithay (`lock()`). Empty values if unknown.
pub fn title_and_app_id(window: &Window) -> (String, String) {
    if let Some(x) = window.x11_surface() {
        return (x.title(), x.class());
    }
    let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else {
        return (String::new(), String::new());
    };
    with_states(&surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .map(|d| {
                let d = d.lock().unwrap();
                (
                    d.title.clone().unwrap_or_default(),
                    d.app_id.clone().unwrap_or_default(),
                )
            })
            .unwrap_or_default()
    })
}

/// Does the window use the decorations drawn by Waystep?
///
/// For a Wayland window, this is the mode negotiated through the
/// xdg-decoration protocol (`handlers/protocols.rs`); for an X11 window, it
/// is deduced from its properties.
pub fn has_ssd(window: &Window) -> bool {
    if let Some(x) = window.x11_surface() {
        // X11 window: decorated by Waystep except menus and windows that
        // decorate themselves (Motif hints).
        return !x.is_override_redirect()
            && !x.is_decorated()
            && !window_data(window).borrow().unmanaged;
    }
    window
        .toplevel()
        .is_some_and(|t| t.current_state().decoration_mode == Some(DecorationMode::ServerSide))
}

/// Part of a window under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Content,
    Title,
    Miniaturize,
    Close,
    Resize(ResizeEdge),
}

/// What lies under the pointer, from front to back.
///
/// A Rust `enum` is a sum type: each variant can carry its own data (an
/// index, a window, a window part…). Code receiving it must handle each case
/// through a `match`.
#[derive(Debug, Clone)]
pub enum Target {
    /// Open Waystep menu.
    Menu(crate::menu::MenuHit),
    /// Dock tile `i` (header, Clip or launcher).
    DockTile(usize),
    /// Dock-app `j` (tile `dock.len() + j`).
    DockApp(usize),
    /// Icon of miniaturized window `i`.
    AppIcon(usize),
    /// Appicon of running application `j`.
    App(usize),
    /// Icon `k` of a row (Clip, open drawer).
    Row(crate::rows::Row, usize),
    /// Persistent desktop icon `i` (launcher dropped on the desktop).
    DesktopIcon(usize),
    /// A window and the part that was hit (content, title, button, edge).
    Window(Window, Part),
    /// Layer-shell surface (bar, wallpaper, launcher…).
    Layer(crate::handlers::layer_shell::PlacedLayer),
    /// The bare desktop.
    Background,
}

/// Target of a double-click in progress.
///
/// Distinct from [`Target`] because two clicks must be comparable
/// (`PartialEq`): a titlebar is recognized by its surface, an application
/// appicon by its identifier, which is more stable than an index.
#[derive(Debug, Clone, PartialEq)]
pub enum ClickTarget {
    Title(WlSurface),
    DockTile(usize),
    AppIcon(usize),
    App(String),
    Row(crate::rows::Row, usize),
    /// Persistent desktop icon (compared by rank: the list only changes
    /// when a drag ends, never between two clicks).
    Desktop(usize),
    Clip,
}

/// Dock tile: the header (logo), the Clip, then the launchers.
pub struct DockTile {
    /// Program launched by the tile; `None` for the header and the Clip.
    pub launcher: Option<Launcher>,
    /// The Clip: current workspace and arrows to the neighbouring workspaces.
    pub clip: bool,
    /// Key: (scale, workspace shown by the Clip).
    pub cache: Option<Cached<(f64, usize)>>,
}

/// Miniaturized window, represented by an appicon at the bottom of the screen.
pub struct Miniaturized {
    pub window: Window,
    /// Position of the window before miniaturization, reused on restoration.
    pub location: Point<i32, Logical>,
    pub cache: Option<Cached<f64>>,
}

/// Rectangles of a window's frame, in global logical coordinates.
///
/// *Logical*: units independent of the screen density; they are multiplied
/// by the output's scale to get physical pixels. The titlebar is above the
/// content, the resizebar below.
/// Width (logical points) of the invisible resize strips along the sides
/// of a decorated window.
pub const SIDE_STRIP: i32 = 6;

/// The side strip of `frame` under `pos`, if any: left or right edge, or
/// the bottom corner when the pointer is level with the resize bar.
pub fn side_edge(frame: &Frame, pos: Point<f64, Logical>) -> Option<ResizeEdge> {
    let top = frame.title.loc.y;
    let bottom = frame.resize.loc.y + frame.resize.size.h;
    let left = frame.title.loc.x;
    let right = frame.title.loc.x + frame.title.size.w;
    let (x, y) = (pos.x, pos.y);
    if y < top as f64 || y >= bottom as f64 {
        return None;
    }
    let in_bar = y >= frame.resize.loc.y as f64;
    if x >= (left - SIDE_STRIP) as f64 && x < left as f64 {
        Some(if in_bar {
            ResizeEdge::BOTTOM_LEFT
        } else {
            ResizeEdge::LEFT
        })
    } else if x >= right as f64 && x < (right + SIDE_STRIP) as f64 {
        Some(if in_bar {
            ResizeEdge::BOTTOM_RIGHT
        } else {
            ResizeEdge::RIGHT
        })
    } else {
        None
    }
}

/// Edges to resize from with Alt + right drag: the corner of `rect` nearest
/// to `pos` (the quarter of the window the pointer is in).
pub fn nearest_corner(rect: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> ResizeEdge {
    let mid_x = rect.loc.x as f64 + rect.size.w as f64 / 2.0;
    let mid_y = rect.loc.y as f64 + rect.size.h as f64 / 2.0;
    match (pos.x < mid_x, pos.y < mid_y) {
        (true, true) => ResizeEdge::TOP_LEFT,
        (false, true) => ResizeEdge::TOP_RIGHT,
        (true, false) => ResizeEdge::BOTTOM_LEFT,
        (false, false) => ResizeEdge::BOTTOM_RIGHT,
    }
}

pub struct Frame {
    pub content: Rectangle<i32, Logical>,
    pub title: Rectangle<i32, Logical>,
    pub resize: Rectangle<i32, Logical>,
}

/// Changes the "activated" state of a window and tells the client, except
/// before its first configure (sent on its first commit).
pub(crate) fn set_activated(window: &Window, active: bool) {
    if !window.alive() {
        return;
    }
    window.set_activated(active);
    if let Some(t) = window.toplevel() {
        if t.is_initial_configure_sent() {
            t.send_pending_configure();
        }
    }
}

/// Position (relative to the output) of dock tile `i`.
///
/// Tiles fill a column on the right edge, top to bottom; once the height is
/// full, the next column opens to the left. The `.max(1)` avoids a division
/// by zero on a screen shorter than a tile. Free function (no `self`) so it
/// can be tested on its own.
pub fn dock_slot(i: usize, tile: i32, out_w: i32, out_h: i32) -> (i32, i32) {
    let per_column = (out_h / tile).max(1) as usize;
    let (column, row) = (i / per_column, i % per_column);
    (out_w - tile * (column as i32 + 1), tile * row as i32)
}

// `Waystep` methods specific to windows and the dock. This `impl` block
// complements the one in `state.rs`: a type can have several `impl` blocks.
impl Waystep {
    /// Initial dock tiles: the header (logo), the Clip, then one launcher per
    /// configuration entry. Called by `Waystep::new`.
    pub fn build_dock(launchers: &[Launcher]) -> Vec<DockTile> {
        [false, true]
            .into_iter()
            .map(|clip| DockTile {
                launcher: None,
                clip,
                cache: None,
            })
            .chain(launchers.iter().map(|l| DockTile {
                launcher: Some(l.clone()),
                clip: false,
                cache: None,
            }))
            .collect()
    }

    /// Geometry of the primary output (the first one of the space).
    pub fn primary_output_geometry(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.space.output_geometry(output)
    }

    /// Area of the dock and appicons: the primary output minus the exclusive
    /// zones of the layer-shell bars.
    pub fn dock_zone(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.non_exclusive_zone(output)
    }

    /// Side of a dock tile in logical units, rounded from the theme.
    /// `pub(crate)`: the desktop-icon helpers of `dock.rs` need it too.
    pub(crate) fn tile_size(&self) -> i32 {
        self.theme.tile_size.round() as i32
    }

    /// Rectangle of dock tile `i`: a column on the right edge, from the top;
    /// when the screen is full, a new column opens to the left.
    pub fn dock_tile_rect(&self, i: usize) -> Option<Rectangle<i32, Logical>> {
        let out = self.dock_zone()?;
        let (x, y) = dock_slot(i, self.tile_size(), out.size.w, out.size.h);
        let s = self.tile_size();
        Some(Rectangle::new(
            (out.loc.x + x, out.loc.y + y).into(),
            (s, s).into(),
        ))
    }

    /// Rectangle around every dock tile (logo, Clip, launchers,
    /// dock-apps), over several columns if the dock has some.
    pub fn dock_region(&self) -> Option<Rectangle<i32, Logical>> {
        let count = self.dock.len() + self.dockapps.len();
        (0..count)
            .filter_map(|i| self.dock_tile_rect(i))
            .reduce(|a, b| a.merge(b))
    }

    /// Displayed window whose main surface is `surface`.
    pub fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .find(|w| toplevel_surface(w).as_ref() == Some(surface))
            .cloned()
    }

    /// Recomputes the surface under the pointer without any mouse motion
    /// (after a window is opened, closed or moved).
    ///
    /// We simulate an in-place motion: Smithay compares the new surface with
    /// the old one and sends the clients the pointer enter and leave events.
    /// Nothing is done during a grab, which alone decides the pointer focus.
    pub fn refresh_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pointer.is_grabbed() {
            return;
        }
        let location = pointer.current_location();
        let under = self.surface_under(location);
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: self.start_time.elapsed().as_millis() as u32,
            },
        );
        pointer.frame(self);
    }

    /// Rectangle of appicon `i` (row at the bottom left).
    /// Rectangle of the icon of miniaturized window `i` (after the
    /// application appicons).
    pub fn appicon_rect(&self, i: usize) -> Option<Rectangle<i32, Logical>> {
        self.icon_slot_rect(self.app_icons.len() + i)
    }

    /// Slot `k` of the icon row at the bottom left.
    pub fn icon_slot_rect(&self, k: usize) -> Option<Rectangle<i32, Logical>> {
        let out = self.dock_zone()?;
        let s = self.tile_size();
        Some(Rectangle::new(
            (out.loc.x + s * k as i32, out.loc.y + out.size.h - s).into(),
            (s, s).into(),
        ))
    }

    /// Persistent desktop icons of the displayed workspace.
    pub fn desktop_icons(&self) -> &[crate::workspace::DesktopIconState] {
        self.workspaces
            .get(self.current_workspace)
            .map(|w| w.icons.as_slice())
            .unwrap_or_default()
    }

    /// Rectangle of desktop icon `i` (one tile, wherever the user left it).
    pub fn desktop_icon_rect(&self, i: usize) -> Option<Rectangle<i32, Logical>> {
        let s = self.tile_size();
        let at = self.desktop_icons().get(i)?.at;
        Some(Rectangle::new(at, (s, s).into()))
    }

    /// Frame of a window decorated by Waystep. `None` if the window is not in
    /// the space (other workspace, miniaturized).
    ///
    /// The heights come from [`Self::decoration_heights`], so a window with
    /// the `no-resizebar` attribute gets an empty resize rectangle: nothing
    /// to hit, nothing to draw.
    pub fn frame(&self, window: &Window) -> Option<Frame> {
        let loc = self.space.element_location(window)?;
        let size = window.geometry().size;
        let (th, rh) = self.decoration_heights(window);
        Some(Frame {
            content: Rectangle::new(loc, size),
            title: Rectangle::new((loc.x, loc.y - th).into(), (size.w, th).into()),
            resize: Rectangle::new((loc.x, loc.y + size.h).into(), (size.w, rh).into()),
        })
    }

    /// What lies at position `pos` (logical, global).
    ///
    /// The order of the tests reproduces the display order of `render.rs`:
    /// the first element hit, starting from the front, wins. Windows are
    /// split into two groups: those drawn in front of the dock (a fullscreen
    /// window and those opened above it) and the others.
    pub fn target_at(&self, pos: Point<f64, Logical>) -> Target {
        // Small local closures: `contains` tests a rectangle, `layer` looks
        // for a layer-shell surface of a given level. They capture `pos` and
        // `self` by borrow. `rev()` puts the topmost window first.
        let contains = |r: Rectangle<i32, Logical>| r.to_f64().contains(pos);
        let windows: Vec<&Window> = self.space.elements().rev().collect();
        let (above, below) = windows.split_at(self.windows_above_dock());
        let layer = |level| self.layer_at(pos, level).map(Target::Layer);

        if let Some(hit) = self.menu_at(pos) {
            return Target::Menu(hit);
        }
        // From front to back: Waystep menus, overlay surfaces, fullscreen
        // windows (and those opened above them), top surfaces, dock,
        // appicons, windows, bottom and background surfaces.
        if let Some(target) = layer(Layer::Overlay) {
            return target;
        }
        for window in above {
            if let Some(target) = self.window_target_at(window, pos) {
                return target;
            }
        }
        if let Some(target) = layer(Layer::Top) {
            return target;
        }
        // Waystep elements: dock tiles, dock-apps (tiles that follow the
        // launchers), Clip and drawer rows, application appicons, then icons
        // of miniaturized windows.
        for i in 0..self.dock.len() {
            if self.dock_tile_rect(i).is_some_and(contains) {
                return Target::DockTile(i);
            }
        }
        for j in 0..self.dockapps.len() {
            if self
                .dock_tile_rect(self.dock.len() + j)
                .is_some_and(contains)
            {
                return Target::DockApp(j);
            }
        }
        if let Some((row, k)) = self.row_item_at(pos) {
            return Target::Row(row, k);
        }
        for j in 0..self.app_icons.len() {
            if self.app_icon_rect(j).is_some_and(contains) {
                return Target::App(j);
            }
        }
        for i in 0..self.miniaturized.len() {
            if self.appicon_rect(i).is_some_and(contains) {
                return Target::AppIcon(i);
            }
        }
        // Finally the ordinary windows, then the background (layer-shell or bare desktop).
        for window in below {
            if let Some(target) = self.window_target_at(window, pos) {
                return target;
            }
        }
        // Persistent desktop icons: under the windows (they sit on the
        // desktop), above the background surfaces (a wallpaper must not
        // hide them). Same order here as in `render.rs`.
        for i in 0..self.desktop_icons().len() {
            if self.desktop_icon_rect(i).is_some_and(contains) {
                return Target::DesktopIcon(i);
            }
        }
        layer(Layer::Bottom)
            .or_else(|| layer(Layer::Background))
            .unwrap_or(Target::Background)
    }

    /// Part of `window` under `pos`, if it is there.
    ///
    /// The content (client surfaces, popups included) is tested first, unless
    /// the window is shaded; then the titlebar (miniaturize button, close
    /// button, or title); then the resizebar, split into left corner, right
    /// corner and middle.
    fn window_target_at(&self, window: &Window, pos: Point<f64, Logical>) -> Option<Target> {
        // `geometry().loc` is the offset of the visible part inside the
        // surface (shadows drawn by the client): we subtract it to get the
        // origin of the surface itself.
        let contains = |r: Rectangle<i32, Logical>| r.to_f64().contains(pos);
        let shaded = window_data(window).borrow().shaded;
        let loc = self.space.element_location(window)?;
        let render_loc = loc - window.geometry().loc;
        if !shaded
            && window
                .surface_under(pos - render_loc.to_f64(), WindowSurfaceType::ALL)
                .is_some()
        {
            return Some(Target::Window(window.clone(), Part::Content));
        }
        if !self.decorated(window) {
            return None;
        }
        let frame = self.frame(window)?;
        let (no_close, no_miniaturize, no_resizebar) = {
            let data = window_data(window).borrow();
            (
                data.no_close_button,
                data.no_miniaturize_button,
                data.no_resizebar,
            )
        };
        if contains(frame.title) {
            let local = pos - frame.title.loc.to_f64();
            let layout = self.theme.titlebar_layout(frame.title.size.w as f64);
            // A hidden button behaves like the rest of the titlebar: a
            // double click shades the window, holding moves it.
            let part = if layout.miniaturize.contains(local.x, local.y) && !no_miniaturize {
                Part::Miniaturize
            } else if layout.close.contains(local.x, local.y) && !no_close {
                Part::Close
            } else {
                Part::Title
            };
            return Some(Target::Window(window.clone(), part));
        }
        // `frame.resize` already has a height of zero when the resizebar is
        // removed (see `decoration_heights`); `no_resizebar` just makes the
        // intent explicit here.
        if !shaded && !no_resizebar && contains(frame.resize) {
            let local = pos - frame.resize.loc.to_f64();
            let layout = self.theme.resizebar_layout(frame.resize.size.w as f64);
            let edge = if layout.left.contains(local.x, local.y) {
                ResizeEdge::BOTTOM_LEFT
            } else if layout.right.contains(local.x, local.y) {
                ResizeEdge::BOTTOM_RIGHT
            } else {
                ResizeEdge::BOTTOM
            };
            return Some(Target::Window(window.clone(), Part::Resize(edge)));
        }
        // Side strips (`side-resize`, on by default): just outside the
        // left and right edges of the frame, from the top of the title bar
        // to the bottom of the resize bar. Window Maker has none; they make
        // a width change possible without aiming at the bottom corners.
        if !shaded && self.config.side_resize {
            if let Some(edge) = side_edge(&frame, pos) {
                return Some(Target::Window(window.clone(), Part::Resize(edge)));
            }
        }
        None
    }

    /// Client surface under the pointer (none if the pointer is over a
    /// Waystep element: frame, dock, appicon).
    ///
    /// Returns the surface and the position of its origin, in global
    /// coordinates: Smithay derives from it the local position to send to the
    /// client. The `.into()` converts the `WlSurface` into a `FocusTarget`
    /// (`focus.rs`).
    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(crate::focus::FocusTarget, Point<f64, Logical>)> {
        self.wl_surface_under(pos).map(|(s, p)| (s.into(), p))
    }

    /// Variant that returns the raw `WlSurface`. Locked session: only the
    /// lock surface counts. Otherwise, the target is a window's content, a
    /// dock-app (its surface sits in its tile) or a layer-shell surface.
    fn wl_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.is_locked() {
            return self.lock_surface_under(pos);
        }
        let window = match self.target_at(pos) {
            Target::Window(window, Part::Content) => window,
            Target::DockApp(j) => {
                let rect = self.dock_tile_rect(self.dock.len() + j)?;
                return Some((self.dockapps[j].surface()?, rect.loc.to_f64()));
            }
            Target::Layer(placed) => {
                let loc = placed.geometry.loc;
                return placed
                    .layer
                    .surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + loc).to_f64()));
            }
            _ => return None,
        };
        let render_loc = self.space.element_location(&window)? - window.geometry().loc;
        window
            .surface_under(pos - render_loc.to_f64(), WindowSurfaceType::ALL)
            .map(|(s, p)| (s, (p + render_loc).to_f64()))
    }

    /// Gives focus to a window (or to nobody), raises it and updates the
    /// "activated" state of all windows.
    pub fn focus_window(&mut self, window: Option<&Window>, serial: Serial) {
        self.set_focus(window, serial, true);
    }

    /// Gives focus, raising the window if `raise` is set (focus follows mouse
    /// leaves it where it is).
    pub fn set_focus(&mut self, window: Option<&Window>, serial: Serial, raise: bool) {
        // Step 1: raise (then put the layers back in order), and send the
        // "activated" state to each window (the client changes the look of
        // its decorations). `if let (Some(w), true) = …` filters two
        // conditions at once with a pattern on a pair.
        if let (Some(w), true) = (window, raise) {
            self.space.raise_element(w, true);
            self.restack();
        }
        for w in self.space.elements() {
            set_activated(w, Some(w) == window);
        }
        // Step 2: keyboard focus, which may go somewhere other than the window.
        let focused = window.and_then(focus_target);
        // An "exclusive" layer-shell surface (launcher…) keeps the keyboard;
        // locked session: it stays on the lock surface.
        let keyboard_target = if self.is_locked() {
            self.lock
                .surfaces
                .first()
                .map(|(_, s)| s.wl_surface().clone().into())
        } else {
            self.exclusive_keyboard_layer().map(Into::into).or(focused)
        };
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, keyboard_target, serial);
        }
    }

    /// Puts the stacking back in order: "always below" windows, then normal
    /// ones, then "always on top", keeping the order within each layer.
    ///
    /// Called after each raise. If the order is already correct
    /// (`windows(2)` walks the pairs of neighbours), nothing is done.
    /// Otherwise the *stable* sort keeps the relative order within a layer,
    /// then each window is raised in that order: the last one ends on top.
    pub fn restack(&mut self) {
        let order: Vec<Window> = self.space.elements().cloned().collect();
        let layer = |w: &Window| window_data(w).borrow().stacking;
        if order.windows(2).all(|p| layer(&p[0]) <= layer(&p[1])) {
            return;
        }
        let mut sorted = order;
        sorted.sort_by_key(|w| layer(w));
        for w in &sorted {
            self.space.raise_element(w, false);
        }
    }

    /// Window that currently has the keyboard focus.
    pub fn focused_window(&self) -> Option<Window> {
        let focus = self.seat.get_keyboard()?.current_focus()?;
        self.space
            .elements()
            .find(|w| is_focus_of(w, &focus))
            .cloned()
    }

    /// Shades or unshades a window (double-click on the title). No effect on
    /// an undecorated, maximized or snapped window.
    pub fn toggle_shade(&mut self, window: &Window) {
        // Separate block: the read borrow `data` must be released (at the end
        // of the block) before the write borrow that follows, otherwise
        // `RefCell` would panic.
        {
            let data = window_data(window).borrow();
            if !self.decorated(window)
                || data.maximized
                || data.snap.is_some()
                || data.axis_max.is_some()
            {
                return;
            }
        }
        let mut data = window_data(window).borrow_mut();
        data.shaded = !data.shaded;
        let shaded = data.shaded;
        drop(data);
        // Event for the sound daemon (wssound).
        crate::ipc::emit(if shaded {
            "window-shade"
        } else {
            "window-unshade"
        });
    }

    /// A fullscreen window does not move. A maximized or snapped window being
    /// resized leaves that state while keeping its size; one being moved
    /// leaves it at the first motion (see the grab).
    pub fn can_move_or_resize(&mut self, window: &Window, moving: bool) -> bool {
        if window_data(window).borrow().fullscreen.is_some() {
            return false;
        }
        if !moving {
            self.drop_imposed(window);
        }
        true
    }

    /// Miniaturizes a window: it leaves the space without being closed (it is
    /// only deactivated) and an icon appears at the bottom of the screen. If
    /// it had the focus, the focus passes to the topmost window.
    pub fn miniaturize(&mut self, window: &Window, serial: Serial) {
        let Some(location) = self.space.element_location(window) else {
            return;
        };
        let was_focused = self.focused_window().as_ref() == Some(window);
        self.space.unmap_elem(window);
        set_activated(window, false);
        self.miniaturized.push(Miniaturized {
            window: window.clone(),
            location,
            cache: None,
        });
        if was_focused {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), serial);
        }
        self.refresh_pointer_focus();
        // Event for the sound daemon (wssound).
        crate::ipc::emit("iconify");
    }

    /// Restores miniaturized window `index` to its original position and
    /// gives it the focus. An out-of-range index is ignored.
    pub fn restore(&mut self, index: usize, serial: Serial) {
        if index >= self.miniaturized.len() {
            return;
        }
        let m = self.miniaturized.remove(index);
        self.space.map_element(m.window.clone(), m.location, true);
        self.focus_window(Some(&m.window), serial);
        // Event for the sound daemon (wssound).
        crate::ipc::emit("deiconify");
    }

    /// Removes the appicons of closed windows and the dock-apps whose surface
    /// has disappeared (as well as closed hidden windows). `retain` keeps the
    /// elements for which the closure returns `true`.
    pub fn prune_miniaturized(&mut self) {
        self.miniaturized.retain(|m| m.window.alive());
        self.hidden.retain(|h| h.window.alive());
        self.dockapps.retain(|d| d.alive());
    }

    /// True if this click completes a double-click on the same target.
    ///
    /// A recognized double-click resets the memory: a quick third click
    /// starts a new double-click instead of counting a second one. `matches!`
    /// is a macro that tests a pattern (with an `if` guard) and returns a
    /// boolean.
    fn is_double_click(&mut self, target: ClickTarget) -> bool {
        let now = Instant::now();
        // Longest interval between the two clicks: `double-click-delay`.
        let limit = u128::from(self.config.double_click_delay);
        let double = matches!(&self.last_click,
            Some((t, prev)) if *prev == target && now.duration_since(*t).as_millis() <= limit);
        self.last_click = if double { None } else { Some((now, target)) };
        double
    }

    /// Handles a left click on a Waystep element. Returns `true` if the click
    /// was consumed (it must not reach a client).
    ///
    /// Called by `input.rs` when the left button is pressed. Depending on the
    /// target:
    /// - Clip: workspace-switch arrows, double-click to collapse;
    /// - dock tile, row, appicon: double-click to activate, otherwise start
    ///   of a drag (reorder, dock, remove);
    /// - window: focus; on the frame, a button or the start of a move or a
    ///   resize; the content leaves the click to the client;
    /// - layer-shell or desktop: keyboard focus, click passed through.
    pub fn handle_left_press(
        &mut self,
        pos: Point<f64, Logical>,
        button: u32,
        serial: Serial,
    ) -> bool {
        match self.target_at(pos) {
            Target::DockTile(i) if self.dock.get(i).is_some_and(|t| t.clip) => {
                if let Some(rect) = self.dock_tile_rect(i) {
                    let local = pos - rect.loc.to_f64();
                    match waystep_render::clip_part(local.x, local.y, rect.size.w as f64) {
                        waystep_render::ClipPart::Next => self.switch_workspace_relative(1),
                        waystep_render::ClipPart::Previous => self.switch_workspace_relative(-1),
                        // Double-click: the Clip collapses or expands its icons.
                        waystep_render::ClipPart::Body => {
                            if self.is_double_click(ClickTarget::Clip) {
                                self.toggle_clip_collapsed();
                            }
                        }
                    }
                }
                true
            }
            Target::DockTile(i) => {
                if self.is_double_click(ClickTarget::DockTile(i)) {
                    self.activate_tile(i);
                } else if i >= crate::dock::FIRST_LAUNCHER {
                    // Drag: reorder, or remove by dropping outside the dock.
                    if let Some(rect) = self.dock_tile_rect(i) {
                        let source = crate::dock::DragSource::Tile(i);
                        self.start_dock_drag(source, rect, pos, button, serial);
                    }
                }
                true
            }
            Target::DockApp(_) | Target::Menu(_) => false,
            Target::Row(row, k) => {
                if self.is_double_click(ClickTarget::Row(row, k)) {
                    self.activate_row_item(row, k);
                } else if let Some(rect) = self.row_rect(row, k) {
                    let source = crate::dock::DragSource::Row(row, k);
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::App(j) => {
                let Some(id) = self.app_icons.get(j).map(|a| a.id.clone()) else {
                    return true;
                };
                if self.is_double_click(ClickTarget::App(id.clone())) {
                    self.raise_app(&id);
                } else if let (Some(rect), Some(w)) = (
                    self.app_icon_rect(j),
                    self.app_windows(&id).first().cloned(),
                ) {
                    // Dragged onto the dock: the application gets docked there.
                    let source = crate::dock::DragSource::AppIcon(w);
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::AppIcon(i) => {
                if self.is_double_click(ClickTarget::AppIcon(i)) {
                    self.restore(i, serial);
                } else if let (Some(rect), Some(m)) =
                    (self.appicon_rect(i), self.miniaturized.get(i))
                {
                    // Dragged onto the dock: the application gets docked there.
                    let source = crate::dock::DragSource::AppIcon(m.window.clone());
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::DesktopIcon(i) => {
                if self.is_double_click(ClickTarget::Desktop(i)) {
                    if let Some(icon) = self.desktop_icons().get(i) {
                        crate::spawn(&icon.launcher.command);
                    }
                } else if let Some(rect) = self.desktop_icon_rect(i) {
                    // Dragged: move on the desktop, or drop onto the dock
                    // or a row (the drop decides, `finish_dock_drag`).
                    let source = crate::dock::DragSource::Desktop(i);
                    self.start_dock_drag(source, rect, pos, button, serial);
                }
                true
            }
            Target::Window(window, Part::Content) => {
                self.focus_window(Some(&window), serial);
                false
            }
            Target::Window(window, part) => {
                self.focus_window(Some(&window), serial);
                match part {
                    Part::Close => close_window(&window),
                    Part::Miniaturize => self.miniaturize(&window, serial),
                    Part::Title => {
                        let surface = toplevel_surface(&window);
                        if surface.is_some_and(|s| self.is_double_click(ClickTarget::Title(s))) {
                            self.toggle_shade(&window);
                        } else {
                            self.start_move(window, pos, button, serial);
                        }
                    }
                    Part::Resize(edges) => self.start_resize(window, edges, pos, button, serial),
                    // Already handled by the previous arm of the `match`.
                    Part::Content => unreachable!(),
                }
                true
            }
            Target::Layer(placed) => {
                if placed.layer.can_receive_keyboard_focus() {
                    if let Some(keyboard) = self.seat.get_keyboard() {
                        keyboard.set_focus(
                            self,
                            Some(placed.layer.wl_surface().clone().into()),
                            serial,
                        );
                    }
                } else if placed.layer.layer() == Layer::Background {
                    // A wallpaper behaves like the desktop.
                    self.focus_window(None, serial);
                }
                false
            }
            Target::Background => {
                self.focus_window(None, serial);
                false
            }
        }
    }

    /// Starts a mouse move: a `MoveSurfaceGrab` takes the pointer until
    /// `button` is released. `Focus::Clear` removes the pointer focus from
    /// the clients during the grab.
    pub fn start_move(
        &mut self,
        window: Window,
        pos: Point<f64, Logical>,
        button: u32,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !self.can_move_or_resize(&window, true) {
            return;
        }
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };
        let grab = MoveSurfaceGrab::new(
            PointerGrabStartData {
                focus: None,
                button,
                location: pos,
            },
            window,
            initial_window_location,
        );
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    /// Starts a mouse resize from edge `edges`. The client is notified
    /// through the `Resizing` state (it may lighten its rendering), then a
    /// `ResizeSurfaceGrab` takes the pointer until release. An X11 window has
    /// no `xdg_toplevel`: the grab resizes it directly in `motion` (immediate
    /// configure) — the `Resizing` state is only set for a Wayland window.
    pub fn start_resize(
        &mut self,
        window: Window,
        edges: ResizeEdge,
        pos: Point<f64, Logical>,
        button: u32,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let toplevel = window.toplevel().cloned();
        if toplevel.is_none() && window.x11_surface().is_none() {
            return;
        }
        if !self.can_move_or_resize(&window, false) {
            return;
        }
        let Some(loc) = self.space.element_location(&window) else {
            return;
        };
        let size = window.geometry().size;
        if let Some(toplevel) = &toplevel {
            toplevel.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Resizing);
            });
            toplevel.send_pending_configure();
        }
        let grab = ResizeSurfaceGrab::start(
            PointerGrabStartData {
                focus: None,
                button,
                location: pos,
            },
            window,
            edges,
            Rectangle::new(loc, size),
        );
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }
}

// Unit tests. `#[cfg(test)]`: this module is only compiled for `cargo test`.
// `use super::…` imports from the parent module. Here we check the layout of
// the dock tiles in columns.
#[cfg(test)]
mod tests {
    use super::dock_slot;
    use super::{nearest_corner, side_edge, Frame, ResizeEdge, SIDE_STRIP};
    use smithay::utils::Rectangle;

    /// Window at (100, 100), 200 wide: title 22 high, content 150, bottom bar 8.
    fn frame() -> Frame {
        Frame {
            title: Rectangle::new((100, 100).into(), (200, 22).into()),
            content: Rectangle::new((100, 122).into(), (200, 150).into()),
            resize: Rectangle::new((100, 272).into(), (200, 8).into()),
        }
    }

    /// The strips lie just outside the left and right edges, from the top
    /// of the title to the bottom of the resize bar; level with the bar
    /// they resize from the corner.
    #[test]
    fn side_strips() {
        let f = frame();
        assert_eq!(side_edge(&f, (98.0, 150.0).into()), Some(ResizeEdge::LEFT));
        assert_eq!(
            side_edge(&f, (301.0, 105.0).into()),
            Some(ResizeEdge::RIGHT)
        );
        assert_eq!(
            side_edge(&f, (302.0, 275.0).into()),
            Some(ResizeEdge::BOTTOM_RIGHT)
        );
        assert_eq!(
            side_edge(&f, (95.0, 275.0).into()),
            Some(ResizeEdge::BOTTOM_LEFT)
        );
        // Too far out, inside the window, above or below the frame: none.
        let far = (300 + SIDE_STRIP) as f64 + 1.0;
        assert_eq!(side_edge(&f, (far, 150.0).into()), None);
        assert_eq!(side_edge(&f, (150.0, 150.0).into()), None);
        assert_eq!(side_edge(&f, (98.0, 99.0).into()), None);
        assert_eq!(side_edge(&f, (98.0, 280.0).into()), None);
    }

    /// Alt + right drag resizes from the corner of the quarter under the
    /// pointer.
    #[test]
    fn nearest_corners() {
        let r = Rectangle::new((0, 0).into(), (200, 100).into());
        assert_eq!(nearest_corner(r, (10.0, 10.0).into()), ResizeEdge::TOP_LEFT);
        assert_eq!(
            nearest_corner(r, (190.0, 10.0).into()),
            ResizeEdge::TOP_RIGHT
        );
        assert_eq!(
            nearest_corner(r, (10.0, 90.0).into()),
            ResizeEdge::BOTTOM_LEFT
        );
        assert_eq!(
            nearest_corner(r, (190.0, 90.0).into()),
            ResizeEdge::BOTTOM_RIGHT
        );
    }

    /// The dock moves on to a new column, to the left, when the previous one
    /// is full.
    #[test]
    fn dock_wraps_into_new_columns() {
        // 1280×400 pt screen (e.g. 800 px tall at 2×): 6 tiles per column.
        assert_eq!(dock_slot(0, 64, 1280, 400), (1216, 0));
        assert_eq!(dock_slot(5, 64, 1280, 400), (1216, 320));
        assert_eq!(dock_slot(6, 64, 1280, 400), (1152, 0));
        assert_eq!(dock_slot(13, 64, 1280, 400), (1088, 64));
        // Screen smaller than a tile: one tile per column, no division by zero.
        assert_eq!(dock_slot(2, 64, 300, 40), (300 - 192, 0));
    }
}
