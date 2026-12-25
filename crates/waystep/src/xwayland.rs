// SPDX-License-Identifier: GPL-3.0-or-later
//! XWayland: X11 applications, managed like Wayland windows (frame,
//! placement, focus, workspaces…), and a bridge for the original Window
//! Maker dock-apps: their icon window takes a dock tile.
//!
//! # Place in the whole
//!
//! **XWayland** is an X11 server that itself runs as a Wayland client of
//! Waystep: old X11 applications connect to it as they would to an ordinary
//! X server, and each of their windows becomes a Wayland surface that
//! Waystep displays. To decide where and how those windows appear, Waystep
//! also acts as the **X11 window manager (WM)**: that is Smithay's `X11Wm`,
//! which receives X11 requests (map, move, maximize…) and forwards them to
//! the methods of the `XwmHandler` trait implemented here.
//!
//! Once wrapped in a `smithay::desktop::Window`, an X11 window is handled by
//! the rest of the compositor (`layout.rs`, `focus.rs`, `workspace.rs`,
//! `render.rs`) like a Wayland window. Window Maker's X11 dock-apps
//! (wmclock, wmcpu…) are the exception: they go into `self.dockapps`, like
//! the native dock-apps of `dockapp.rs`, and occupy a dock tile.
//!
//! # Notions met here
//!
//! - **"override-redirect" window**: an X11 window the WM must not manage
//!   (drop-down menus, tooltips); it positions itself.
//! - **WM_HINTS**: an X11 property in which an application states, among
//!   other things, its initial state and its "icon window". Window Maker
//!   dock-apps start in the "withdrawn" state (invisible) with an icon
//!   window that the dock displays.
//! - **serial**: an increasing number Wayland attaches to input and focus
//!   events; `SERIAL_COUNTER.next_serial()` provides a new one.
//! - **pointer grab**: during a move or a resize, the pointer is "grabbed"
//!   by an operation; a second one is not started (`is_grabbed`).
//! - Rust: `impl Trait for Type` (Waystep implements `XwmHandler`),
//!   `Option` and `?` in a function that returns `Option`, `matches!` with a
//!   guard, `retain` (filter a `Vec` in place), `#[derive(Default)]`.

use std::{process::Stdio, time::Duration};

use smithay::{
    delegate_xwayland_shell,
    desktop::Window,
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::selection::SelectionTarget,
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        xwm::{Reorder, ResizeEdge as X11ResizeEdge, WmWindowProperty, XwmId},
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
    },
};

use crate::{
    dockapp::{DockApp, DockAppSource},
    grabs::resize_grab::ResizeEdge,
    shell::{toplevel_surface, window_data},
    CalloopData, Waystep,
};

/// XWayland state of the compositor.
///
/// `#[derive(Default)]` generates an "empty" value (every `Option` set to
/// `None`, empty list): that is the state before XWayland starts, and the
/// one restored if it stops.
#[derive(Default)]
pub struct XState {
    /// Smithay's X11 window manager, present once XWayland is ready.
    pub wm: Option<X11Wm>,
    /// Known X11 windows (created, not necessarily mapped).
    pub surfaces: Vec<X11Surface>,
    /// X display number (the `N` of `DISPLAY=:N`).
    pub display: Option<u32>,
    /// Our own X11 connection, used to read raw properties.
    pub conn: Option<x11rb::rust_connection::RustConnection>,
}

/// Raw WM_HINTS: (icon window, initial "withdrawn" state).
///
/// Reads the property directly from the X server (blocking request). The
/// constants and indices follow the ICCCM WM_HINTS structure: word 0 =
/// flags, word 2 = initial state (0 = withdrawn), word 4 = icon window.
/// Returns `None` if the property is missing or unreadable; each `?` then
/// leaves immediately with `None`.
fn raw_wm_hints(
    conn: &x11rb::rust_connection::RustConnection,
    window: u32,
) -> Option<(Option<u32>, bool)> {
    // Local `use`: these names are only needed in this function.
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    const STATE_HINT: u32 = 1 << 1;
    const ICON_WINDOW_HINT: u32 = 1 << 3;
    let reply = conn
        .get_property(false, window, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, 0, 9)
        .ok()?
        .reply()
        .ok()?;
    let v: Vec<u32> = reply.value32()?.collect();
    let flags = *v.first()?;
    // Each field is only valid if its flag is set.
    let withdrawn = flags & STATE_HINT != 0 && v.get(2) == Some(&0);
    // `bool::then(|| …)` gives `Some(…)` if the condition is true, else `None`.
    let icon = (flags & ICON_WINDOW_HINT != 0)
        .then(|| v.get(4).copied())
        .flatten();
    Some((icon.filter(|i| *i != 0), withdrawn))
}

/// Icon of an X11 window, from the `_NET_WM_ICON` property.
///
/// This property (an EWMH standard, the equivalent of the dock icon) is
/// an array of 32-bit words, laid out as: width, height, then `width ×
/// height` pixels in RGBA (0xAARRGGBB packed: alpha is the highest byte,
/// red the one below, and so on). An application may put *several* icons
/// of different sizes in the same array, end to end; we keep the largest.
///
/// Returns `None` when the window has no icon, or a malformed one; the
/// caller then keeps the icon it would have used otherwise (icon theme,
/// initials).
fn net_wm_icon(
    conn: &x11rb::rust_connection::RustConnection,
    window: u32,
) -> Option<waystep_render::Pixmap> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    // Atoms are interned strings: the X server gives a number once, which
    // is what the requests carry. Ours here is the property's *name*;
    // `CARDINAL` is predefined (`AtomEnum`).
    let atom = conn
        .intern_atom(false, b"_NET_WM_ICON")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, u32::MAX)
        .ok()?
        .reply()
        .ok()?;
    let data: Vec<u32> = reply.value32()?.collect();
    // Scans the array: skips each (width, height, pixels…) chunk until the
    // largest icon is found.
    let mut best: Option<(u32, u32, &[u32])> = None;
    let mut rest = data.as_slice();
    while rest.len() >= 2 {
        let (w, h) = (rest[0], rest[1]);
        let pixels = 2 + w as usize * h as usize;
        if w == 0 || h == 0 || pixels > rest.len() {
            break; // malformed or truncated: we keep what we have found.
        }
        if best
            .is_none_or(|(bw, bh, _)| u64::from(w) * u64::from(h) > u64::from(bw) * u64::from(bh))
        {
            best = Some((w, h, &rest[2..pixels]));
        }
        rest = &rest[pixels..];
    }
    let (w, h, pixels) = best?;
    // `Pixmap` is the drawing type of tiny-skia (premultiplied RGBA). The
    // property gives straight ARGB: red, green and blue must be multiplied
    // by the alpha (divided by 255) before being stored.
    let mut p = waystep_render::Pixmap::new(w, h)?;
    for (i, &v) in pixels.iter().enumerate() {
        let a = (v >> 24) as u8;
        let r = ((v >> 16) & 0xff) as u8;
        let g = ((v >> 8) & 0xff) as u8;
        let b = (v & 0xff) as u8;
        // `u16` so that the product does not overflow, then back to `u8`.
        let premul = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
        let color = waystep_render::tiny_skia::PremultipliedColorU8::from_rgba(
            premul(r),
            premul(g),
            premul(b),
            a,
        )?;
        p.pixels_mut()[i] = color;
    }
    Some(p)
}

/// Launches XWayland; `on_ready` is called when it is ready, or if it could
/// not start, or after 5 s at the latest.
///
/// In practice, this "on_ready" is `launch_startup_programs` (in
/// `state.rs`): startup programs and dock-apps wait for XWayland so that X11
/// applications find `DISPLAY`. That function only runs once even if called
/// several times (it consumes the list with `take()`), which makes it safe
/// to stack the different cases below.
pub fn start(event_loop: &mut EventLoop<'static, CalloopData>, state: &mut Waystep) {
    // Step 1: launch the Xwayland process, standard outputs discarded.
    // XWayland starts in the background; an event will tell us when it is up.
    let spawned = XWayland::spawn(
        &state.display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        Stdio::null(),
        Stdio::null(),
        |_| {},
    );
    let (xwayland, client) = match spawned {
        Ok(x) => x,
        Err(err) => {
            tracing::warn!(%err, "XWayland could not be started");
            state.launch_startup_programs();
            return;
        }
    };
    // Step 2: on the "ready" event, start the X11 WM on the provided socket,
    // open a second, read-only X11 connection (for `raw_wm_hints`) and
    // publish `DISPLAY` for programs launched afterwards. Ready or failed,
    // the startup programs are launched.
    let handle = event_loop.handle();
    let inserted = event_loop
        .handle()
        .insert_source(xwayland, move |event, _, data| {
            match event {
                XWaylandEvent::Ready {
                    x11_socket,
                    display_number,
                } => match X11Wm::start_wm(handle.clone(), x11_socket, client.clone()) {
                    Ok(wm) => {
                        data.xstate.wm = Some(wm);
                        data.xstate.display = Some(display_number);
                        data.xstate.conn = x11rb::rust_connection::RustConnection::connect(Some(
                            &format!(":{display_number}"),
                        ))
                        .map(|(c, _)| c)
                        .map_err(|err| tracing::warn!(%err, "X11 reading connection"))
                        .ok();
                        std::env::set_var("DISPLAY", format!(":{display_number}"));
                        // A session of its own (TTY): D-Bus and systemd
                        // services learn the X display too.
                        if data.udev.is_some() {
                            crate::environment::update_activation_environment(&["DISPLAY"]);
                        }
                        tracing::info!(display_number, "XWayland ready");
                    }
                    Err(err) => tracing::warn!(%err, "cannot start the X11 window manager"),
                },
                XWaylandEvent::Error => tracing::warn!("XWayland stopped while starting"),
            }
            data.launch_startup_programs();
        });
    if let Err(err) = inserted {
        tracing::warn!(%err, "source XWayland");
        state.launch_startup_programs();
        return;
    }
    // Safety net: never hold back the startup programs.
    let _ = event_loop.handle().insert_source(
        Timer::from_duration(Duration::from_secs(5)),
        |_, _, data| {
            data.launch_startup_programs();
            TimeoutAction::Drop
        },
    );
}

/// X11-specific methods of `Waystep`. A Rust type can have several `impl`
/// blocks spread over different files: each one adds methods to the same
/// type.
impl Waystep {
    /// Window (in the space, on another workspace or miniaturized) of an X11 surface.
    ///
    /// The three places where a window can live are searched in turn;
    /// `or_else` only runs the next search if the previous one failed.
    /// `cloned()` returns a copy of the `Window` (a shared pointer, so the
    /// copy is cheap).
    pub fn window_for_x11(&self, x: &X11Surface) -> Option<Window> {
        self.space
            .elements()
            .find(|w| w.x11_surface() == Some(x))
            .cloned()
            .or_else(|| {
                self.workspaces
                    .iter()
                    .flat_map(|ws| ws.windows.iter().map(|(w, _)| w))
                    .find(|w| w.x11_surface() == Some(x))
                    .cloned()
            })
            .or_else(|| {
                self.miniaturized
                    .iter()
                    .map(|m| &m.window)
                    .find(|w| w.x11_surface() == Some(x))
                    .cloned()
            })
    }

    /// Window Maker dock-app: "withdrawn" window with an icon window.
    /// Returns the icon window to place in the dock.
    ///
    /// Called for every X11 window that asks to be mapped; `None` means
    /// "ordinary window".
    fn legacy_dockapp_icon(&self, window: &X11Surface) -> Option<X11Surface> {
        // Initial "withdrawn" state with an icon window, as Window Maker
        // dock-apps do (libdockapp). x11rb cannot read that state: WM_HINTS
        // that Smithay can read are therefore not those of a dock-app, and we
        // avoid the raw, blocking read (a client holding the X server with
        // XGrabServer would make it wait).
        if window.hints().is_some() {
            return None;
        }
        let (icon, withdrawn) = raw_wm_hints(self.xstate.conn.as_ref()?, window.window_id())?;
        let icon = icon?;
        if !withdrawn {
            return None;
        }
        // The window is its own icon: it is displayed as is.
        if icon == window.window_id() {
            return Some(window.clone());
        }
        // Top-level icon window: that is the one displayed. Child of the main
        // window (the common case, wmgeneral): XWayland does not give it its
        // own surface, so the main window is displayed instead, which these
        // dock-apps draw the same way.
        Some(
            self.xstate
                .surfaces
                .iter()
                .find(|s| s.window_id() == icon)
                .cloned()
                .unwrap_or_else(|| window.clone()),
        )
    }

    /// Builds the appicon of a window from the window itself
    /// (`emulate-app-icon`, Window Maker's EmulateAppIcon).
    ///
    /// For the moment only X11 windows have something to give: their
    /// `_NET_WM_ICON` property. Wayland has no equivalent in wide use
    /// (the `xdg-toplevel-icon` protocol is still uncommon), so a Wayland
    /// window keeps its icon-theme or initials tile. The icon is read once
    /// per window, when it first appears, and cached by identifier, in
    /// `emulated_icons` (consulted by `render.rs` when no icon exists
    /// elsewhere for this application).
    pub fn emulate_app_icon(&mut self, window: &Window) {
        let Some(x) = window.x11_surface() else {
            return;
        };
        let id = crate::dock::window_id(window);
        if id.is_empty() || self.emulated_icons.contains_key(&id) {
            return;
        }
        let Some(conn) = self.xstate.conn.as_ref() else {
            return;
        };
        let Some(icon) = net_wm_icon(conn, x.window_id()) else {
            return;
        };
        // A menu may have looked this application up already, in vain.
        self.menu_icons
            .retain(|(icon, _), _| *icon != waystep_render::MenuIcon::App(id.clone()));
        self.emulated_icons.insert(id, icon);
    }

    /// Registers an X11 dock-app and gives it its tile.
    ///
    /// The position (`slot`) comes from `dockapp_slots`, filled when the
    /// configured dock-apps are launched and indexed by PID: the dock-app
    /// thus finds its place in the configured order, whatever the order in
    /// which they arrive. An unknown dock-app goes last (`usize::MAX`).
    fn add_legacy_dockapp(&mut self, main: X11Surface, icon: X11Surface) {
        // PID of the X11 client: via XRes if available, otherwise the
        // `_NET_WM_PID` property declared by the window.
        let pid = main.get_client_pid().ok().or_else(|| main.pid());
        let slot = pid
            .and_then(|p| self.dockapp_slots.get(&p).copied())
            .unwrap_or(usize::MAX);
        let app_id = main.class();
        tracing::info!(%app_id, slot, "X11 dock-app connected");
        let _ = icon.set_mapped(true);
        self.dockapps.push(DockApp {
            source: DockAppSource::X11 { main, icon },
            app_id,
            slot,
        });
        self.dockapps.sort_by_key(|d| d.slot);
        self.place_x11_dockapps();
    }

    /// X11 icon windows follow their tile (order, columns).
    ///
    /// Dock-apps sit in the dock after the appicons: the `j`-th dock-app
    /// occupies tile `dock.len() + j`. An X11 configure is only sent if the
    /// geometry changes, to avoid a needless round trip with the client.
    pub fn place_x11_dockapps(&self) {
        let tile = self.theme.tile_size.round() as i32;
        for (j, d) in self.dockapps.iter().enumerate() {
            if let DockAppSource::X11 { icon, .. } = &d.source {
                if let Some(rect) = self.dock_tile_rect(self.dock.len() + j) {
                    let target = Rectangle::new(rect.loc, (tile, tile).into());
                    if icon.geometry() != target {
                        let _ = icon.configure(target);
                    }
                }
            }
        }
    }

    /// Forgets a hidden or destroyed X11 window: removed from the dock-apps,
    /// the space, the miniaturized windows and every workspace.
    ///
    /// If it had the focus, focus goes to the topmost remaining managed
    /// window (unmanaged windows, menus and tooltips, are skipped).
    fn forget_x11(&mut self, window: &X11Surface) {
        self.dockapps.retain(|d| {
            !matches!(&d.source, DockAppSource::X11 { main, icon } if main == window || icon == window)
        });
        if let Some(w) = self.window_for_x11(window) {
            let had_focus = self.focused_window().as_ref() == Some(&w);
            self.space.unmap_elem(&w);
            self.miniaturized.retain(|m| m.window != w);
            for ws in &mut self.workspaces {
                ws.windows.retain(|(x, _)| *x != w);
            }
            if had_focus {
                let next = self
                    .space
                    .elements()
                    .rev()
                    .find(|w| !window_data(w).borrow().unmanaged)
                    .cloned();
                self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
            }
            self.refresh_pointer_focus();
        }
    }
}

/// Translates an X11 resize edge into Waystep's (`grabs/resize_grab.rs`).
/// The `match` must cover every variant: the compiler rejects an omission.
fn resize_edge(edge: X11ResizeEdge) -> ResizeEdge {
    match edge {
        X11ResizeEdge::Top => ResizeEdge::TOP,
        X11ResizeEdge::Bottom => ResizeEdge::BOTTOM,
        X11ResizeEdge::Left => ResizeEdge::LEFT,
        X11ResizeEdge::Right => ResizeEdge::RIGHT,
        X11ResizeEdge::TopLeft => ResizeEdge::TOP_LEFT,
        X11ResizeEdge::TopRight => ResizeEdge::TOP_RIGHT,
        X11ResizeEdge::BottomLeft => ResizeEdge::BOTTOM_LEFT,
        X11ResizeEdge::BottomRight => ResizeEdge::BOTTOM_RIGHT,
    }
}

/// Waystep's answers, as the X11 window manager, to the requests of X11
/// applications.
///
/// Smithay calls these methods from the event loop when the XWayland server
/// forwards a request. Almost all of them start with `crate::udev::wake`: an
/// X11 window appearing, moving or disappearing changes the screen, so the
/// TTY backend's on-demand rendering must be woken up.
impl XwmHandler for Waystep {
    /// Access to the X11 WM. `expect` stops the program with this message if
    /// the `Option` is empty; Smithay only calls these methods once the WM is
    /// started, so this case should not happen.
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        self.xstate.wm.as_mut().expect("X11 window manager started")
    }

    fn new_window(&mut self, _: XwmId, window: X11Surface) {
        self.xstate.surfaces.push(window);
    }

    fn new_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        self.xstate.surfaces.push(window);
    }

    /// A managed X11 window asks to be mapped.
    ///
    /// Window Maker dock-app → dock tile. Otherwise the window is placed like
    /// a Wayland window (first at a provisional position below the title bar,
    /// then by `place_new_window` if its size is already known), raised on
    /// the X11 side and given the focus.
    fn map_window_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        tracing::debug!(id = window.window_id(), class = %window.class(), "X11 window to show");
        if let Some(icon) = self.legacy_dockapp_icon(&window) {
            self.add_legacy_dockapp(window, icon);
            return;
        }
        // Already managed (mapped, on another workspace or miniaturized): nothing to do.
        if self.window_for_x11(&window).is_some() {
            return;
        }
        let _ = window.set_mapped(true);
        let w = Window::new_x11_window(window.clone());
        let geo = window.geometry();
        let title = self.theme.title_height.round() as i32;
        self.space.map_element(w.clone(), (48, 48 + title), false);
        // Application attributes, as for Wayland windows (compositor.rs).
        self.attributes_before_placement(&w);
        if geo.size.w > 0 && geo.size.h > 0 {
            self.place_new_window(&w);
        }
        self.sync_x11_geometry(&w);
        if let Some(wm) = self.xstate.wm.as_mut() {
            let _ = wm.raise_window(&window);
        }
        if self.attributes_after_placement(&w) {
            self.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer_focus();
    }

    fn mapped_override_redirect_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        // Menus, tooltips…: at their own position, on top, without frame or focus.
        let w = Window::new_x11_window(window.clone());
        window_data(&w).borrow_mut().unmanaged = true;
        self.space.map_element(w, window.geometry().loc, false);
        self.refresh_pointer_focus();
    }

    /// The window was hidden by its application: we forget it (it may ask
    /// to be mapped again later).
    fn unmapped_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        self.forget_x11(&window);
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        self.forget_x11(&window);
        self.xstate.surfaces.retain(|s| *s != window);
    }

    /// An X11 application asks for a position or a size.
    ///
    /// Waystep stays in charge of placement: the requested size is granted,
    /// the position only for a window not yet managed. A maximized,
    /// fullscreen or snapped (`snap`) window keeps its geometry, and a
    /// dock-app icon window keeps the size of its tile.
    fn configure_request(
        &mut self,
        _: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _: Option<Reorder>,
    ) {
        crate::udev::wake(self);
        // Dock-app icon window: its size is the tile's.
        if self
            .dockapps
            .iter()
            .any(|d| matches!(&d.source, DockAppSource::X11 { icon, .. } if *icon == window))
        {
            self.place_x11_dockapps();
            return;
        }
        let mut geo = window.geometry();
        if let Some(w) = w {
            geo.size.w = w as i32;
        }
        if let Some(h) = h {
            geo.size.h = h as i32;
        }
        match self.window_for_x11(&window) {
            // Managed, mapped window: the size is granted, the position stays
            // the one chosen by Waystep (unless maximized / fullscreen).
            Some(win) => {
                // `borrow()` borrows the window data (stored in a `RefCell`)
                // for reading; `drop(data)` releases the borrow before calling
                // other methods that might modify it.
                let data = window_data(&win).borrow();
                if data.maximized
                    || data.snap.is_some()
                    || data.axis_max.is_some()
                    || data.fullscreen.is_some()
                {
                    return;
                }
                drop(data);
                if let Some(loc) = self.space.element_location(&win) {
                    geo.loc = loc;
                }
                let _ = window.configure(geo);
            }
            // Window not yet managed: position and size granted as is.
            None => {
                if let Some(x) = x {
                    geo.loc.x = x;
                }
                if let Some(y) = y {
                    geo.loc.y = y;
                }
                let _ = window.configure(geo);
            }
        }
    }

    /// An X11 window has actually changed geometry. Only override-redirect
    /// windows (which position themselves) are tracked; for the others,
    /// Waystep decides the position.
    fn configure_notify(
        &mut self,
        _: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _: Option<u32>,
    ) {
        crate::udev::wake(self);
        if !window.is_override_redirect() {
            return;
        }
        if let Some(w) = self.window_for_x11(&window) {
            self.space.map_element(w, geometry.loc, false);
        }
    }

    fn property_notify(&mut self, _: XwmId, _: X11Surface, _: WmWindowProperty) {}

    // State requests (maximize, fullscreen, miniaturize): forwarded to the
    // same functions as for Wayland windows.

    fn maximize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_maximized(&w, true);
        }
    }

    fn unmaximize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_maximized(&w, false);
        }
    }

    fn fullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_fullscreen(&w, true, None);
        }
    }

    fn unfullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.set_fullscreen(&w, false, None);
        }
    }

    fn minimize_request(&mut self, _: XwmId, window: X11Surface) {
        crate::udev::wake(self);
        if let Some(w) = self.window_for_x11(&window) {
            self.miniaturize(&w, SERIAL_COUNTER.next_serial());
        }
    }

    /// The application asks for an interactive resize (click on an edge it
    /// draws itself). Ignored if the window is unknown, if there is no
    /// pointer, or if another operation already holds the pointer.
    fn resize_request(&mut self, _: XwmId, window: X11Surface, button: u32, edge: X11ResizeEdge) {
        // `let (…) = (…) else { … }`: both `Some` are required at once.
        let (Some(w), Some(pointer)) = (self.window_for_x11(&window), self.seat.get_pointer())
        else {
            return;
        };
        if !pointer.is_grabbed() {
            let pos = pointer.current_location();
            self.start_resize(
                w,
                resize_edge(edge),
                pos,
                button,
                SERIAL_COUNTER.next_serial(),
            );
        }
    }

    /// Interactive move requested by the application (same logic as
    /// `resize_request`).
    fn move_request(&mut self, _: XwmId, window: X11Surface, button: u32) {
        let (Some(w), Some(pointer)) = (self.window_for_x11(&window), self.seat.get_pointer())
        else {
            return;
        };
        if !pointer.is_grabbed() {
            let pos = pointer.current_location();
            self.start_move(w, pos, button, SERIAL_COUNTER.next_serial());
        }
    }

    // --- Clipboard bridge (X11 → Wayland) -----------------------------------
    //
    // The Wayland → X11 direction is in `handlers/mod.rs`
    // (`SelectionHandler`).

    /// May an X client read the current (Wayland) selection? Only while an
    /// X11 window has the keyboard focus, as for Wayland clients: when a
    /// Wayland window is in front, a background X program cannot read what
    /// was just copied there. (Smithay does not tell which X client asks,
    /// hence "an X11 window" rather than "this X11 window".)
    fn allow_selection_access(&mut self, xwm: XwmId, selection: SelectionTarget) -> bool {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let allowed =
            matches!(focus, Some(crate::focus::FocusTarget::X11(s)) if s.xwm_id() == Some(xwm));
        tracing::debug!(?selection, allowed, "selection read by X11");
        allowed
    }

    /// An X client pastes: the current (Wayland) selection owner writes the
    /// data into `fd`, which Smithay hands back to the X client.
    fn send_selection(
        &mut self,
        _: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        use smithay::wayland::selection::{
            data_device::request_data_device_client_selection,
            primary_selection::request_primary_client_selection,
        };
        let result = match selection {
            SelectionTarget::Clipboard => {
                request_data_device_client_selection(&self.seat, mime_type, fd)
                    .map_err(|e| e.to_string())
            }
            SelectionTarget::Primary => request_primary_client_selection(&self.seat, mime_type, fd)
                .map_err(|e| e.to_string()),
        };
        if let Err(err) = result {
            tracing::warn!(%err, ?selection, "Wayland selection unreadable from X11");
        }
    }

    /// An X client copied: Waystep becomes the owner of the Wayland
    /// selection, offering the same formats. When a Wayland client pastes,
    /// `SelectionHandler::send_selection` fetches the data from X11.
    fn new_selection(&mut self, _: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        use smithay::wayland::selection::{
            data_device::set_data_device_selection, primary_selection::set_primary_selection,
        };
        let dh = self.display_handle.clone();
        match selection {
            SelectionTarget::Clipboard => {
                set_data_device_selection(&dh, &self.seat, mime_types, ())
            }
            SelectionTarget::Primary => set_primary_selection(&dh, &self.seat, mime_types, ()),
        }
    }

    /// The X selection owner went away (the X client exited or cleared its
    /// selection): if the Wayland selection still came from X11 (it carries
    /// our `()` user data), it is cleared too.
    fn cleared_selection(&mut self, _: XwmId, selection: SelectionTarget) {
        use smithay::wayland::selection::{
            data_device::{clear_data_device_selection, current_data_device_selection_userdata},
            primary_selection::{clear_primary_selection, current_primary_selection_userdata},
        };
        let dh = self.display_handle.clone();
        match selection {
            SelectionTarget::Clipboard => {
                if current_data_device_selection_userdata(&self.seat).is_some() {
                    clear_data_device_selection(&dh, &self.seat);
                }
            }
            SelectionTarget::Primary => {
                if current_primary_selection_userdata(&self.seat).is_some() {
                    clear_primary_selection(&dh, &self.seat);
                }
            }
        }
    }

    /// The XWayland server stopped (crash or exit): the X11 state is reset
    /// and X11 windows are removed everywhere, then focus goes to the
    /// topmost remaining managed window.
    fn disconnected(&mut self, _: XwmId) {
        crate::udev::wake(self);
        tracing::warn!("XWayland disconnected");
        self.xstate = XState::default();
        // X11 windows and dock-apps: dead with the server, removed right away
        // (otherwise their tiles and frames would stay on screen).
        let dead: Vec<Window> = self
            .space
            .elements()
            .filter(|w| w.x11_surface().is_some())
            .cloned()
            .collect();
        for w in &dead {
            self.space.unmap_elem(w);
        }
        for ws in &mut self.workspaces {
            ws.windows.retain(|(w, _)| w.x11_surface().is_none());
        }
        self.miniaturized
            .retain(|m| m.window.x11_surface().is_none());
        self.dockapps
            .retain(|d| !matches!(d.source, DockAppSource::X11 { .. }));
        let top = self
            .space
            .elements()
            .rev()
            .find(|w| !window_data(w).borrow().unmanaged)
            .cloned();
        self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
        self.refit_windows();
    }
}

/// `xwayland_shell` protocol: binds an X11 window to the Wayland surface
/// XWayland creates for it. This association sometimes arrives after the
/// map request; that is why focus is caught up here.
impl XWaylandShellHandler for Waystep {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _: XwmId, _: WlSurface, window: X11Surface) {
        // The window now has a surface: keyboard focus can follow it.
        if let Some(w) = self.window_for_x11(&window) {
            if self.focused_window().is_none() && toplevel_surface(&w).is_some() {
                self.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
            }
        }
        self.refresh_pointer_focus();
    }
}
// Routes the `xwayland_shell` protocol messages to the implementation above.
delegate_xwayland_shell!(Waystep);
